//! `eva-d` v0.8.0 — Pure Rust 24/7 Local Multi-Agent Digital Teammate Daemon,
//! 3-Tier Telegraphic YAML Memory + FTS5 Archive, Telegram Bot,
//! 4-Tier Failover Router & Instant Chat-First Live Dashboard.
//! v0.8.0 (iOS client): optional `EVA_API_BEARER_TOKEN` API auth, SSE `/chat/stream`, `GET /api/approvals`.
//! v0.9.0: live turn activity (SSE `activity` event + `GET /api/dots/{id}/activity`), Telegram polish.
//! v0.9.1: approvals that execute exactly once (`execution`), routine runs that cannot pile up or
//! fail silently (`/api/routines`), connector health (`/api/connectors`).
//! v0.9.2: run watching (`/api/runs`, the `runs` overview block) and the evidence gate on a local
//! Unix socket (`<EVA_HOME>/run/eva.sock`, `eva-d evidence-check`).
//! v0.9.4: run route — who does the work (`/api/workbench/route`, `route::*`).

mod acp_agents;
mod activity;
mod agent;
mod agent_cli_chat;
mod agent_profiles;
mod agent_screen;
mod agent_spaces;
mod agent_usage;
mod accounts;
mod asking_off;
mod work_access;
mod caller;
mod vertex_accounts;
mod market;
mod approvals_exec;
mod artifacts_api;
mod auth_limit;
mod channels;
mod chat_files;
mod chat_history;
mod chat_references;
mod chat_live;
mod chat_mode;
mod chat_route;
mod cli_api;
mod config;
mod connect_card;
mod connectors;
mod custom_routines;
mod db;
mod directory;
mod evidence_gate;
#[cfg(test)]
mod fake_model;
mod factories_api;
mod find_skill;
mod freehand_auth_relay;
mod freehand_chat;
mod git_read;
mod harness_chat;
mod job_files;
mod level_words;
mod local;
mod local_socket;
mod makers_api;
mod mcp_api;
mod mcp_server_api;
mod memory;
mod model_catalog;
mod model_connections;
mod model_order;
mod modes;
mod my_chrome;
mod next_steps;
mod omp_rpc;
mod omp_subagent;
mod open_eva;
mod open_folder;
mod other_evas;
mod own_words;
mod phone_pair;
mod policy;
mod programs;
mod prompt_words;
mod projects;
mod projects_api;
mod proof_api;
mod questions_api;

/// Hide console windows for background subprocesses on Windows (`CREATE_NO_WINDOW`)
/// so a detached daemon never pops open Windows Terminal windows on Windows 11.
/// The agents, tools and commands that the daemon starts pass here, so this is also where Eva's own
/// keys stay behind.
#[inline]
pub(crate) fn hide_console_window(cmd: &mut std::process::Command) {
    eva_router::without_own_keys(cmd);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}

/// Hide console windows for background `tokio::process::Command` subprocesses on Windows.
#[inline]
pub(crate) fn hide_console_window_tokio(cmd: &mut tokio::process::Command) {
    eva_router::without_own_keys(cmd.as_std_mut());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
}
mod remote_machines;
mod route;
mod router;
mod run_folders;
mod routines;
mod runs;
mod folder_trust;
mod second_look;
mod secret_values;
mod sent_files;
mod secrets;
mod sessions_api;
mod self_check;
mod server_effort;
mod server_words;
mod shown_change;
mod stand_ins;
mod settings_health;
mod speech;
mod taken_out;
mod telegram;
mod templates_api;
mod terminal_api;
mod tg_format;
mod this_computer;
mod today;
mod typed_keys;
mod video;
mod voice;
mod wb_plugin;
mod waiting;
mod watch;
mod web_files;
mod find;
mod web_search;
mod web_sources;
mod whole_body;
mod work_files;
mod work_level_api;
mod work_policy;
mod work_sessions;
mod work_sessions_api;
mod work_tidy_api;

/// Daemon version sourced once from Cargo.toml.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

use std::sync::{Arc, RwLock};
use std::time::Duration;

use axum::extract::{Path, Query, Request, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive};
use axum::response::{IntoResponse, Json, Redirect, Response};
use axum::routing::{delete, get, post, put};
use axum::Router;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::agent::DiscoveredSkill;
use crate::config::{default_data_dir, load_secret, EvaConfig};
use crate::db::{ApprovalCard, DotProfile, EvaDb};
use crate::policy::{ActionKind, CapabilityLevel};
use crate::router::EndpointHealth;

// Retain the prior HTTP client only as a regression fixture. No production route serves it.
#[cfg(test)]
const PRIOR_CLIENT: &str = include_str!("../tests/fixtures/prior-client.html");
/// Dashboard service worker: notification clicks only, no fetch handler (never caches or intercepts `/api/*`).
const DASHBOARD_SW_JS: &str = include_str!("../web/sw.js");
const DASHBOARD_MANIFEST: &str = include_str!("../web/manifest.webmanifest");

#[derive(Clone, Debug, Default, Serialize)]
struct CachedSystemHealth {
    models: Vec<EndpointHealth>,
    skills: Vec<DiscoveredSkill>,
    workbench: Value,
    #[serde(skip)]
    refreshed_at: Option<std::time::Instant>,
}

#[derive(Clone)]
struct AppState {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    health_cache: Arc<RwLock<CachedSystemHealth>>,
    /// `EVA_API_BEARER_TOKEN` (env or `secrets.env`), read once at boot. `None` = no sign-in token set (all protected routes refused).
    api_bearer: Option<Arc<str>>,
    local_socket: bool,
    auth_limiter: Arc<auth_limit::AuthRateLimiter>,
    /// The one-time code waiting for a phone, and the last phone that connected.
    phone: phone_pair::PhonePairing,
    /// Structured multi-question batches and live task checklists across chat harnesses and MCP.
    questions: Arc<questions_api::QuestionBroker>,
    /// Interactive PTY session manager for the Web Terminal.
    terminal: Arc<eva_terminal::TerminalManager>,
    /// Persistent interactive Work Session manager (survives browser close).
    work_sessions: Option<Arc<work_sessions::WorkSessionManager>>,
}

/// Constant-time comparison: run time depends only on `expected`'s length, never on where bytes differ.
fn ct_eq(given: &[u8], expected: &[u8]) -> bool {
    let mut diff = given.len() ^ expected.len();
    for (i, e) in expected.iter().enumerate() {
        diff |= usize::from(given.get(i).copied().unwrap_or(0) ^ e);
    }
    diff == 0
}

/// Plain refusal sentence when no sign-in token is configured.
const NO_SIGN_IN_TOKEN_MSG: &str = "No sign-in token is set; run eva setup to make one.";

/// Treats missing, empty, or whitespace-only tokens as unset (`None`).
fn normalize_bearer(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|s| !s.is_empty())
}

/// `Authorization: Bearer <token>` check; refuses every request when no sign-in token is set.
fn check_bearer(expected: Option<&str>, headers: &HeaderMap) -> Result<(), (StatusCode, Json<Value>)> {
    let Some(expected) = normalize_bearer(expected) else {
        return Err((StatusCode::UNAUTHORIZED, Json(json!({ "error": NO_SIGN_IN_TOKEN_MSG }))));
    };
    let given = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, token)| token.trim());
    let msg = match given {
        Some(token) if ct_eq(token.as_bytes(), expected.as_bytes()) => return Ok(()),
        Some(_) => "Invalid bearer token",
        None => "Missing bearer token (Authorization: Bearer <token>)",
    };
    Err((StatusCode::UNAUTHORIZED, Json(json!({ "error": msg }))))
}

/// v0.9.2: the network 401 for the evidence gate points at the token-free local way.
const EVIDENCE_HINT: &str = "On the Eva server itself run: eva-d evidence-check --help (no token needed).";

fn too_many_auth_attempts(retry_after: u64) -> Response {
    (
        StatusCode::TOO_MANY_REQUESTS,
        [(header::RETRY_AFTER, retry_after.to_string())],
        Json(json!({ "error": "Too many failed authentication attempts; retry later" })),
    )
        .into_response()
}

/// Check the client token or the separately enabled, signed browser identity.
/// Both paths still pass through the caller check and each route's own permissions.
async fn require_api_bearer(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let bearer_configured = normalize_bearer(st.api_bearer.as_deref()).is_some();
    let client_key = if bearer_configured {
        let key = auth_limit::client_key(
            req.headers(),
            req.extensions(),
            auth_limit::listen_ip(&st.cfg.server.bind),
        );
        if let Some(retry_after) = st.auth_limiter.check_limited(&key) {
            phone_pair::drain_body(req.into_body()).await;
            return too_many_auth_attempts(retry_after);
        }
        Some(key)
    } else {
        None
    };
    let bearer = check_bearer(st.api_bearer.as_deref(), req.headers());
    let browser = bearer.is_err() && work_access::browser_session(
        &st,
        req.extensions().get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|p| p.0),
        req.headers(),
        !matches!(*req.method(), axum::http::Method::GET | axum::http::Method::HEAD),
    ).await;
    if browser && req.uri().path().starts_with("/api/local/phone/") {
        // A pairing code can be redeemed for the long-lived Eva token.
        phone_pair::drain_body(req.into_body()).await;
        return (StatusCode::FORBIDDEN, Json(json!({"error":"Use an Eva token to pair devices."}))).into_response();
    }
    match if browser { Ok(()) } else { bearer } {
        Ok(()) => {
            if let Some(key) = client_key.as_deref() {
                st.auth_limiter.record_success(key);
            }
            if req.headers().contains_key("x-eva-in-front") {
                waiting::page_in_front();
            }
            let door = caller::Door::new(Arc::clone(&st.terminal));
            let mut response = caller::keep_agents_out(State(door), req, next).await;
            if browser {
                response.headers_mut().insert(header::CACHE_CONTROL, header::HeaderValue::from_static("private, no-store"));
            }
            response
        }
        Err((code, Json(mut body))) => {
            // Read what the caller sent before refusing, so the refusal arrives instead of a
            // reset connection (see `phone_pair::drain_body`).
            let evidence = req.uri().path() == "/api/evidence/check";
            phone_pair::drain_body(req.into_body()).await;
            if let Some(key) = client_key.as_deref() {
                if let Some(retry_after) = st.auth_limiter.record_failure(key) {
                    return too_many_auth_attempts(retry_after);
                }
            }
            if evidence {
                body["hint"] = json!(EVIDENCE_HINT);
            }
            ([(header::WWW_AUTHENTICATE, "Bearer")], (code, Json(body))).into_response()
        }
    }
}

fn check_cf_access(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, (StatusCode, Json<Value>)> {
    if cfg.server.cf_access_allowed_emails.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty()
        && cfg
            .server
            .cf_access_allowed_emails
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(email))
    {
        return Ok(email.to_string());
    }
    Err((
        StatusCode::FORBIDDEN,
        Json(json!({
            "error": "Cloudflare Zero Trust Access header missing or email not allowlisted"
        })),
    ))
}

async fn index_html(State(st): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    // A Location with no fragment preserves bookmarks and one-time pairing links in the browser.
    ([(header::CACHE_CONTROL, "no-store")], Redirect::temporary("/app/")).into_response()
}

/// Static dashboard asset with `no-cache`, so the browser revalidates and picks up a new build's worker/manifest.
fn dashboard_asset(st: &AppState, headers: &HeaderMap, content_type: &'static str, body: &'static str) -> Response {
    if let Err(e) = check_cf_access(&st.cfg, headers) {
        return e.into_response();
    }
    ([(header::CONTENT_TYPE, content_type), (header::CACHE_CONTROL, "no-cache")], body).into_response()
}

async fn dashboard_sw(State(st): State<AppState>, headers: HeaderMap) -> Response {
    dashboard_asset(&st, &headers, "text/javascript; charset=utf-8", DASHBOARD_SW_JS)
}

async fn dashboard_manifest(State(st): State<AppState>, headers: HeaderMap) -> Response {
    dashboard_asset(&st, &headers, "application/manifest+json", DASHBOARD_MANIFEST)
}

async fn app_redirect(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    ([(header::CACHE_CONTROL, "no-store")], Redirect::permanent("/app/")).into_response()
}

async fn api_health(
    State(st): State<AppState>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let bearer_enforced = normalize_bearer(st.api_bearer.as_deref()).is_some();
    let mut body = json!({
        "service": "eva-d",
        "version": VERSION,
        "bind": st.cfg.server.bind,
        "cf_access_enforced": !st.cfg.server.cf_access_allowed_emails.is_empty(),
        "bearer_auth_enforced": bearer_enforced,
        "features": health_features(st.local_socket, &st.cfg),
        "provider_presets": local::provider_presets(),
        "templates": true,
        "sessions": true,
        "custom_mcp": true,
        "makers": true,
        "telegram_enabled": st.cfg.telegram.enabled && telegram::telegram_token().is_some(),
        "telegram_bot": st.cfg.telegram.bot_username,
        "settings": st.cfg.settings_watch.report(),
        "status": "ok"
    });
    if !bearer_enforced {
        body["sign_in"] = json!("not set up");
    } else if st.cfg.server.bind.starts_with("127.0.0.1:")
        && std::env::var_os("EVA_TRIAL").is_some_and(|v| v == "1")
    {
        body["trial"] = json!(true);
        // A public marker for the file picker. It never authenticates a request.
        if let Ok(id) = std::env::var("EVA_TRIAL_FILE_ID") {
            if id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')) {
                body["trial_file_id"] = json!(id);
            }
        }
    } else if work_access::browser_session(&st, peer.map(|p| p.0 .0), &headers, false).await {
        // This is a hint for the first page load, never proof for another request.
        body["browser_session"] = json!(true);
    }
    ([(header::CACHE_CONTROL, "private, no-store")], Json(body))
}

fn health_features(local_socket: bool, cfg: &EvaConfig) -> Vec<&'static str> {
    let mut f = vec![
        "chat_stream",
        "bearer_auth",
        "approvals_list",
        "today",
        "turn_activity",
        "approval_execution",
        "routine_runs",
        "connectors",
        "runs",
        "run_route",
    ];
    if local_socket {
        f.push("local_socket");
    }
    f.push("factories");
    f.push("look");
    if cfg.routines.custom_enabled {
        f.push("custom_routines");
    }
    f.push("plugins");
    f.push("packs");
    f.push("machines");
    f.push("other_evas");
    f.push("models");
    f.push("templates");
    f.push("personal_templates");
    f.push("sessions");
    f.push("custom_mcp");
    f.push("makers");
    f.push("projects");
    f.push("work_level");
    f.push("phone_pairing");
    f.push("model_order");
    f.push("web_search");
    f.push("run_route_first_pick");
    // The web app's "New run" form (`run_folders` in the run route) and `POST /api/runs/{id}/reply`.
    f.push("run_start");
    f.push("run_reply");
    // A waiting run's approval card names its folder and agent (`run` in the payload), and
    // `POST /api/approvals/{id}/decide` takes changed ones as `overrides`.
    f.push("run_approval_changes");
    f.push("freehand");
    f.push("questions");
    f.push("terminal");
    f.push("mcp_server");
    f.push("plugin_crud");
    f.push("first_plugin_setup");
    f.push("chat_plugin_scope");
    f.push("native_tool_scope");
    f.push("native_project_tools");
    f.push("native_work_tools");
    f.push("native_project_access");
    f.push("native_agent_routes");
    f.push("device_readiness");
    f.push("agent_suggestions");
    f.push("open_folder");
    f.push("own_skills");
    f.push("chat_setup");
    f.push("chat_schedule");
    if agent_spaces::schedule::muse::available(cfg) {
        f.push("local_schedule_advice");
    }
    f.push("vertex_accounts");
    f.push("native_task_keywords");
    f.push("machine_add");
    // Adding a computer with one password, `/api/local/computers/…`.
    f.push("computers");
    f.push("setup_package");
    f.push("chat_channels");
    f.push("vendor_chat_plugins");
    f.push("memory_consolidation");
    f.push("paired_project_memory");
    f.push("openrouter_models");
    // One menu of models for every account, `/api/local/model-menu`.
    f.push("model_menu");
    f.push("plugin_project_access");
    f.push("plugin_connect");
    f.push("account_hub");
    f.push("desktop_review");
    f.push("omp_work_plugins");
    #[cfg(unix)]
    f.push("pi_chat_signin");
    f.push("session_tool_allows");
    f.push("asking_off");
    f.push("work_sessions");
    f.push("model_connections");
    f.push("agent_profiles");
    f.push("chat_stop");
    f.push("chat_steer");
    f.push("freehand_connection_switch");
    f.push("freehand_callback_relay");
    f.push("proofs");
    f.push("offline_checks");
    f.push("doctor_repair");
    f
}

fn custom_schedule_label(schedule: &custom_routines::RoutineSchedule) -> String {
    let one_time = schedule.time.as_deref().is_none_or(|time| !time.contains(','));
    match schedule.kind {
        custom_routines::ScheduleKind::Manual => "Manual".to_string(),
        custom_routines::ScheduleKind::Daily if one_time => {
            format!("Daily at {}", schedule.time.as_deref().unwrap_or("08:00"))
        }
        custom_routines::ScheduleKind::Weekdays if one_time => {
            format!("Weekdays at {}", schedule.time.as_deref().unwrap_or("08:00"))
        }
        custom_routines::ScheduleKind::AfterRun => schedule
            .when
            .unwrap_or(custom_routines::AfterRunWhen::Any)
            .understood_label()
            .to_string(),
        custom_routines::ScheduleKind::AfterRoutine => "After another routine".to_string(),
        custom_routines::ScheduleKind::PageChanges => format!("When {} changes", schedule.on.as_deref().unwrap_or("a page")),
        custom_routines::ScheduleKind::NewFiles => {
            format!("When a file arrives, changes or is deleted in {}", custom_routines::watch::place(schedule.on.as_deref().unwrap_or("a folder")))
        }
        _ => custom_routines::days::words(schedule).unwrap_or_else(|| "On a schedule".to_string()),
    }
}

fn unified_routines_list(cfg: &EvaConfig, db: &EvaDb) -> Value {
    let mut rows: Vec<Value> = match routines::overview(cfg, db) {
        Value::Array(items) => items
            .into_iter()
            .map(|mut v| {
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("kind".to_string(), json!("builtin"));
                }
                v
            })
            .collect(),
        _ => Vec::new(),
    };

    if cfg.routines.custom_enabled {
        if let Ok(records) = custom_routines::list_records(db) {
            let clock = custom_routines::SystemLocalClock;
            for rec in records {
                let view = custom_routines::build_view(db, &rec, &clock);
                let running = custom_routines::is_running(&rec.id);
                let current_run = view
                    .last_run
                    .as_ref()
                    .filter(|r| r.outcome == "running")
                    .cloned();
                let last_problem = view.last_run.as_ref().and_then(|r| {
                    if matches!(r.outcome.as_str(), "failed" | "interrupted" | "missed") {
                        let notice = if r.summary.trim().is_empty() {
                            format!("{} ({})", rec.name, r.outcome)
                        } else {
                            r.summary.clone()
                        };
                        Some(json!({
                            "run_id": r.id,
                            "outcome": r.outcome,
                            "notice": notice,
                        }))
                    } else {
                        None
                    }
                });
                rows.push(json!({
                    "id": rec.id,
                    "kind": "custom",
                    "title": rec.name,
                    "enabled": rec.enabled,
                    "disabled_reason": Value::Null,
                    "schedule": custom_schedule_label(&rec.schedule),
                    "running": running,
                    "current_run": current_run,
                    "last_run": view.last_run,
                    "last_problem": last_problem,
                    "next_due_at": view.next_run_at,
                    "can_run_now": true,
                    "activity_thread": json!({
                        "dot_id": rec.agent,
                        "thread_id": rec.thread_id,
                    }),
                    "custom": {
                        "prompt": rec.prompt,
                        "agent": rec.agent,
                        "plugins": rec.plugins,
                        "schedule_spec": rec.schedule,
                        "created_at": rec.created_at,
                        "updated_at": rec.updated_at,
                    }
                }));
            }
        }
    }

    Value::Array(rows)
}

async fn intercept_unified_routines_list(
    State(st): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    if req.method() == axum::http::Method::GET && req.uri().path() == "/api/routines" {
        if let Err(e) = check_cf_access(&st.cfg, req.headers()) {
            return e.into_response();
        }
        let (c, d) = (Arc::clone(&st.cfg), st.db.clone());
        let v = tokio::task::spawn_blocking(move || unified_routines_list(&c, &d))
            .await
            .unwrap_or(Value::Array(Vec::new()));
        return Json(json!({ "routines": v })).into_response();
    }
    next.run(req).await
}

/// Instant (<10ms) overview backed by SQLite + async background health cache (zero UI lag!).
async fn api_overview(State(st): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    let dots = st.db.list_dots().unwrap_or_default();
    let approvals = st.db.list_approvals(50).unwrap_or_default();
    let spaces = st.db.list_spaces().unwrap_or_default();
    let audit = st.db.list_audit(40).unwrap_or_default();
    let core_state = st.db.list_core_state().unwrap_or_default();
    let core_yaml = st.db.render_core_memory_yaml();
    let archive = st.db.list_recent_archive(30).unwrap_or_default();
    let cached = st.health_cache.read().map(|g| g.clone()).unwrap_or_default();
    let pending_count = approvals.iter().filter(|a| a.status == "pending").count();
    let approvals = approvals_exec::cards_json(&st.db, &approvals, &st.cfg.workbench.wb_bin);
    let (rcfg, rdb) = (Arc::clone(&st.cfg), st.db.clone());
    let runs = tokio::task::spawn_blocking(move || runs::overview_block(&rcfg, &rdb))
        .await
        .unwrap_or_else(|_| json!({ "available": false, "active": [], "waiting": 0, "running": 0, "queued": 0, "paused": 0, "recent": [] }));

    Json(json!({
        "version": VERSION,
        "pending_approvals": pending_count,
        "telegram": {
            "enabled": st.cfg.telegram.enabled && telegram::telegram_token().is_some(),
            "bot_username": st.cfg.telegram.bot_username,
            "owner_locked_count": st.cfg.telegram.allowed_user_ids.len(),
            "morning_brief_hour_utc": st.cfg.routines.morning_brief_hour_utc,
        },
        "dots": dots,
        "agent_settings": agent_spaces::overview(&st.db).ok(),
        "approvals": approvals,
        "spaces": spaces,
        "audit": audit,
        "memory": {
            "core_state": core_state,
            "core_yaml": core_yaml,
            "archive": archive,
        },
        "models": cached.models,
        "skills": cached.skills,
        "accounts": st.cfg.connectors.accounts,
        "default_repo": st.cfg.workbench.default_repo,
        "workbench": cached.workbench,
        "recordings": taken_out::overview(),
        "routines": routines::overview(&st.cfg, &st.db),
        "connectors": connectors::overview(),
        "runs": runs
    }))
    .into_response()
}

#[derive(Deserialize)]
struct DoctorQuery {
    #[serde(default = "default_auto")]
    profile: String,
}
fn default_auto() -> String { "auto".into() }

async fn api_wb_doctor(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DoctorQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    let cfg = Arc::clone(&st.cfg);
    let prof = q.profile;
    let out = tokio::task::spawn_blocking(move || wb_plugin::fetch_wb_doctor(&cfg.workbench, &prof))
        .await
        .unwrap_or_else(|_| json!({"error": "doctor task panicked"}));
    Json(out).into_response()
}

#[derive(Deserialize)]
struct ChatInput {
    message: String,
    #[serde(default)]
    thread_id: String,
    #[serde(default)]
    notices: Option<String>,
    #[serde(default)]
    chat_engine: Option<String>,
    #[serde(default)]
    chat_mode: Option<String>,
    #[serde(default)]
    chat_model: Option<String>,
    #[serde(default)]
    route: Option<chat_route::Choice>,
    /// Uploaded files (`chat_files`) sent with this message.
    #[serde(default)]
    files: Vec<String>,
    /// An earlier question this one replaces, with every message after it.
    #[serde(default)]
    replace_from: Option<i64>,
    /// Ask an agent on its default route whether it is signed in before the message is saved.
    /// The web chat sets it; "Send anyway" leaves it out.
    #[serde(default)]
    check_sign_in: bool,
}

/// What a failed turn tells the client. The code lets the chat offer the right next step.
fn turn_error(e: &str) -> Value {
    if e == db::CHAT_BUSY {
        return json!({ "code": "chat_busy", "error": e });
    }
    if e == db::CHAT_CHANGED {
        return json!({ "code": "chat_changed", "error": e });
    }
    if e == chat_route::REVIEW || e == chat_route::TOO_LONG || e == chat_route::PLUGIN_REVIEW {
        return json!({ "code": "chat_route", "error": e });
    }
    // SQLite's own words for a full disk, and those of the system for a file.
    if e.contains("disk is full") || e.contains("No space left on device") {
        return json!({ "code": "disk_full", "error": "The disk of the computer Eva runs on is full. Free some space, then send your message again." });
    }
    match agent_profiles::host::signed_out(e) {
        Some((agent, account)) => json!({ "code": "sign_in_required", "agent": agent, "account": account, "error": e }),
        None => json!({ "error": e }),
    }
}

/// A guarded retry names the latest message the user reviewed, or 0 for an
/// empty chat. Ordinary turns and older clients send no precondition.
fn latest_chat_message_id(headers: &HeaderMap) -> Result<Option<i64>, Response> {
    let mut values = headers.get_all("x-eva-latest-message-id").iter();
    let Some(value) = values.next() else { return Ok(None) };
    if values.next().is_none() {
        if let Some(id) = value.to_str().ok()
            .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse().ok())
        {
            return Ok(Some(id));
        }
    }
    Err((StatusCode::BAD_REQUEST, Json(json!({ "error": "Invalid latest message ID." }))).into_response())
}

fn validate_chat_model(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 192 || trimmed.contains("..") {
        return None;
    }
    let first = trimmed.as_bytes()[0];
    if !first.is_ascii_alphanumeric() {
        return None;
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/' | b':' | b'@'))
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn parse_chat_turn_overrides(
    body: &ChatInput,
) -> Result<(Option<config::ChatEngine>, Option<String>, Option<String>), Response> {
    let chat_engine = match body.chat_engine.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) => match config::ChatEngine::parse(raw) {
            Some(engine) => Some(engine),
            None => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": format!("Unknown chat_engine `{raw}` (expected harness|freehand|omp|pi|claude|codex|agy|classic)")
                    })),
                )
                    .into_response());
            }
        },
    };
    let chat_mode = match body.chat_mode.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) => match config::normalize_chat_mode(raw) {
            Some(mode) => Some(mode.to_string()),
            None => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": format!("Unknown chat_mode `{raw}` (expected chat|freeform|plan|build)")
                    })),
                )
                    .into_response());
            }
        },
    };
    let chat_model = match body.chat_model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => None,
        Some(raw) if chat_engine == Some(config::ChatEngine::Omp)
            && (local::omp_work::valid_name(raw) || local::omp_work::valid_model_selector(raw))
            && !raw.contains("..") => Some(raw.to_owned()),
        Some(raw) => match validate_chat_model(raw) {
            Some(model) => Some(model),
            None => {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(json!({
                        "error": "Invalid chat_model selector."
                    })),
                )
                    .into_response());
            }
        },
    };
    if body.route.as_ref().is_some_and(|r| r.project_tools)
        && (chat_engine != Some(config::ChatEngine::Harness)
            || !matches!(chat_mode.as_deref(), Some("freeform" | "build")))
    {
        return Err((StatusCode::BAD_REQUEST, Json(json!({
            "error":"Choose a folder in Eva Native (not Plan first) to request changes."
        }))).into_response());
    }
    Ok((chat_engine, chat_mode, chat_model))
}

#[derive(Deserialize)]
struct ThreadQuery {
    #[serde(default)]
    thread_id: String,
    #[serde(default)]
    notices: Option<String>,
    /// Fetch messages strictly older than this saved message.
    before: Option<i64>,
}

fn is_separate_notices(value: Option<&str>) -> bool {
    matches!(
        value.map(str::trim),
        Some(s) if s.eq_ignore_ascii_case("separate")
    )
}

#[derive(Deserialize)]
struct CreateThreadInput {
    #[serde(default)]
    title: String,
    /// Optional project the new chat belongs to (v0.10).
    #[serde(default)]
    project_id: Option<String>,
}

/// Chats listed when no `limit` is asked for, and the most one answer lists.
const THREADS_DEFAULT_LIMIT: usize = 200;
const THREADS_MAX_LIMIT: usize = 1000;

#[derive(Deserialize, Default)]
struct ThreadsQuery {
    #[serde(default)]
    limit: Option<String>,
    /// List the chats that were put away instead of the current ones.
    #[serde(default)]
    archived: bool,
    /// The open chat can be older than every entry in this page.
    watch: Option<String>,
}

async fn api_list_threads(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(dot_id): Path<String>,
    Query(q): Query<ThreadsQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    let limit = q
        .limit
        .as_deref()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|n| *n >= 1)
        .map(|n| n.min(THREADS_MAX_LIMIT))
        .unwrap_or(THREADS_DEFAULT_LIMIT);
    let mut threads = if q.archived {
        st.db.archived_threads(&dot_id, limit + 1)
    } else {
        st.db.list_threads(&dot_id, limit + 1)
    }
    .unwrap_or_default();
    let has_more = threads.len() > limit;
    threads.truncate(limit);
    let running = activity::running_threads(&dot_id);
    let unused = custom_routines::unused_chats(&st.db, &dot_id);
    let threads: Vec<Value> = threads
        .iter()
        .map(|t| {
            let mut item = json!(t);
            if running.contains(&t.id) {
                item["running"] = json!(true);
            }
            if unused.contains(&t.id) {
                item["unused"] = json!(true);
            }
            item
        })
        .collect();
    let mut result = json!({ "dot_id": dot_id, "threads": threads, "has_more": has_more });
    if let Some(id) = q.watch {
        let open = st.db.get_thread(&id).ok().flatten().filter(|t| t.dot_id == dot_id);
        if id.is_empty() || open.is_some() {
            if let Ok(last) = st.db.last_message(&dot_id, &id, false) {
                result["watch"] = json!({
                    "id": id, "last_message_id": last, "running": running.contains(&id),
                    "updated_at": open.as_ref().map(|t| &t.updated_at),
                    "project_id": open.and_then(|t| t.project_id),
                });
            }
        }
    }
    Json(result).into_response()
}

async fn api_create_thread(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(dot_id): Path<String>,
    Json(body): Json<CreateThreadInput>,
) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    let preference = match agent_spaces::load(&st.db,&dot_id) {
        Ok(value) => value,
        Err(e) => return (StatusCode::CONFLICT,Json(json!({"error":e}))).into_response(),
    };
    if preference.as_ref().is_some_and(|p| p.archived) {
        return (StatusCode::CONFLICT,Json(json!({"error":"Restore this agent first."}))).into_response();
    }
    // An explicit empty project means the agent's own workspace.
    let project_id = body.project_id.as_deref().or_else(|| preference.as_ref().map(|p|p.options.project.as_str())).map(str::trim).filter(|s| !s.is_empty());
    if let Some(pid) = project_id {
        match projects::get_project(&st.db, pid) {
            Ok(Some(_)) => {}
            Ok(None) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "There is no such project. It may have been removed.", "code": "no_such_project" })),
                )
                    .into_response()
            }
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
        }
    }
    match st.db.create_thread_in_project(&dot_id, &body.title, project_id) {
        Ok(t) => {
            st.db.append_audit(&actor, "create_thread", &format!("dot={dot_id} thread={}", t.id));
            Json(json!({ "thread": t })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_list_messages(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(dot_id): Path<String>,
    Query(tq): Query<ThreadQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    let separate = is_separate_notices(tq.notices.as_deref());
    const PAGE: usize = 60;
    let before = tq.before.unwrap_or(i64::MAX);
    let mut messages = match st.db.messages_before(&dot_id, &tq.thread_id, PAGE + 1, before, false) {
        Ok(rows) => rows,
        Err(_) => return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "Could not read the conversation." }))).into_response(),
    };
    let has_more = messages.len() > PAGE;
    if has_more {
        messages.remove(0);
    }
    st.db.drop_spent_undos(&mut messages);
    let msgs: Vec<db::ChatMessage> = messages
        .into_iter()
        .map(|m| m.for_notices_mode(separate))
        .collect();
    Json(json!({ "dot_id": dot_id, "thread_id": tq.thread_id, "messages": msgs, "has_more": has_more })).into_response()
}

async fn api_chat_dot(
    State(st): State<AppState>,
    routed: Option<axum::Extension<chat_route::Endpoint>>,
    headers: HeaderMap,
    Path(dot_id): Path<String>,
    Json(body): Json<ChatInput>,
) -> impl IntoResponse {
    if headers.contains_key("x-eva-local-desktop") {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":"Desktop review needs a live chat stream.", "code":"local_desktop"}))).into_response();
    }
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    let user_text = body.message.trim().to_string();
    if user_text.is_empty() && body.files.is_empty() {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Empty message"}))).into_response();
    }
    let (chat_engine, chat_mode, chat_model) = match parse_chat_turn_overrides(&body) {
        Ok(triple) => triple,
        Err(resp) => return resp,
    };
    let separate = is_separate_notices(body.notices.as_deref());
    let latest_message_id = match latest_chat_message_id(&headers) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let user_text = st
        .db
        .secrets_vault
        .obfuscate_if_enabled(&st.db, &user_text)
        .text;
    let chat_engine = chat_engine.or_else(|| routed.is_none().then(|| st.cfg.chat_engine_for(&dot_id)));
    let engine = chat_engine.unwrap_or_else(|| st.cfg.chat_engine_for(&dot_id));
    if let Err(e) = st.db.check_files(&dot_id, &body.thread_id, &body.files, engine) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": e, "code": "chat_file" }))).into_response();
    }
    let asked = Some(stand_ins::Asked { dot_id: &dot_id, selector: chat_model.as_deref() });
    let route = match chat_route::prepare(&st, &headers, routed.is_some(), body.route, chat_engine, latest_message_id, asked).await {
        Ok(route) => route,
        Err(resp) => return resp,
    };
    if body.check_sign_in {
        if let Some(sentence) = chat_route::signed_out(route.as_ref(), chat_engine).await {
            return (StatusCode::CONFLICT, Json(turn_error(&sentence))).into_response();
        }
    }
    let cfg = Arc::clone(&st.cfg);
    let mut db = st.db.clone();
    db.files = body.files;
    db.replace_from = body.replace_from;
    let answers = chat_engine.unwrap_or_else(|| st.cfg.chat_engine_for(&dot_id));
    let profile = route.as_ref().and_then(chat_route::Route::profile);
    db.stand_ins = stand_ins::prepare(&st, &dot_id, answers, profile, chat_model.as_deref()).await.map(Arc::new);
    let tid = body.thread_id.clone();
    let turn_opts = agent::TurnRunOptions {
        desktop: None,
        latest_message_id,
        route,
        chat_engine,
        chat_mode,
        chat_model,
        questions: Some(Arc::clone(&st.questions)),
        work_sessions: st.work_sessions.clone(),
        local_mcp_url: Some(freehand_chat::local_mcp_url_for_bind(&st.cfg.server.bind)),
        api_bearer: st.api_bearer.clone(),
    };
    let res = tokio::task::spawn_blocking(move || {
        let rec = activity::TurnRecorder::pending_chat(&db, &dot_id, &tid, Box::new(|_| {}));
        activity::run_turn_recorded_with_options(
            &cfg,
            &db,
            &dot_id,
            &tid,
            &actor,
            &user_text,
            &router::no_progress,
            &crate::harness_chat::no_delta,
            &rec,
            turn_opts,
        )
    })
    .await
    .unwrap_or_else(|_| Err("chat task panicked".into()));
    match res {
        Ok((saved, adc_reauth)) => {
            let view = saved.for_notices_mode(separate);
            let mut payload = json!({
                "reply": view,
                "notices": view.notices,
                "tools_used": view.tools_used,
                "adc_needs_reauth": adc_reauth,
            });
            if view.tools_used_omitted > 0 {
                payload["tools_used_omitted"] = json!(view.tools_used_omitted);
            }
            Json(payload).into_response()
        }
        Err(e) => {
            let body = turn_error(&e);
            // 409 means that nothing was saved. A sign-in can also fail after the message was.
            let unsent = matches!(body["code"].as_str(), Some("chat_busy" | "chat_changed" | "chat_route"));
            let status = if unsent { StatusCode::CONFLICT } else { StatusCode::BAD_REQUEST };
            (status, Json(body)).into_response()
        }
    }
}

/// SSE comment `: ping` cadence for `/chat/stream` (Cloudflare drops idle proxied requests at ~100s).
const CHAT_STREAM_PING: Duration = Duration::from_secs(10);

fn chat_stream_keep_alive(every: Duration) -> KeepAlive {
    KeepAlive::new().interval(every).text("ping")
}

fn sse_status_payload(stage: &str, text: &str, model: Option<&str>) -> Value {
    let mut v = json!({ "stage": stage, "text": text });
    if stage == "worker" {
        if let Some((id, state)) = harness_chat::tasks::worker_state(text) {
            v["worker_id"] = json!(id);
            v["worker_state"] = json!(state);
        }
    }
    if stage == "approval" {
        if let Some(id) = model.filter(|m| !m.is_empty()) {
            v["approval_id"] = json!(id);
        }
    } else if let Some(m) = model.filter(|m| !m.is_empty()) {
        v["model"] = json!(m);
    }
    v
}

fn sse_event(name: &str, payload: &Value) -> Event {
    Event::default().event(name).data(payload.to_string())
}

/// Set after a turn in which a model wrote its thinking without an opening tag. From then on
/// this daemon holds streamed text back until the thinking has ended; before that, text is
/// shown as it arrives.
static HOLD_STREAM_FOR_THINKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn new_stream_filter() -> eva_router::ThinkingStreamFilter {
    if HOLD_STREAM_FOR_THINKING.load(std::sync::atomic::Ordering::Relaxed) {
        eva_router::ThinkingStreamFilter::new()
    } else {
        eva_router::ThinkingStreamFilter::showing_at_once()
    }
}

fn note_streamed_text(raw: &str) {
    if eva_router::has_lone_closing_tag(raw) {
        HOLD_STREAM_FOR_THINKING.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

fn emit_filtered_delta(
    filter: &std::cell::RefCell<eva_router::ThinkingStreamFilter>,
    feed: &chat_live::Feed,
    chunk: &str,
) {
    let clean = filter.borrow_mut().push(chunk);
    if !clean.is_empty() {
        feed.send("delta", json!({ "delta": clean, "text": clean }));
    }
}

fn flush_filtered_delta(
    filter: std::cell::RefCell<eva_router::ThinkingStreamFilter>,
    feed: &chat_live::Feed,
) {
    let tail = filter.into_inner().finish();
    if !tail.is_empty() {
        feed.send("delta", json!({ "delta": tail, "text": tail }));
    }
}

/// SSE twin of `api_chat_dot`: `status` events while the turn runs, then one terminal `reply` or
/// `error` event. `: ping` comments every 10s keep Cloudflare (~100s idle cut-off) from dropping it.
/// v0.9.0: additive `activity` events (an [`activity::ActivitySnapshot`]) whenever the turn's
/// activity changes, the first one before any `status` and the last one just before the terminal event.
async fn api_chat_dot_stream(
    State(st): State<AppState>,
    routed: Option<axum::Extension<chat_route::Endpoint>>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
    headers: HeaderMap,
    Path(dot_id): Path<String>,
    Json(body): Json<ChatInput>,
) -> Response {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    let user_text = body.message.trim().to_string();
    if user_text.is_empty() && body.files.is_empty() {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": "Empty message"}))).into_response();
    }
    let (chat_engine, chat_mode, chat_model) = match parse_chat_turn_overrides(&body) {
        Ok(triple) => triple,
        Err(resp) => return resp,
    };
    let separate = is_separate_notices(body.notices.as_deref());
    let latest_message_id = match latest_chat_message_id(&headers) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let user_text = st
        .db
        .secrets_vault
        .obfuscate_if_enabled(&st.db, &user_text)
        .text;
    let chat_engine = chat_engine.or_else(|| routed.is_none().then(|| st.cfg.chat_engine_for(&dot_id)));
    let engine = chat_engine.unwrap_or_else(|| st.cfg.chat_engine_for(&dot_id));
    if let Err(e) = st.db.check_files(&dot_id, &body.thread_id, &body.files, engine) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": e, "code": "chat_file" }))).into_response();
    }
    let (tx, rx) = mpsc::unbounded_channel::<Event>();
    let desktop = if headers.contains_key("x-eva-local-desktop") {
        let guarded = routed.is_some() && query.is_none() && dot_id == "eva"
            && chat_engine == Some(config::ChatEngine::Harness) && chat_mode.as_deref() == Some("chat")
            && latest_message_id.is_some() && body.route.is_some();
        match local::plugin_desktop::chat::open(&st.db, &headers, peer.map(|p| p.0.0), guarded, &body.thread_id, &tx).await {
            Ok(turn) => Some(turn),
            Err(resp) => return resp,
        }
    } else { None };
    // An agent with models of its own, or one that uses this computer, keeps to its account.
    let asked = (desktop.is_none() && !headers.contains_key("x-eva-agent-routing"))
        .then_some(stand_ins::Asked { dot_id: &dot_id, selector: chat_model.as_deref() });
    let route = match chat_route::prepare(&st, &headers, routed.is_some(), body.route, chat_engine, latest_message_id, asked).await {
        Ok(route) => route,
        Err(resp) => return resp,
    };
    if body.check_sign_in {
        if let Some(sentence) = chat_route::signed_out(route.as_ref(), chat_engine).await {
            return (StatusCode::CONFLICT, Json(turn_error(&sentence))).into_response();
        }
    }
    if desktop.is_some() && route.as_ref().and_then(chat_route::Route::profile).is_none() {
        return (StatusCode::BAD_REQUEST, Json(json!({"error":"Choose a saved model account for this request.", "code":"local_desktop"}))).into_response();
    }
    let cfg = Arc::clone(&st.cfg);
    let mut db = st.db.clone();
    db.files = body.files;
    db.replace_from = body.replace_from;
    db.reviewed_agent_revision = headers.get("x-eva-agent-revision")
        .map(|v| v.to_str().ok().and_then(|s| s.parse::<i64>().ok()).unwrap_or(-1));
    db.reviewed_native_preset = match agent_spaces::routes::reviewed_preset(&headers) {
        Ok(preset) => preset,
        Err(msg) => return (StatusCode::BAD_REQUEST, Json(json!({"error":msg,"code":"chat_route"}))).into_response(),
    };
    db.mentions = desktop.is_none();
    db.direct_chat = routed.is_some() && desktop.is_none() && query.is_none()
        && headers.get("x-eva-agent").is_some_and(|s|s=="active")
        && local::plugin_desktop::same_computer(peer.map(|p|p.0.0),&headers);
    db.hub_chat = !db.direct_chat && routed.is_some() && desktop.is_none() && query.is_none()
        && db.reviewed_agent_revision.is_some() && !body.thread_id.is_empty()
        && work_access::chat_owner(&st, peer.clone(), &headers, true).await;
    if db.hub_chat && engine == config::ChatEngine::Harness && latest_message_id.is_some()
        && chat_mode.as_deref() != Some("plan") {
        db.hosted_mode_owner = asking_off::verified_mode_owner(&st, peer.clone(), &headers, true).await;
    }
    db.hub_skills = db.hub_chat && db.files.is_empty();
    db.hub_dream = db.hub_skills
        && agent_spaces::load(&st.db, &dot_id).ok().flatten().is_some_and(|p| p.options.hosted_dream);
    db.project_access = {
        use agent_spaces::access::Access;
        let sent = Access::parse(headers.get("x-eva-project-access").and_then(|v| v.to_str().ok()));
        let agent = agent_spaces::load(&st.db, &dot_id).ok().flatten();
        let level = eva_worklevel::current_level(&st.db.data_dir());
        let free = Access::Smart.limited(db.direct_chat, agent.as_ref(), "", level) == Access::Smart;
        chat_mode::for_turn(&st.db, &dot_id, &body.thread_id, sent, free)
    };
    if let Some(review)=headers.get("x-eva-agent-routing"){
        if review!="reviewed" || !db.direct_chat || route.is_none() ||
            chat_engine!=Some(config::ChatEngine::Harness) || latest_message_id.is_none(){
            return (StatusCode::BAD_REQUEST, Json(json!({"error":"Review these models in Eva Native Chat.","code":"chat_route"}))).into_response();
        }
        let profile=route.as_ref().and_then(chat_route::Route::profile);
        match agent_spaces::routes::prepare(&st,&db,&dot_id,profile,chat_model.as_deref()).await{
            Ok(plan)=>db.model_routes=Some(Arc::new(plan)),
            Err(msg)=>return (StatusCode::CONFLICT,Json(json!({"error":msg,"code":"chat_route"}))).into_response(),
        }
    } else if desktop.is_none() {
        let profile = route.as_ref().and_then(chat_route::Route::profile);
        db.stand_ins = stand_ins::prepare(&st, &dot_id, engine, profile, chat_model.as_deref()).await.map(Arc::new);
    }
    let tid = body.thread_id;
    let questions = Arc::clone(&st.questions);
    let turn_opts = agent::TurnRunOptions {
        desktop,
        latest_message_id,
        route,
        chat_engine,
        chat_mode,
        chat_model,
        questions: Some(Arc::clone(&questions)),
        work_sessions: st.work_sessions.clone(),
        local_mcp_url: Some(freehand_chat::local_mcp_url_for_bind(&st.cfg.server.bind)),
        api_bearer: st.api_bearer.clone(),
    };
    // `feed` also keeps what was shown, so the page can come back to it (`chat_live`).
    let feed = chat_live::Feed::new(tx, &dot_id, &tid);
    answer_chat(cfg, db, ChatTurn { dot_id, tid, actor, user_text, separate, opts: turn_opts }, questions, feed, None);
    chat_live::stream(rx)
}

/// One question to an agent, with everything that was decided about it.
struct ChatTurn {
    dot_id: String,
    tid: String,
    actor: String,
    user_text: String,
    separate: bool,
    opts: agent::TurnRunOptions,
}

/// Detached on purpose: if the client disconnects, sends fail silently and the turn still completes + saves.
/// `saved` hears when the question is in the chat. It hears nothing when the question was refused.
fn answer_chat(
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    turn: ChatTurn,
    questions: Arc<questions_api::QuestionBroker>,
    feed: chat_live::Feed,
    saved: Option<tokio::sync::oneshot::Sender<()>>,
) -> tokio::task::JoinHandle<Result<(), String>> {
    let ChatTurn { dot_id, tid, actor, user_text, separate, opts: turn_opts } = turn;
    tokio::spawn(async move {
        let mut broker_rx = questions.subscribe();
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        let fwd_feed = feed.clone();
        let fwd_dot = dot_id.clone();
        let fwd_tid = tid.clone();
        let forwarder = tokio::spawn(async move {
            let forward_one = |ev: questions_api::BrokerEvent| match ev {
                questions_api::BrokerEvent::QuestionsPending {
                    dot_id: d,
                    thread_id: t,
                    batch,
                } if d == fwd_dot && t == fwd_tid => {
                    fwd_feed.send("questions", json!({ "batch": batch, "dot_id": d, "thread_id": t }));
                }
                questions_api::BrokerEvent::TodoUpdated {
                    dot_id: d,
                    thread_id: t,
                    items,
                } if d == fwd_dot && t == fwd_tid => {
                    fwd_feed.send("todo", json!({ "items": items }));
                }
                _ => {}
            };
            loop {
                tokio::select! {
                    recv = broker_rx.recv() => match recv {
                        Ok(ev) => forward_one(ev),
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    },
                    _ = &mut stop_rx => {
                        while let Ok(ev) = broker_rx.try_recv() {
                            forward_one(ev);
                        }
                        break;
                    }
                }
            }
        });

        let turn_feed = feed.clone();
        let snap_questions = Arc::clone(&questions);
        let snap_dot = dot_id.clone();
        let snap_tid = tid.clone();
        let res = tokio::task::spawn_blocking(move || {
            let feed = turn_feed;
            let (activity_feed, gauges_feed, news_feed) = (feed.clone(), feed.clone(), feed.clone());
            let activity_db = db.clone();
            let saved = std::sync::Mutex::new(saved);
            let rec = activity::TurnRecorder::pending_chat(
                &db,
                &dot_id,
                &tid,
                Box::new(move |snap| {
                    // The first activity comes right after the question was saved.
                    if !activity_feed.started() {
                        activity_feed.start(&snap.turn_id, activity_db.question_id(&snap.turn_id));
                        if let Some(saved) = saved.lock().unwrap_or_else(|p| p.into_inner()).take() {
                            let _ = saved.send(());
                        }
                    }
                    let mut enriched = snap.clone();
                    enriched.pending_questions =
                        snap_questions.list_pending(Some(&snap_dot), Some(&snap_tid));
                    enriched.todos = snap_questions.get_todos(&snap_dot, &snap_tid);
                    activity_feed.send("activity", json!(enriched));
                }),
            )
            .with_gauges(Box::new(move |gauges| gauges_feed.send("gauges", json!(gauges))))
            .with_news(Box::new(move |name, what| news_feed.send(name, what)));
            let progress = |stage: &str, text: &str, model: Option<&str>| {
                feed.send("status", sse_status_payload(stage, text, model));
            };
            let filter = std::cell::RefCell::new(new_stream_filter());
            let streamed = std::cell::RefCell::new(String::new());
            let on_delta = |text: &str| {
                #[cfg(test)]
                if !text.is_empty() && streamed.borrow().is_empty() {
                    db.first_delta.notify_one();
                }
                streamed.borrow_mut().push_str(text);
                emit_filtered_delta(&filter, &feed, text);
            };
            let turn_res = activity::run_turn_recorded_with_options(
                &cfg, &db, &dot_id, &tid, &actor, &user_text, &progress, &on_delta, &rec, turn_opts,
            );
            note_streamed_text(&streamed.borrow());
            if turn_res.is_ok() {
                flush_filtered_delta(filter, &feed);
            }
            turn_res
        })
        .await
        .unwrap_or_else(|_| Err("chat task panicked".into()));
        let _ = stop_tx.send(());
        let _ = forwarder.await;
        match res {
            Ok((saved, adc_reauth)) => {
                let view = saved.for_notices_mode(separate);
                let mut payload = json!({
                    "reply": view,
                    "notices": view.notices,
                    "tools_used": view.tools_used,
                    "adc_needs_reauth": adc_reauth,
                });
                if view.tools_used_omitted > 0 {
                    payload["tools_used_omitted"] = json!(view.tools_used_omitted);
                }
                feed.finish("reply", payload);
                Ok(())
            }
            Err(e) => {
                feed.finish("error", turn_error(&e));
                Err(e)
            }
        }
    })
}

/// A message that came without a page, in the words of whoever sent it.
struct SentHere {
    dot: String,
    thread: String,
    actor: String,
    text: String,
    /// The last message that was there when the route was chosen.
    last: i64,
    chosen: chat_route::Again,
}

/// Save it and let the agent answer. Ends when the question is in the chat, or with why it is not.
async fn take_message(st: &AppState, mut db: EvaDb, sent: SentHere) -> Result<(), String> {
    let SentHere { dot, thread, actor, text, last, chosen } = sent;
    let user_text = st.db.secrets_vault.obfuscate_if_enabled(&st.db, text.trim()).text;
    db.stand_ins = if chosen.explicit { None } else {
        stand_ins::prepare(st, &dot, chosen.engine, chosen.route.profile(), chosen.model.as_deref()).await.map(Arc::new)
    };
    let (nobody, _) = mpsc::unbounded_channel::<Event>();
    let feed = chat_live::Feed::new(nobody, &dot, &thread);
    let opts = agent::TurnRunOptions {
        desktop: None,
        latest_message_id: Some(last),
        route: Some(chosen.route),
        chat_engine: Some(chosen.engine),
        chat_mode: Some(chosen.mode.into()),
        chat_model: chosen.model,
        questions: Some(Arc::clone(&st.questions)),
        work_sessions: st.work_sessions.clone(),
        local_mcp_url: Some(freehand_chat::local_mcp_url_for_bind(&st.cfg.server.bind)),
        api_bearer: st.api_bearer.clone(),
    };
    let (saved, is_saved) = tokio::sync::oneshot::channel();
    let turn = ChatTurn { dot_id: dot, tid: thread, actor, user_text, separate: true, opts };
    let answer = answer_chat(Arc::clone(&st.cfg), db, turn, Arc::clone(&st.questions), feed, Some(saved));
    match is_saved.await {
        Ok(()) => Ok(()),
        Err(_) => answer.await.unwrap_or_else(|_| Err("chat task panicked".into())),
    }
}

/// v0.9.0: the newest turn of a thread, for a client that reconnects mid-turn.
/// `{dot_id, thread_id, running, activity: ActivitySnapshot | null}`.
async fn api_thread_activity(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(dot_id): Path<String>,
    Query(tq): Query<ThreadQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    match activity::thread_snapshot_with_broker(&st.db, &dot_id, &tq.thread_id, &st.questions) {
        Ok(snap) => Json(json!({
            "dot_id": dot_id,
            "thread_id": tq.thread_id,
            "running": snap.as_ref().is_some_and(|s| s.running),
            "activity": snap,
        }))
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

/// Stop any active chat turn running for `(dot_id, thread_id)` via `activity::cancel_thread`.
async fn api_stop_dot_turn(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(dot_id): Path<String>,
    Query(tq): Query<ThreadQuery>,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    let parsed_body = serde_json::from_slice::<Value>(&body).ok();
    let body_tid = parsed_body
        .as_ref()
        .and_then(|v| v.get("thread_id").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default();
    let steer = parsed_body
        .as_ref()
        .and_then(|v| v.get("steer").and_then(Value::as_bool))
        .unwrap_or(false);
    let thread_id = if !body_tid.trim().is_empty() {
        body_tid.trim().to_string()
    } else {
        tq.thread_id.trim().to_string()
    };
    let stopped = if steer {
        activity::cancel_thread_for_steer(&dot_id, &thread_id)
    } else {
        activity::cancel_thread(&dot_id, &thread_id)
    };
    st.db.append_audit(
        &actor,
        "chat_turn_stop",
        &format!(
            "dot={dot_id} thread={} stopped={}",
            if thread_id.is_empty() { "-" } else { &thread_id },
            stopped.len()
        ),
    );
    Json(json!({
        "ok": true,
        "dot_id": dot_id,
        "thread_id": thread_id,
        "stopped": stopped,
        "stopped_count": stopped.len(),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct SessionAllowsQuery {
    #[serde(default)]
    thread_id: String,
    #[serde(default)]
    allow_key: Option<String>,
}

async fn api_list_session_allows(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(dot_id): Path<String>,
    Query(q): Query<SessionAllowsQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    match harness_chat::session_allows_for_review(&st.db, &dot_id, &q.thread_id) {
        Ok(allows) => Json(json!({
            "dot_id": dot_id,
            "thread_id": q.thread_id,
            "allows": allows,
        }))
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_clear_session_allows(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(dot_id): Path<String>,
    Query(q): Query<SessionAllowsQuery>,
) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    let key_opt = q
        .allow_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match st.db.clear_chat_session_allows(&dot_id, &q.thread_id, key_opt) {
        Ok(cleared) => {
            st.db.append_audit(
                &actor,
                "clear_chat_session_allows",
                &format!(
                    "dot={dot_id} thread={} allow_key={} cleared={cleared}",
                    q.thread_id,
                    key_opt.unwrap_or("*"),
                ),
            );
            let allows = harness_chat::session_allows_for_review(&st.db, &dot_id, &q.thread_id)
                .unwrap_or_default();
            Json(json!({
                "ok": true,
                "dot_id": dot_id,
                "thread_id": q.thread_id,
                "cleared": cleared,
                "allows": allows,
            }))
            .into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct MemoryPatchInput {
    key: String,
    value: String,
    #[serde(default = "default_fact")]
    category: String,
    /// Set by `eva mcp`, so the list of notes shows that an agent wrote it.
    #[serde(default)]
    connected: bool,
}
fn default_fact() -> String { "fact".into() }

async fn api_patch_memory(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<MemoryPatchInput>,
) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    let origin = if body.connected { memory::Origin::Connected } else { memory::Origin::Owner };
    match st.db.save_core_note(&body.key, &body.value, &body.category, origin) {
        Ok(_) => {
            st.db.append_audit(&actor, "patch_memory", "Saved a core note");
            Json(json!({ "ok": true, "core_yaml": st.db.render_core_memory_yaml() })).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
}

async fn api_search_memory(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(sq): Query<SearchQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    let hits = st.db.search_archive(&sq.q, 20).unwrap_or_default();
    let core_yaml = st.db.render_core_memory_yaml();
    Json(json!({ "query": sq.q, "results": hits, "core_yaml": core_yaml })).into_response()
}

async fn api_compact_memory(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Body,
) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    // A caller can send {} separately from the headers. Dropping it unread can reset the response.
    phone_pair::drain_body(body).await;
    let cfg = Arc::clone(&st.cfg);
    let db = st.db.clone();
    let res = tokio::task::spawn_blocking(move || memory::compact_dot_history_lanes(&agent_spaces::routes::of(&cfg, &db, "eva")?, &db, "eva"))
        .await
        .unwrap_or_else(|_| Err("compaction panicked".into()));
    match res {
        Ok(summary) => {
            st.db.append_audit(&actor, "manual_compact", "Compacted eva chat history");
            Json(json!({ "ok": true, "summary": summary })).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_import_seeds(State(st): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    let (sc, ac) = match st.db.import_distilled_seeds() {
        Ok(counts) => counts,
        Err(_) => {
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": "Couldn't import memory. No entries changed." })))
                .into_response();
        }
    };
    st.db.append_audit(&actor, "import_distilled_seeds", &format!("core_state={sc} archive={ac}"));
    Json(json!({ "ok": true, "imported_core_state": sc, "imported_archive": ac })).into_response()
}

async fn api_send_telegram_brief(State(st): State<AppState>, headers: HeaderMap) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    // v0.9.1: through the routine runner, so a manual push never overlaps a running brief and is recorded.
    let cfg = Arc::clone(&st.cfg);
    let db = st.db.clone();
    let res = tokio::task::spawn_blocking(move || {
        if !routines::brief_delivery_ready(&cfg) {
            return Err("EVA_TELEGRAM_BOT_TOKEN not configured or Telegram is off".to_string());
        }
        let text: routines::TextSink = Arc::new(std::sync::Mutex::new(None));
        let opts = routines::StartOpts {
            trigger: "manual".into(),
            scheduled_for: None,
            late_by_secs: None,
            timeout: Duration::from_secs(cfg.routines.morning_brief_timeout_secs.max(5)),
            record_turn: true,
        };
        match routines::start_morning_brief(&cfg, &db, opts, None, Some(text.clone())) {
            routines::Started::Skipped { .. } => Err("The morning brief is already running; nothing new was started.".to_string()),
            routines::Started::Started { done, .. } => {
                let run = done.recv().map_err(|_| "brief runner stopped".to_string())?;
                let brief = text.lock().map(|t| t.clone()).ok().flatten().unwrap_or_default();
                if run.outcome == "ok" || run.outcome == "partial" { Ok((brief, run)) } else { Err(run.reason.unwrap_or_else(|| run.outcome.clone())) }
            }
        }
    })
    .await
    .unwrap_or_else(|_| Err("brief panicked".into()));
    match res {
        Ok((brief, run)) => {
            st.db.append_audit(&actor, "send_telegram_brief", "Manual brief pushed to Telegram");
            Json(json!({ "ok": true, "brief": brief, "run": run })).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_update_dot(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(dot): Json<DotProfile>,
) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    // The safety level is a ceiling: a capability above it is refused unless it is unchanged.
    if !matches!(agent_spaces::load(&st.db,&dot.id),Ok(None)) || dot.id.starts_with("agent-") {
        return (StatusCode::CONFLICT,Json(json!({"error":"Use Agents to update this profile."}))).into_response();
    }
    let previous = st.db.get_dot(&dot.id).ok().flatten().map(|d| d.capability);
    if previous.as_deref().map(str::trim) != Some(dot.capability.trim()) {
        let work = eva_worklevel::current_level(&st.db.data_dir());
        let needs = eva_worklevel::needs_for_capability(&dot.capability);
        if let Err(r) = eva_worklevel::check_ceiling(work, needs, "This agent capability") {
            return (StatusCode::CONFLICT, Json(r.to_json())).into_response();
        }
    }
    match st.db.upsert_dot(&dot) {
        Ok(()) => {
            st.db.append_audit(&actor, "update_dot", &format!("id={} cap={}", dot.id, dot.capability));
            Json(json!({ "ok": true })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct SpaceInput {
    id: Option<String>,
    space: String,
    title: String,
    body_md: String,
}

async fn api_save_space(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SpaceInput>,
) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    match st.db.upsert_space_page(body.id.as_deref(), &body.space, &body.title, &body.body_md, &actor) {
        Ok(page) => {
            st.db.append_audit(&actor, "save_space", &format!("{}/{}", page.space, page.title));
            Json(json!({ "page": page })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct ApprovalsQuery {
    #[serde(default)]
    status: String,
}

/// `pending` (default / empty) keeps only pending cards; `all` keeps everything.
fn filter_approvals(cards: Vec<ApprovalCard>, status: &str) -> Result<Vec<ApprovalCard>, String> {
    match status.trim().to_ascii_lowercase().as_str() {
        "" | "pending" => Ok(cards.into_iter().filter(|a| a.status == "pending").collect()),
        "all" => Ok(cards),
        other => Err(format!("Unknown status `{other}` (expected pending|all)")),
    }
}

async fn api_list_approvals(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ApprovalsQuery>,
) -> impl IntoResponse {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    let cards = st.db.list_approvals(200).unwrap_or_default();
    match filter_approvals(cards, &q.status) {
        Ok(approvals) => {
            let pending = approvals.iter().filter(|a| a.status == "pending").count();
            let approvals = approvals_exec::cards_json(&st.db, &approvals, &st.cfg.workbench.wb_bin);
            Json(json!({ "approvals": approvals, "pending": pending })).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response(),
    }
}

fn default_launch_dot_id() -> String {
    "eva".to_string()
}

#[derive(Deserialize)]
struct LaunchWbInput {
    #[serde(default = "default_launch_dot_id")]
    dot_id: String,
    #[serde(default, alias = "folder")]
    repo: String,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    profile: String,
    #[serde(default)]
    workflow: String,
    #[serde(default)]
    task: String,
}

async fn api_launch_wb(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LaunchWbInput>,
) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    let dot_id_clean = {
        let trimmed = body.dot_id.trim();
        if trimmed.is_empty() { "eva" } else { trimmed }
    };
    let Some(dot) = st.db.get_dot(dot_id_clean).ok().flatten() else {
        return (StatusCode::NOT_FOUND, Json(json!({"error": "Dot not found"}))).into_response();
    };
    let cap = CapabilityLevel::from_str_lossy(&dot.capability);
    if let Err(e) = cap.allows(ActionKind::LaunchWorkbenchRun) {
        st.db.append_audit(&actor, "policy_denied", &format!("dot={} err={e}", dot.id));
        return (StatusCode::FORBIDDEN, Json(json!({ "error": e, "code": "policy_denied" }))).into_response();
    }
    let task_trimmed = body.task.trim();
    if task_trimmed.is_empty() {
        return (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": "Write the task for this run first.", "code": "empty_task" })),
        )
            .into_response();
    }

    // The folder limit is enforced inside `launch_wb_task`; asking here first gives the
    // refusal its own status and code instead of the launch's 502. When `repo`/`folder` and
    // `project_id` are empty or omitted ("No project"), auto-provision `<data_dir>/workspaces/scratch`
    // as a valid git repo so launching from Chat (`Start run…`) or Runs never fails.
    let mut wb = route::effective_workbench(&st.cfg, &st.db);
    let requested_repo = body.repo.trim();
    let requested_project = body
        .project_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let resolved_folder = if requested_repo.is_empty() {
        if let Some(pid) = requested_project {
            let proj = crate::projects::list_projects(&st.db)
                .ok()
                .and_then(|list| list.into_iter().find(|p| p.id == pid));
            let Some(proj) = proj else {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "error": "Project not found.", "code": "project_not_found" })),
                )
                    .into_response();
            };
            if !proj.shown {
                return (
                    StatusCode::FORBIDDEN,
                    Json(json!({
                        "error": route::switched_off_sentence(&proj.name),
                        "code": "folder_not_allowed"
                    })),
                )
                    .into_response();
            }
            let folder_str = proj.folder.clone();
            match run_folders::check(&wb, &folder_str) {
                Ok(real) => real.display().to_string(),
                Err(r) => {
                    st.db.append_audit(
                        &actor,
                        "launch_wb_refused",
                        &format!("dot={} repo={} code={}", dot.id, folder_str, r.code()),
                    );
                    return folder_refusal(&r);
                }
            }
        } else {
            let scratch_dir = st.db.data_dir().join("workspaces").join("scratch");
            let real = match run_folders::ensure_git_scratch_dir(&scratch_dir) {
                Ok(p) => p,
                Err(e) => {
                    let r = run_folders::Refusal::Scratch(scratch_dir.display().to_string(), e);
                    st.db.append_audit(
                        &actor,
                        "launch_wb_refused",
                        &format!("dot={} repo=auto-scratch code={}", dot.id, r.code()),
                    );
                    return folder_refusal(&r);
                }
            };
            let s = real.display().to_string();
            wb.run_folders.push(s.clone());
            s
        }
    } else if let Some(name) = requested_repo.strip_prefix(run_folders::NEW_PREFIX) {
        let config = wb.clone();
        let name = name.to_owned();
        let created = tokio::task::spawn_blocking(move || {
            let dest = run_folders::new_destination(&config, &name)?;
            run_folders::create_destination(&config, &dest)
        }).await;
        match created {
            Ok(Ok(real)) => real.display().to_string(),
            Ok(Err(why)) => return (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({
                "error": why, "code": "invalid_folder_name"
            }))).into_response(),
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    } else if requested_repo.eq_ignore_ascii_case(run_folders::SCRATCH_WORD) {
        match run_folders::check(&wb, requested_repo) {
            Ok(real) => match run_folders::ensure_git_scratch_dir(&real) {
                Ok(git_ready) => git_ready.display().to_string(),
                Err(e) => {
                    let r = run_folders::Refusal::Scratch(real.display().to_string(), e);
                    st.db.append_audit(
                        &actor,
                        "launch_wb_refused",
                        &format!("dot={} repo=scratch code={}", dot.id, r.code()),
                    );
                    return folder_refusal(&r);
                }
            },
            Err(r) => {
                st.db.append_audit(
                    &actor,
                    "launch_wb_refused",
                    &format!("dot={} repo={} code={}", dot.id, requested_repo, r.code()),
                );
                return folder_refusal(&r);
            }
        }
    } else {
        match run_folders::check(&wb, requested_repo) {
            Ok(real) => real.display().to_string(),
            Err(r) => {
                st.db.append_audit(
                    &actor,
                    "launch_wb_refused",
                    &format!("dot={} repo={} code={}", dot.id, requested_repo, r.code()),
                );
                return folder_refusal(&r);
            }
        }
    };

    let wf = if body.workflow.trim().is_empty() {
        route::DEFAULT_WORKFLOW.to_string()
    } else {
        body.workflow.trim().to_string()
    };
    let task = task_trimmed.to_string();
    // v0.9.4: the run route applies here too (under `agy-only` the profile is always `agy-cli`).
    let policy = route::launch_policy(&st.cfg, &st.db, None);
    let requested_prof = if body.profile.trim().is_empty() {
        route::first_pick(&st.cfg, &st.db).0
    } else {
        body.profile.trim().to_string()
    };
    let prof = if policy == route::POLICY_AGY_ONLY {
        route::AGY_PROFILE.to_string()
    } else {
        requested_prof
    };
    let repo_for_wb = resolved_folder.clone();
    let p2 = prof.clone();
    let wf2 = wf.clone();
    let task2 = task.clone();
    let work = eva_worklevel::current_level(&st.db.data_dir());
    let res = tokio::task::spawn_blocking(move || {
        let msg = wb_plugin::launch_wb_task(&wb, &repo_for_wb, &p2, &wf2, &task2, policy, work)?;
        let run_id = wb_plugin::id_of_started(&wb.wb_bin, &msg);
        Ok::<_, String>((msg, run_id))
    })
    .await
    .unwrap_or_else(|_| Err("launch panicked".into()));

    match res {
        Ok((msg, run_id)) => {
            route::record_launch(
                &st.db,
                "api",
                &actor,
                &resolved_folder,
                &prof,
                &wf,
                policy,
                &task,
                &msg,
                None,
            );
            st.db.append_audit(
                &actor,
                "launch_wb_run",
                &format!("dot={} repo={} profile={prof} policy={policy}", dot.id, resolved_folder),
            );
            Json(json!({
                "ok": true,
                "output": msg,
                "run_id": run_id,
                "folder": resolved_folder,
                "workflow": wf,
                "agent": prof,
            }))
            .into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": e }))).into_response(),
    }
}

/// The answer for a folder a run may not start in (`run_folders::Refusal`): 403 for a folder
/// outside the allowed ones, 422 for a missing folder or none named, each with its `code`.
fn folder_refusal(r: &run_folders::Refusal) -> Response {
    let status = match r {
        run_folders::Refusal::Outside(_) => StatusCode::FORBIDDEN,
        run_folders::Refusal::Scratch(..) => StatusCode::INTERNAL_SERVER_ERROR,
        run_folders::Refusal::NoFolder | run_folders::Refusal::Missing(_) => StatusCode::UNPROCESSABLE_ENTITY,
    };
    (status, Json(json!({ "error": r.sentence(), "code": r.code() }))).into_response()
}

#[derive(Deserialize)]
struct LaunchSwarmInput {
    repo: String,
    manifest_json: String,
}

async fn api_launch_swarm(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<LaunchSwarmInput>,
) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    // v0.9.4: a swarm runs several agents of its own choosing; under `agy-only` nothing but agy may run.
    if route::current_policy(&st.cfg, &st.db).policy == route::POLICY_AGY_ONLY {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "error": "Runs are set to Antigravity only, and a swarm uses other agents, so Eva did not start it.", "code": "agy_only" })),
        )
            .into_response();
    }
    let work = eva_worklevel::current_level(&st.db.data_dir());
    if work == eva_worklevel::WorkLevel::Safe {
        let r = eva_worklevel::check_ceiling(work, eva_worklevel::WorkLevel::Balanced, "A swarm")
            .expect_err("Safe is below Balanced");
        let mut body = r.to_json();
        body["error"] = json!(wb_plugin::safe_refuses_swarm());
        return (StatusCode::CONFLICT, Json(body)).into_response();
    }
    // Enforced inside `launch_wb_swarm`; asked here first for the status and code (see `api_launch_wb`).
    let wb = route::effective_workbench(&st.cfg, &st.db);
    if let Err(r) = run_folders::check(&wb, &body.repo) {
        st.db.append_audit(&actor, "launch_wb_refused", &format!("swarm repo={} code={}", body.repo, r.code()));
        return folder_refusal(&r);
    }
    let repo = body.repo.clone();
    let mjson = body.manifest_json.clone();
    let res = tokio::task::spawn_blocking(move || wb_plugin::launch_wb_swarm(&wb, &repo, &mjson, work))
        .await
        .unwrap_or_else(|_| Err("swarm panicked".into()));
    match res {
        Ok(val) => {
            st.db.append_audit(&actor, "launch_wb_swarm", &format!("repo={}", body.repo));
            Json(json!({ "ok": true, "result": val })).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, Json(json!({ "error": e }))).into_response(),
    }
}

async fn api_evidence_check(
    State(st): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<evidence_gate::EvidenceCheckInput>,
) -> impl IntoResponse {
    let actor = match check_cf_access(&st.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e.into_response(),
    };
    evidence_check(st, actor, "api", body).await.into_response()
}

/// v0.9.2: the same check on the local Unix socket (no bearer, no Cloudflare header: the socket's
/// file permission is the check).
async fn api_evidence_check_local(State(st): State<AppState>, Json(body): Json<evidence_gate::EvidenceCheckInput>) -> Response {
    evidence_check(st, "local-socket".into(), "local_socket", body).await.into_response()
}

/// Runs the gate, stores the check (linked to its run) and answers `{ok, result, check}`.
async fn evidence_check(st: AppState, actor: String, via: &'static str, body: evidence_gate::EvidenceCheckInput) -> Json<Value> {
    let cfg = Arc::clone(&st.cfg);
    let given = body.run_id.clone();
    // The run link is decided when the check arrives ("the run that is running at that moment").
    let (run_id, linked_by) = tokio::task::spawn_blocking(move || runs::link_for_check(&cfg, given.as_deref())).await.unwrap_or((None, None));
    let lanes = st.cfg.answering_lanes();
    let title = body.title.clone();
    let verdict = tokio::task::spawn_blocking(move || evidence_gate::run_evidence_gate_lanes(&lanes, &body))
        .await
        .unwrap_or_else(|_| evidence_gate::EvidenceVerdict {
            verdict: "BLOCK".into(),
            evidence_sufficiency_pct: 0,
            send_allowed: false,
            risk_score: 100,
            hazards: vec!["Evidence gate worker panicked".into()],
            summary: "Fail-closed block.".into(),
            judge_model: "error".into(),
            judge_tier: "offline".into(),
            deterministic_secret_hits: vec![],
            small_checks: vec![],
            duration_ms: 0,
        });
    st.db.append_audit(
        &actor,
        "evidence_gate_check",
        &format!(
            "title={} verdict={} evidence={}% send_allowed={} via={via} run={}",
            title,
            verdict.verdict,
            verdict.evidence_sufficiency_pct,
            verdict.send_allowed,
            run_id.as_deref().unwrap_or("-")
        ),
    );
    let check = runs::store_evidence_check(&st.db, &verdict, &title, via, &actor, run_id.as_deref(), linked_by);
    Json(json!({ "ok": true, "result": verdict, "check": check }))
}

fn parse_home_arg(args: &[String]) -> Result<(Option<std::path::PathBuf>, Vec<String>), String> {
    let mut home_override = None;
    let mut remaining = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if (arg == "--home" || arg.starts_with("--home=")) && home_override.is_some() {
            return Err("eva-d: specify --home only once".to_string());
        }
        if arg == "--home" {
            let Some(val) = args.get(i + 1) else {
                return Err("eva-d: --home requires a non-empty directory path".to_string());
            };
            let trimmed = val.trim();
            if trimmed.is_empty() || trimmed.starts_with('-') {
                return Err("eva-d: --home requires a non-empty directory path".to_string());
            }
            home_override = Some(std::path::PathBuf::from(trimmed));
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--home=") {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                return Err("eva-d: --home requires a non-empty directory path".to_string());
            }
            home_override = Some(std::path::PathBuf::from(trimmed));
            i += 1;
        } else {
            remaining.push(arg.clone());
            i += 1;
        }
    }
    Ok((home_override, remaining))
}

/// Hold an OS lock for the life of this daemon. Opening the same database a
/// second time would otherwise run recovery against the first daemon's live
/// chats. The file stays in place. The OS releases its lock even on a crash.
fn lock_daemon_home(data_dir: &std::path::Path) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("Cannot create the Eva folder ({e})."))?;
    let file = std::fs::File::options().read(true).write(true).create(true).truncate(false)
        .open(data_dir.join("eva-d.lock")).map_err(|e| format!("Cannot open the Eva service lock ({e})."))?;
    file.try_lock().map_err(|error| match error {
        std::fs::TryLockError::WouldBlock => "Eva is already running for this data folder. Open the running app or use 'eva service status'.".to_owned(),
        std::fs::TryLockError::Error(e) => format!("Cannot lock the Eva data folder ({e})."),
    })?;
    Ok(file)
}

#[test]
fn daemon_home_lock_excludes_duplicate_recovery_and_releases_on_exit() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("first");
    let first = lock_daemon_home(&home).unwrap();
    assert!(lock_daemon_home(&home.join(".")).unwrap_err().contains("already running"));
    let other = lock_daemon_home(&dir.path().join("second")).unwrap();
    assert!(!home.join("eva.db").exists());
    drop(first);
    let _next = lock_daemon_home(&home).unwrap();
    drop(other);
}

fn main() {
    // ssh started this program to ask a question. It carries that to the running Eva and ends.
    if let Some(socket) = std::env::var_os(eva_machines::askpass::SOCKET_ENV) {
        std::process::exit(eva_machines::askpass::ask(std::path::Path::new(&socket)));
    }
    // The screen helper owns a single Chrome child. Keep it single threaded
    // while passing the two private pipe handles to the browser.
    if std::env::args_os().skip(1).eq(["screen-host"]) {
        eva_worklevel::mark_started_by_eva();
        agent_screen::serve();
        return;
    }
    // Beside a sign-in window: it ends the window when Eva is gone.
    if std::env::args_os().nth(1).is_some_and(|word| word == "sign-in-window") {
        std::process::exit(agent_screen::keep_window(std::env::args_os().skip(2)));
    }
    if std::env::args_os().skip(1).eq(["work-host"]) {
        eva_worklevel::mark_started_by_eva();
        watch::remote::host::serve();
        return;
    }
    if std::env::args_os().nth(1).is_some_and(|word| word == "small-browser") {
        match std::env::args_os().skip(2).collect::<Vec<_>>().as_slice() {
            [] => return local::small_browser::answer(false),
            [get] if get == "get" => return local::small_browser::answer(true),
            _ => {}
        }
    }
    programs::reach();
    serve_daemon();
}

#[tokio::main]
async fn serve_daemon() {
    // Everything the daemon starts (chat commands, workers, lookups) carries this mark, so none of
    // it can raise the safety level through `eva level`. First thing, before any work is started.
    caller::note_start();
    eva_worklevel::mark_started_by_eva();
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let (home_override, args) = match parse_home_arg(&raw_args) {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };
    if let Some(dir) = home_override {
        config::set_home_override(dir);
    }
    // Help, version checks and typos must never start a second service.
    match args.as_slice() {
        [] => {}
        [flag] if matches!(flag.as_str(), "--version" | "-V") => {
            println!("eva-d {VERSION}");
            return;
        }
        [flag] if matches!(flag.as_str(), "--help" | "-h" | "help") => {
            println!(
                "Eva background service\n\n\
                 Usage: eva-d [--home <DIR>]\n       eva-d [--home <DIR>] evidence-check --help\n\n\
                 Run without a command to start Eva. Use --home to select the data folder.\n\
                 Use eva service status to check a running service.\n\
                 Use eva-d check-settings <FILE> to check a settings file without starting Eva.\n\n\
                 -h, --help       Show this help\n\
                 -V, --version    Show the version"
            );
            return;
        }
        [command, rest @ ..] if command == "evidence-check" => {
            std::process::exit(local_socket::evidence_check_cli(rest));
        }
        [command, rest @ ..] if command == "check-settings" => {
            std::process::exit(settings_health::check_settings_cli(rest));
        }
        _ => {
            eprintln!("eva-d: unexpected arguments. Run eva-d --help for usage.");
            std::process::exit(2);
        }
    }
    let data_dir = default_data_dir();
    // Before the settings are read with their keys, and before anything is started: no agent,
    // command, terminal or Git filter inherits them.
    eva_router::take_own_keys(settings_health::google_key_variables(&data_dir));
    eva_router::take_own_keys(eva_webtools::KITESURF_KEYS);
    if data_dir != config::usual_data_dir() {
        eva_worklevel::name_data_folder(&data_dir);
    }
    let mut loaded = match settings_health::load_or_last_good(&data_dir) {
        Ok(loaded) => loaded,
        Err(problem) => {
            eprintln!("{}", problem.message);
            std::process::exit(1);
        }
    };
    if let Some(problem) = &loaded.instead_of {
        eprintln!("{}", settings_health::last_good_notice(&data_dir, problem));
    }
    eprintln!("{}", loaded.startup_report());
    loaded.config.settings_watch = settings_health::SettingsWatch::started(&data_dir, &loaded);
    let settings_text = loaded.text.filter(|_| loaded.instead_of.is_none());
    let cfg = Arc::new(loaded.config);
    if cfg.lanes_override_models {
        eprintln!("Both [[lanes]] and [models] are set in eva.toml; using [[lanes]].");
    }
    let _home_lock = lock_daemon_home(&data_dir).unwrap_or_else(|message| {
        eprintln!("{message}");
        std::process::exit(1)
    });
    // Reserve the address before any database migration, recovery or jobs.
    // This also protects upgrades from a running version without the lock.
    let listener = tokio::net::TcpListener::bind(&cfg.server.bind).await.unwrap_or_else(|error| {
        eprintln!("Eva cannot listen on {} ({error}). Check 'eva service status' before starting another service.", cfg.server.bind);
        std::process::exit(1)
    });
    // Her rules need the real port, so she does not start without it.
    let port = listener.local_addr().expect("a listening address has a port").port();
    agent_screen::serving(port);
    eva_approvals::serving(port);
    caller::serving(port);
    eva_approvals::keeps_data_in(&data_dir);
    cfg.protect_secret_files();
    eva_notify::app::keeps_data_in(&data_dir);
    // This Eva owns the folder now, so a sign-in window that is still open there belongs to nobody.
    agent_screen::clear_windows(&data_dir);
    let (db, (sc, ac)) = EvaDb::open_daemon(&data_dir).expect("failed initializing Eva SQLite DB");
    // The owner's model order (if any) is laid over the file before anything asks for the lanes.
    model_order::load_into(&cfg, &db);
    vertex_accounts::load_keys_at_start(&cfg, &db, eva_plugins::PatientVault::for_dir(&data_dir, config::VAULT_PATIENCE));
    eva_turns::keep_facts_in(&data_dir);
    if let Err(e) = eva_plugins::PluginStore::open_default(&data_dir).and_then(|store| store.close_for_older_versions()) {
        eprintln!("plugins: could not check the saved limits: {e}");
    }
    match activity::recover_interrupted(&db) {
        Ok(0) => {}
        Ok(n) => db.append_audit("eva-d", "turns_interrupted", &format!("{n} turn(s) were running when eva-d stopped; marked interrupted")),
        Err(e) => eprintln!("activity: boot recovery failed: {e}"),
    }
    // Undo belongs to the page that offered it. What was deleted before this start goes now.
    if let Err(e) = db.purge_deleted_threads(0) {
        eprintln!("chats: removing deleted chats failed: {e}");
    }
    match work_sessions::recover_interrupted(&db) {
        Ok(0) => {}
        Ok(n) => db.append_audit("eva-d", "work_sessions_interrupted", &format!("{n} work session(s) were active when eva-d stopped; marked interrupted")),
        Err(e) => eprintln!("work_sessions: boot recovery failed: {e}"),
    }
    // v0.9.1: a decision command cut off by the stop "may have run"; one claimed but never started did not.
    match approvals_exec::recover(&db) {
        Ok((0, 0)) => {}
        Ok((u, f)) => db.append_audit("eva-d", "approvals_recovered", &format!("{u} decision(s) may have run (uncertain), {f} never started (failed)")),
        Err(e) => eprintln!("approvals: boot recovery failed: {e}"),
    }
    let interrupted_runs = match routines::recover(&db) {
        Ok(v) => {
            if !v.is_empty() {
                db.append_audit("eva-d", "routines_interrupted", &format!("{} routine run(s) were running when eva-d stopped; marked interrupted", v.len()));
            }
            v
        }
        Err(e) => {
            eprintln!("routines: boot recovery failed: {e}");
            Vec::new()
        }
    };
    let interrupted_custom_runs = match custom_routines::recover(&db) {
        Ok(v) => {
            if !v.is_empty() {
                db.append_audit("eva-d", "custom_routines_interrupted", &format!("{} custom routine run(s) were running when eva-d stopped; marked interrupted", v.len()));
            }
            v
        }
        Err(e) => {
            eprintln!("custom_routines: boot recovery failed: {e}");
            Vec::new()
        }
    };
    if let Err(e) = open_folder::recover(&db) {
        eprintln!("open_folder: {e}");
    }
    if let Err(e) = agent_spaces::suggestions::recover(&db) {
        eprintln!("agent_spaces: could not settle unfinished setups: {e}");
    }
    if let Err(e) = agent_spaces::steps::upgrade(&db) {
        eprintln!("agent_spaces: could not read the steps of older setups: {e}");
    }
    db.append_audit(
        "eva-d",
        "boot",
        &format!("v{VERSION} listening on {} (imported seeds: state={sc}, archive={ac})", cfg.server.bind),
    );

    let health_cache = Arc::new(RwLock::new(CachedSystemHealth {
        models: Vec::new(),
        skills: Vec::new(),
        workbench: json!({ "instances": [] }),
        refreshed_at: None,
    }));

    // Only completed, explicitly eligible turns have a pending Dream review.
    agent_spaces::learning::resume(&cfg, &db);

    // 1. Background non-blocking health/model/wb cache refresher (keeps UI loads < 10ms!)
    {
        let h_cfg = Arc::clone(&cfg);
        let h_cache = Arc::clone(&health_cache);
        tokio::spawn(async move {
            loop {
                let c = Arc::clone(&h_cfg);
                let fresh = tokio::task::spawn_blocking(move || {
                    self_check::look_again_for_keys(&c, false);
                    CachedSystemHealth {
                        models: router::probe_all_for_config(&c),
                        skills: agent::discover_skills(&c.connectors.skills_dirs),
                        workbench: wb_plugin::fetch_wb_status(&c.workbench),
                        refreshed_at: Some(std::time::Instant::now()),
                    }
                })
                .await;
                if let Ok(val) = fresh {
                    if let Ok(mut guard) = h_cache.write() {
                        *guard = val;
                    }
                }
                // A change of the model order wakes the refresher early.
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(20)) => {}
                    _ = health_wake().notified() => {}
                }
            }
        });
    }

    // 2. Connector registry: cached background health probe of omp's MCP servers (no model calls).
    connectors::spawn(Arc::clone(&cfg), db.clone());

    // 3. Routines (v0.9.1 runner): Workbench watcher (the read-only Sentinel poll), Vertex watchdog,
    // morning brief, and custom routines. Each run is recorded; overlaps are skipped; failures produce one notice.
    routines::spawn(Arc::clone(&cfg), db.clone(), interrupted_runs, interrupted_custom_runs);
    // Without any other model, a ChatGPT sign-in answers. Only Codex can say whether there is one.
    let (own, saved) = (Arc::clone(&cfg), db.clone());
    tokio::spawn(async move { agent_profiles::lent::look(&own, &saved).await });

    // Automatic notes that nothing used for 90 days leave recall. They stay in Settings.
    if let Err(e) = db.set_unused_notes_aside() {
        eprintln!("memory: unused notes were not checked: {e}");
    }

    // 4. Local Unix socket (v0.9.2): health + evidence check only, no bearer.
    let sock_path = local_socket::socket_path();
    let unix_listener = if cfg.server.local_socket {
        match local_socket::bind(&sock_path) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("local socket: not listening: {e}");
                None
            }
        }
    } else {
        None
    };

    let api_bearer: Option<Arc<str>> = load_secret("EVA_API_BEARER_TOKEN")
        .as_deref()
        .and_then(|s| normalize_bearer(Some(s)))
        .map(Arc::from);
    let questions = Arc::new(questions_api::QuestionBroker::new());
    let terminal = terminal_api::build_terminal_manager(&cfg, db.clone());
    let work_sessions = Arc::new(work_sessions::WorkSessionManager::new(
        Arc::clone(&cfg),
        db.clone(),
    ));
    db.computers.sessions_are(&cfg, &work_sessions);
    tokio::spawn(Arc::clone(&work_sessions).resume_goals());
    // What terminals wrote while eva-d was away. There can be thousands of chats, so nobody waits.
    {
        let sessions = Arc::clone(&work_sessions);
        std::thread::spawn(move || sessions.follow_terminals());
    }
    {
        let reaper = Arc::clone(&terminal);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                interval.tick().await;
                let _ = reaper.reap_idle_sessions();
            }
        });
    }
    {
        let copies = work_sessions.copies.clone();
        tokio::spawn(async move {
            let mut hourly = tokio::time::interval_at(tokio::time::Instant::now() + Duration::from_secs(60), Duration::from_secs(3600));
            hourly.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                hourly.tick().await;
                let copies = copies.clone();
                let _ = tokio::task::spawn_blocking(move || copies.tidy()).await;
            }
        });
    }
    let state = AppState {
        cfg: Arc::clone(&cfg),
        db,
        health_cache,
        api_bearer,
        local_socket: unix_listener.is_some(),
        auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
        phone: Default::default(),
        questions,
        terminal,
        work_sessions: Some(work_sessions),
    };
    let bearer_enforced = state.api_bearer.is_some();
    #[cfg(windows)]
    if projects_api::windows_pipe::enabled(&cfg) {
        let projects = projects_api::ProjectsState::new(cfg.clone(), state.db.clone(), true);
        let door = caller::Door::new(Arc::clone(&state.terminal));
        if let Err(e) = projects_api::windows_pipe::start(projects, door.clone()) {
            eprintln!("Windows project channel unavailable ({e}). Projects inside home still work over HTTP.");
        }
        if let Err(e) = projects_api::windows_pipe::start_work(state.clone(), door) {
            eprintln!("Windows Work channel unavailable ({e}). Paired computers can still use Chat.");
        }
    }
    let sessions = state.work_sessions.clone();
    let (doors, voice) = (state.db.doors.clone(), state.db.voice.clone());
    local_socket::remove_on_shutdown(unix_listener.is_some().then(|| sock_path.clone()), async move {
        if let Some(sessions) = sessions {
            sessions.stop_agents().await;
        }
        let _ = tokio::task::spawn_blocking(move || voice.end()).await;
        let _ = tokio::task::spawn_blocking(eva_plugins::stop_installations).await;
        // A computer that is away right now does not hold this up.
        let _ = tokio::time::timeout(Duration::from_secs(2), doors.end_all()).await;
        // Last, because a turn that still works can start another one until the end.
        eva_harness::tools::stop_running_commands();
    });
    // The local terminal, browser and existing Telegram listener share pairing
    // state, cancellations and a single receiver for each connection.
    let hub = channels::Hub::start_host(state.clone());
    if let Some(ul) = unix_listener {
        let local_app = local_router_with_channels(state.clone(), hub.clone());
        let actual_sock = local_socket::resolve_socket_path(&sock_path);
        println!("Local socket listening on {}", actual_sock.display());
        tokio::spawn(async move {
            if let Err(e) = local_socket::serve(ul, &actual_sock, local_app).await {
                eprintln!("local socket server error: {e}");
            }
        });
    }
    waiting::spawn(state.clone());
    other_evas::late::spawn(state.clone());
    local::keep_looking_for_computers(state.db.data_dir());
    open_eva::restore(&state);
    voice::sweep(&state.db.data_dir());
    telegram::spawn_telegram_and_routines(Arc::clone(&cfg), state.db.clone(), hub.clone());
    let app = build_router_with_channels(state, hub);

    println!(
        "{}",
        startup_line(
            &cfg.server.bind,
            cfg.telegram.enabled && telegram::telegram_token().is_some(),
            !cfg.server.cf_access_allowed_emails.is_empty(),
            bearer_enforced,
        )
    );
    if let Some(warn) = no_token_startup_warning(bearer_enforced) {
        eprintln!("{warn}");
    }
    settings_health::remember_working_settings(&data_dir, settings_text.as_deref());
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await
    .expect("eva-d server error");
}

fn startup_line(
    bind: &str,
    telegram_enabled: bool,
    cf_access_enforced: bool,
    bearer_enforced: bool,
) -> String {
    format!(
        "Eva v{VERSION} listening on http://{bind} (Telegram: {telegram_enabled}, CF Access enforced: {cf_access_enforced}, API bearer enforced: {bearer_enforced})"
    )
}

/// One-line startup warning emitted once when `eva-d` starts without a sign-in token.
fn no_token_startup_warning(bearer_enforced: bool) -> Option<&'static str> {
    (!bearer_enforced).then_some(NO_SIGN_IN_TOKEN_MSG)
}

/// Wakes the background health refresher (after the owner changed the model order).
fn health_wake() -> &'static tokio::sync::Notify {
    static WAKE: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    WAKE.get_or_init(tokio::sync::Notify::new)
}

/// The overview's model list in the order Eva now uses, with lanes the owner switched off shown as
/// off; no probing (the refresher is woken to re-check right after).
fn reorder_models(models: Vec<EndpointHealth>, lanes: &[eva_router::Lane]) -> Vec<EndpointHealth> {
    let mut rest = models;
    let mut out = Vec::with_capacity(rest.len());
    for lane in lanes {
        if let Some(pos) = rest.iter().position(|m| m.tier == lane.id) {
            let mut m = rest.remove(pos);
            if !lane.enabled && m.enabled {
                m.enabled = false;
                m.reachable = false;
                m.detail = "disabled".into();
            }
            out.push(m);
        }
    }
    out.extend(rest);
    out
}

/// Runs after every change of the model order: `/api/overview` `models` follows at once.
fn model_order_hook(cfg: Arc<EvaConfig>, cache: Arc<RwLock<CachedSystemHealth>>) -> model_order::OnChange {
    Arc::new(move || {
        let lanes = cfg.effective_lanes();
        if let Ok(mut guard) = cache.write() {
            let models = std::mem::take(&mut guard.models);
            guard.models = reorder_models(models, &lanes);
        }
        health_wake().notify_one();
    })
}

#[cfg(test)]
fn build_router(state: AppState) -> Router {
    // Router tests never start a poller or open a webhook port.
    build_router_with_channels(state.clone(), channels::Hub::for_routes(state))
}

fn build_router_with_channels(state: AppState, hub: channels::Hub) -> Router {
    let ws_manager = state.work_sessions.clone().unwrap_or_else(|| {
        Arc::new(work_sessions::WorkSessionManager::new(
            Arc::clone(&state.cfg),
            state.db.clone(),
        ))
    });
    Router::new()
        .route("/api/overview", get(api_overview))
        .route("/api/local/caller", get(caller::api_show).with_state(caller::Door::new(Arc::clone(&state.terminal))))
        .route("/api/wb/doctor", get(api_wb_doctor))
        .route("/api/wb/launch", post(api_launch_wb))
        .route("/api/wb/swarm", post(api_launch_swarm))
        .route("/api/evidence/check", post(api_evidence_check))
        .route("/api/telegram/brief", post(api_send_telegram_brief))
        .route("/api/memory/patch", post(api_patch_memory))
        .route("/api/memory/search", get(api_search_memory))
        .route("/api/memory/compact", post(api_compact_memory))
        .route("/api/memory/import-seeds", post(api_import_seeds))
        .route("/api/dots", put(api_update_dot))
        .route("/api/agents", get(agent_spaces::list).post(agent_spaces::save))
        .route("/api/market", get(market::list).post(market::act))
        .route("/api/own-skills", get(agent_spaces::own_skills::api::show).post(agent_spaces::own_skills::api::act))
        .route("/api/agents/screen-setup",post(agent_screen::setup::handle))
        .route("/api/agents/usage",post(agent_usage::handle))
        .route("/api/agents/project-files", post(agent_spaces::files::handle))
        .route("/api/agents/plugin-access", post(agent_spaces::apps::set))
        .route("/api/agents/readiness", post(agent_spaces::readiness::handle))
        .route("/api/agents/{id}/personality", post(agent_spaces::schedule::personality))
        .route("/api/agents/{id}/schedule", post(agent_spaces::schedule::handle))
        .route("/api/accounts", post(accounts::handle))
        .route("/api/agents/{id}/memory/recap", post(agent_spaces::schedule::muse::recap))
        .route("/api/agents/{id}/schedule/suggest", post(agent_spaces::schedule::muse::handle))
        .route("/api/agents/{id}/suggestions", post(agent_spaces::suggestions::handle))
        .route("/api/agents/setup", get(agent_spaces::steps::api::show).post(agent_spaces::steps::api::act))
        .route("/api/agents/vertex",post(vertex_accounts::handle))
        .route("/api/agents/{id}/memory",post(agent_spaces::notes::inspect).put(agent_spaces::notes::update))
        .route("/api/agents/{id}/history",post(agent_spaces::recall::search))
        .route("/api/agents/{id}/screen",post(agent_screen::handle))
        .route("/api/dots/{id}/threads", get(api_list_threads).post(api_create_thread))
        .route("/api/dots/{id}/messages", get(api_list_messages))
        .route("/api/dots/{id}/chat", post(api_chat_dot))
        .route("/api/dots/{id}/chat/stream", post(api_chat_dot_stream))
        // A server that predates account selection must not ignore the user's choice.
        .route("/api/dots/{id}/chat/routed", post(api_chat_dot).layer(axum::Extension(chat_route::Endpoint)))
        .route("/api/dots/{id}/chat/routed/stream", post(api_chat_dot_stream).layer(axum::Extension(chat_route::Endpoint)))
        .route("/api/dots/{id}/chat/live", get(chat_live::follow))
        .route("/api/dots/{id}/chat/steer", post(chat_live::steer::send))
        .route("/api/dots/{id}/activity", get(api_thread_activity))
        .route("/api/dots/{id}/stop", post(api_stop_dot_turn))
        .route(
            "/api/dots/{id}/session-allows",
            get(api_list_session_allows).delete(api_clear_session_allows),
        )
        .route("/api/open-folder/{id}", get(open_folder::api_show).post(open_folder::api_act))
        .route("/api/chat-mode", post(chat_mode::api_choose))
        .route("/api/asking-off/offer", get(asking_off::api_offer))
        .route("/api/asking-off", get(asking_off::api_show).post(asking_off::api_start).delete(asking_off::api_end))
        .route("/api/spaces", post(api_save_space))
        .route("/api/approvals", get(api_list_approvals))
        .route("/api/today", get(today::snapshot))
        .route("/api/today/details", get(today::details))
        .merge(taken_out::routes())
        .merge(this_computer::routes())
        .merge(approvals_exec::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(
            routines::routes(Arc::clone(&state.cfg), state.db.clone()).route_layer(
                middleware::from_fn_with_state(state.clone(), intercept_unified_routines_list),
            ),
        )
        .merge(custom_routines::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(connectors::routes(Arc::clone(&state.cfg)))
        .merge(other_evas::routes(state.clone()))
        .merge(open_eva::routes(state.clone()))
        .merge(runs::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(route::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(model_order::routes(
            Arc::clone(&state.cfg),
            state.db.clone(),
            model_order::BY_APP,
            Some(model_order_hook(Arc::clone(&state.cfg), Arc::clone(&state.health_cache))),
        ))
        .merge(web_search::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(find::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(video::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(voice::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(local::routes_with_db(Arc::clone(&state.cfg), state.db.clone()))
        .merge(chat_history::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(chat_references::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(chat_files::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(factories_api::routes(Arc::clone(&state.cfg), state.db.clone(), hub.batches.clone()))
        .merge(memory::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(secrets::routes(
            state.db.clone(),
            Arc::clone(&state.db.secrets_vault),
        ))
        .merge(artifacts_api::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(freehand_chat::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(freehand_auth_relay::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(proof_api::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(questions_api::routes(Arc::clone(&state.cfg), Arc::clone(&state.questions)))
        .merge(mcp_server_api::routes(
            Arc::clone(&state.cfg),
            state.db.clone(),
            Arc::clone(&state.questions),
        ))
        .merge(terminal_api::rest_routes(Arc::clone(&state.cfg), Arc::clone(&state.terminal)))
        .merge(sessions_api::routes(Arc::clone(&state.cfg)))
        .merge(watch::routes(
            Arc::clone(&state.cfg),
            state.db.clone(),
            normalize_bearer(state.api_bearer.as_deref()).is_some(),
            Arc::clone(&ws_manager),
        ))
        .merge(templates_api::routes(Arc::clone(&state.cfg), &state.db))
        .merge(mcp_api::routes(Arc::clone(&state.cfg), state.db.data_dir()))
        .merge(makers_api::routes(Arc::clone(&state.cfg), state.db.data_dir()))
        .merge(projects_api::routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(work_level_api::routes(Arc::clone(&state.cfg), state.db.data_dir()))
        .merge(work_tidy_api::routes(Arc::clone(&state.cfg), Arc::clone(&ws_manager)))
        .merge(cli_api::routes(Arc::clone(&state.cfg), Arc::clone(&ws_manager)))
        .merge(cli_api::details::routes(Arc::clone(&state.cfg), state.db.clone(), Arc::clone(&ws_manager)))
        .merge(work_sessions_api::routes(Arc::clone(&state.cfg), ws_manager))
        .route(
            "/api/local/phone/pair",
            get(phone_pair::api_status)
                .post(phone_pair::api_start)
                .delete(phone_pair::api_cancel),
        )
        .route("/api/local/phone/addresses", delete(phone_pair::api_forget))
        .merge(hub.router())
        // only the static sign-in shell/assets, /api/health, the phone's one-time code claim,
        // and the ticket-authenticated Web Terminal socket below stay outside `require_api_bearer`.
        .route_layer(middleware::from_fn_with_state(state.clone(), require_api_bearer))
        .route("/", get(index_html))
        .route("/sw.js", get(dashboard_sw))
        .route("/manifest.webmanifest", get(dashboard_manifest))
        .route("/watch-factory", get(|| async { Redirect::temporary("/app/#/watch-factory") }))
        .route("/app", get(app_redirect))
        .route("/app/", get(web_files::app_index))
        .route("/app/{*path}", get(web_files::app_asset))
        .route("/api/health", get(api_health))
        .route("/api/pair/claim", post(phone_pair::api_claim))
        .merge(terminal_api::ws_routes(
            Arc::clone(&state.cfg),
            Arc::clone(&state.terminal),
            normalize_bearer(state.api_bearer.as_deref()).is_some(),
        ))
        .layer(middleware::from_fn(whole_body::take))
        .with_state(state)
}

/// What `eva mcp serve` offers to Claude Code, Codex and other programs of the owner, on the local
/// Unix socket. The file permission of the socket is the check, so no Cloudflare header is needed.
/// `for_agents` in `caller` lists the ones that change something.
fn routes_for_connected_programs(state: &AppState) -> Router<AppState> {
    let mut cfg = (*state.cfg).clone();
    cfg.server.cf_access_allowed_emails.clear();
    let cfg = Arc::new(cfg);
    let here = AppState { cfg: Arc::clone(&cfg), ..state.clone() };
    Router::new()
        .route("/api/memory/search", get(api_search_memory))
        .route("/api/memory/patch", post(api_patch_memory))
        .route("/api/spaces", post(api_save_space))
        .route("/api/wb/launch", post(api_launch_wb))
        .with_state(here)
        .merge(runs::computer_routes(cfg, state.db.clone()))
}

/// v0.9.2: the routes served on the local Unix socket, and nothing else.
#[cfg(test)]
fn build_local_router(state: AppState) -> Router {
    local_router_with_channels(state.clone(), channels::Hub::for_routes(state))
}

fn local_router_with_channels(state: AppState, hub: channels::Hub) -> Router {
    let door = caller::Door::new(Arc::clone(&state.terminal));
    Router::new()
        .route("/api/local/caller", get(caller::api_show).with_state(door.clone()))
        .route("/api/health", get(api_health))
        .route("/api/evidence/check", post(api_evidence_check_local))
        .merge(routes_for_connected_programs(&state))
        // v0.10: on the computer itself `eva project add` may add any folder.
        .merge(projects_api::computer_routes(Arc::clone(&state.cfg), state.db.clone()))
        // `eva lanes order|use|skip|unskip` and `eva route` (also `wb order` / `wb route`) on the
        // computer itself.
        .merge(model_order::routes(
            Arc::clone(&state.cfg),
            state.db.clone(),
            model_order::BY_COMPUTER,
            Some(model_order_hook(Arc::clone(&state.cfg), Arc::clone(&state.health_cache))),
        ))
        .merge(route::computer_routes(Arc::clone(&state.cfg), state.db.clone()))
        .merge(other_evas::computer_routes(state.clone()))
        // `eva phone` on the computer itself; the claim stays on the network router only.
        .route(
            "/api/local/phone/pair",
            get(phone_pair::api_status)
                .post(phone_pair::api_start)
                .delete(phone_pair::api_cancel),
        )
        .route("/api/local/phone/addresses", delete(phone_pair::api_forget))
        .merge(hub.computer_router())
        // No token here, so the program at the other end is what counts.
        .layer(middleware::from_fn_with_state(door, caller::keep_agents_out))
        .layer(middleware::from_fn(whole_body::take))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use axum::response::sse::Sse;
    use std::convert::Infallible;

    mod takeover;

    /// An empty Eva that wants a sign-in.
    pub(crate) fn state_with_token(dir: &std::path::Path, token: &str) -> AppState {
        AppState {
            cfg: Arc::new(EvaConfig::default()),
            db: EvaDb::open(dir.join("eva.db")).unwrap(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: Some(Arc::from(token)),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::new(20, Duration::from_secs(60))),
            phone: Default::default(),
            questions: Default::default(),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        }
    }

    fn auth(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, HeaderValue::from_str(v).unwrap());
        h
    }

    fn card(id: &str, status: &str) -> ApprovalCard {
        ApprovalCard {
            id: id.into(),
            dedupe_key: id.into(),
            source_dot: "sentinel".into(),
            kind: "general".into(),
            title: id.into(),
            body: String::new(),
            action_payload_json: "{}".into(),
            status: status.into(),
            created_at: "2026-12-02T00:00:00Z".into(),
            decided_at: None,
            decision_note: None,
        }
    }

    #[test]
    fn a_full_disk_is_said_in_plain_words() {
        // A database that may not grow fails the same way as one on a full disk.
        let dir = tempfile::tempdir().unwrap();
        let conn = rusqlite::Connection::open(dir.path().join("full.db")).unwrap();
        conn.execute_batch("CREATE TABLE t(x BLOB); PRAGMA max_page_count=4;").unwrap();
        let error = conn.execute("INSERT INTO t VALUES (zeroblob(1000000))", []).unwrap_err().to_string();
        let told = turn_error(&error);
        assert_eq!(told["code"], "disk_full", "{error}");
        assert!(told["error"].as_str().unwrap().ends_with("Free some space, then send your message again."));
    }

    #[test]
    fn constant_time_compare() {
        assert!(ct_eq(b"s3cret-token", b"s3cret-token"));
        assert!(!ct_eq(b"s3cret-tokeN", b"s3cret-token"));
        assert!(!ct_eq(b"s3cret-toke", b"s3cret-token"));
        assert!(!ct_eq(b"s3cret-token-x", b"s3cret-token"));
        assert!(!ct_eq(b"", b"s3cret-token"));
        assert!(ct_eq(b"", b""));
    }

    const TEST_BEARER: &str = "t0k";

    fn test_bearer() -> Option<Arc<str>> {
        Some(Arc::from(TEST_BEARER))
    }

    fn authed_get(url: &str) -> ureq::Request {
        ureq::get(url).set("Authorization", &format!("Bearer {TEST_BEARER}"))
    }

    fn authed_post(url: &str) -> ureq::Request {
        ureq::post(url).set("Authorization", &format!("Bearer {TEST_BEARER}"))
    }

    #[test]
    fn bearer_unset_or_blank_refuses_everything() {
        for expected in [None, Some(""), Some("   "), Some("\t\n ")] {
            for h in [HeaderMap::new(), auth("Bearer anything"), auth("Bearer ")] {
                let (code, Json(body)) = check_bearer(expected, &h).unwrap_err();
                assert_eq!(code, StatusCode::UNAUTHORIZED);
                assert_eq!(body["error"].as_str(), Some(NO_SIGN_IN_TOKEN_MSG));
            }
        }
    }
    #[test]
    fn bearer_accepts_matching_token() {
        assert!(check_bearer(Some("t0k"), &auth("Bearer t0k")).is_ok());
        assert!(check_bearer(Some("t0k"), &auth("bearer  t0k ")).is_ok());
    }

    #[test]
    fn bearer_rejects_missing_wrong_or_malformed() {
        for h in [HeaderMap::new(), auth("Bearer nope"), auth("Bearer t0"), auth("Bearer t0kk"), auth("Basic t0k"), auth("t0k"), auth("Bearer")] {
            let (code, Json(body)) = check_bearer(Some("t0k"), &h).unwrap_err();
            assert_eq!(code, StatusCode::UNAUTHORIZED);
            assert!(body["error"].as_str().unwrap().contains("bearer token"));
        }
    }

    #[test]
    fn approvals_filter() {
        let cards = || vec![card("a", "pending"), card("b", "approved"), card("c", "pending"), card("d", "declined")];
        let ids = |v: Vec<ApprovalCard>| v.into_iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(ids(filter_approvals(cards(), "pending").unwrap()), ["a", "c"]);
        assert_eq!(ids(filter_approvals(cards(), "").unwrap()), ["a", "c"]);
        assert_eq!(ids(filter_approvals(cards(), "ALL").unwrap()), ["a", "b", "c", "d"]);
        assert!(filter_approvals(cards(), "approved").is_err());
    }

    #[test]
    fn sse_status_payload_omits_missing_model() {
        assert_eq!(
            sse_status_payload("routing", "Routing to gemini-4-hydrogen (tools)", Some("gemini-4-hydrogen")),
            json!({"stage": "routing", "text": "Routing to gemini-4-hydrogen (tools)", "model": "gemini-4-hydrogen"})
        );
        assert_eq!(sse_status_payload("context", "Loading", None), json!({"stage": "context", "text": "Loading"}));
        assert!(sse_status_payload("saving", "Saving", Some("")).get("model").is_none());
    }

    #[tokio::test]
    async fn sse_events_serialise_on_the_wire() {
        let msg = crate::db::ChatMessage {
            id: 7,
            dot_id: "scout".into(),
            thread_id: String::new(),
            turn_id: None,
            turn_outcome: None,
            route_engine: None,
            route_profile: None,
            route_model: None,
            route_target: None,
            route_plugins: None,
            route_native: None,
            route_plugins_reset: false,
            sender: "assistant".into(),
            model_used: "vertex/gemini-4-hydrogen".into(),
            content: "pong".into(),
            notices: Vec::new(),
            tools_used: Vec::new(),
            tools_used_omitted: 0,
            files: Vec::new(),
            created_at: "2026-12-02T00:00:00Z".into(),
        };
        let events = vec![
            Ok::<Event, Infallible>(sse_event("status", &sse_status_payload("context", "Loading Scout memory", None))),
            Ok(sse_event("reply", &json!({ "reply": msg, "adc_needs_reauth": false }))),
            Ok(sse_event("error", &json!({ "error": "boom" }))),
        ];
        let resp = Sse::new(futures_util::stream::iter(events)).into_response();
        assert_eq!(resp.headers()[header::CONTENT_TYPE], "text/event-stream");
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        let frames: Vec<&str> = text.split("\n\n").filter(|f| !f.is_empty()).collect();
        assert_eq!(frames.len(), 3, "{text}");
        assert_eq!(frames[0], "event: status\ndata: {\"stage\":\"context\",\"text\":\"Loading Scout memory\"}");
        let reply_data: Value = serde_json::from_str(frames[1].strip_prefix("event: reply\ndata: ").unwrap()).unwrap();
        assert_eq!(reply_data["reply"]["content"], "pong");
        assert_eq!(reply_data["reply"]["id"], 7);
        assert_eq!(reply_data["adc_needs_reauth"], false);
        assert_eq!(frames[2], "event: error\ndata: {\"error\":\"boom\"}");
    }

    #[tokio::test]
    async fn chat_stream_keep_alive_emits_ping_comment() {
        use futures_util::StreamExt;
        assert_eq!(CHAT_STREAM_PING, Duration::from_secs(10));
        let resp = Sse::new(futures_util::stream::pending::<Result<Event, Infallible>>())
            .keep_alive(chat_stream_keep_alive(Duration::from_millis(20)))
            .into_response();
        let mut body = resp.into_body().into_data_stream();
        let first = tokio::time::timeout(Duration::from_secs(2), body.next()).await.unwrap().unwrap().unwrap();
        assert_eq!(&first[..], b": ping\n\n");
    }

    /// Full router over a real socket: bearer layer guards `/api/*` but not health or the dashboard shell.
    #[tokio::test]
    async fn router_bearer_layer_guards_api_except_health() {
        let dir = std::env::temp_dir().join(format!("eva-d-test-{}", uuid::Uuid::new_v4().simple()));
        let state = AppState {
            cfg: Arc::new(EvaConfig::default()),
            db: EvaDb::open(dir.join("eva.db")).unwrap(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: Some(Arc::from("t0k")),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let statuses = tokio::task::spawn_blocking(move || {
            let call = |method: &str, path: &str, token: Option<&str>, body: Option<&str>| -> u16 {
                let mut req = ureq::request(method, &format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                let res = match body {
                    Some(b) => req.set("Content-Type", "application/json").send_string(b),
                    None => req.call(),
                };
                match res {
                    Ok(r) => r.status(),
                    Err(ureq::Error::Status(code, _)) => code,
                    Err(e) => panic!("{e}"),
                }
            };
            vec![
                call("GET", "/api/health", None, None),
                call("GET", "/", None, None),
                call("GET", "/api/approvals", None, None),
                call("GET", "/api/approvals", Some("wrong"), None),
                call("GET", "/api/approvals", Some("t0k"), None),
                call("GET", "/api/approvals?status=all", Some("t0k"), None),
                call("GET", "/api/approvals?status=bogus", Some("t0k"), None),
                call("GET", "/api/overview", None, None),
                call("GET", "/api/today", None, None),
                call("GET", "/api/today", Some("t0k"), None),
                call("GET", "/api/today/details", None, None),
                call("POST", "/api/dots/scout/chat/stream", None, Some(r#"{"message":"hi"}"#)),
                call("POST", "/api/dots/scout/chat/stream", Some("t0k"), Some(r#"{"message":"  "}"#)),
                call("GET", "/api/local/work-sessions/ws_1/change", None, None),
                call("POST", "/api/local/work-sessions/ws_1/undo", None, Some("{}")),
                call("GET", "/api/dots/eva/threads/t1/change", None, None),
                call("POST", "/api/dots/eva/threads/t1/undo", None, Some("{}")),
            ]
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(statuses, [200, 200, 401, 401, 200, 200, 400, 401, 401, 200, 401, 401, 400, 401, 401, 401, 401]);
    }

    /// The safety level on the main router: health feature, the route itself, agent capability
    /// raises above the ceiling (409) and swarms at Safe (409).
    #[tokio::test]
    async fn work_level_ceiling_on_router_health_dots_and_swarm() {
        let dir = std::env::temp_dir().join(format!("eva-d-test-{}", uuid::Uuid::new_v4().simple()));
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let scout = db.get_dot("scout").unwrap().expect("seeded scout");
        assert_eq!(scout.capability, "read_only");
        let state = AppState {
            cfg: Arc::new(EvaConfig::default()),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: Some(Arc::from("t0k")),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::new(20, Duration::from_secs(60))),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
        let data_dir = dir.clone();
        tokio::task::spawn_blocking(move || {
            let call = |method: &str, path: &str, body: Option<Value>| -> (u16, Value) {
                let req = ureq::request(method, &format!("{base}{path}")).set("Authorization", "Bearer t0k");
                let res = match body {
                    Some(b) => req.send_json(b),
                    None => req.call(),
                };
                match res {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };
            let (_, health) = call("GET", "/api/health", None);
            assert!(health["features"].as_array().unwrap().iter().any(|f| f == "work_level"), "{health}");

            // The route needs the token like every other /api/local route.
            let anon = ureq::get(&format!("{base}/api/local/work-level")).call();
            assert!(matches!(anon, Err(ureq::Error::Status(401, _))));
            let (st, wl) = call("GET", "/api/local/work-level", None);
            assert_eq!(st, 200);
            assert_eq!(wl["level"], "safe");

            // Raising an agent above the ceiling is refused; unchanged capabilities still save.
            let mut raised = serde_json::to_value(&scout).unwrap();
            raised["capability"] = json!("worktree_write");
            let (st, b) = call("PUT", "/api/dots", Some(raised.clone()));
            assert_eq!(st, 409, "{b}");
            assert_eq!(b["code"], "above_work_level");
            assert_eq!(b["work_level"], "safe");
            assert_eq!(b["needs"], "balanced");
            assert_eq!(b["command"], "eva level balanced");
            let mut orchestrator = raised.clone();
            orchestrator["capability"] = json!("orchestrator");
            assert_eq!(call("PUT", "/api/dots", Some(orchestrator)).0, 409);
            let mut renamed = serde_json::to_value(&scout).unwrap();
            renamed["name"] = json!("Scout two");
            assert_eq!(call("PUT", "/api/dots", Some(renamed)).0, 200);

            // A swarm cannot be held to Safe.
            let (st, b) = call("POST", "/api/wb/swarm", Some(json!({ "repo": "/tmp/none", "manifest_json": "{}" })));
            assert_eq!(st, 409, "{b}");
            assert_eq!(b["code"], "above_work_level");
            assert!(b["error"].as_str().unwrap().contains("Safe level"), "{b}");

            // At Balanced the same raise is allowed.
            eva_worklevel::set(&data_dir, eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
            assert_eq!(call("PUT", "/api/dots", Some(raised)).0, 200);
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bearer auth rate limiter: 401 + WWW-Authenticate below threshold, 429 + Retry-After at threshold,
    /// distinct clients isolated, and valid auth resets the failure counter.
    #[tokio::test]
    async fn router_bearer_rate_limits_after_threshold_and_resets_on_valid_auth() {
        let dir = std::env::temp_dir().join(format!("eva-d-test-{}", uuid::Uuid::new_v4().simple()));
        let state = AppState {
            cfg: Arc::new(EvaConfig::default()),
            db: EvaDb::open(dir.join("eva.db")).unwrap(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: Some(Arc::from("t0k")),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::new(3, Duration::from_secs(60))),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let results = tokio::task::spawn_blocking(move || {
            let call = |xff: &str, token: Option<&str>| -> (u16, Option<String>, Option<String>, Value) {
                let mut req = ureq::get(&format!("{base}/api/approvals")).set("X-Forwarded-For", xff);
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.call() {
                    Ok(r) => {
                        let status = r.status();
                        let www = r.header("WWW-Authenticate").map(str::to_string);
                        let ra = r.header("Retry-After").map(str::to_string);
                        let body: Value = r.into_json().unwrap_or(Value::Null);
                        (status, www, ra, body)
                    }
                    Err(ureq::Error::Status(code, r)) => {
                        let www = r.header("WWW-Authenticate").map(str::to_string);
                        let ra = r.header("Retry-After").map(str::to_string);
                        let body: Value = r.into_json().unwrap_or(Value::Null);
                        (code, www, ra, body)
                    }
                    Err(e) => panic!("{e}"),
                }
            };
            vec![
                call("198.51.100.10", Some("wrong")), // 1: 401
                call("198.51.100.10", None),          // 2: 401
                call("198.51.100.10", Some("wrong")), // 3: 429
                call("198.51.100.10", Some("t0k")),   // 4: still 429 while locked out
                call("198.51.100.11", Some("wrong")), // 5: distinct client -> 401
                call("198.51.100.11", Some("t0k")),   // 6: valid auth -> 200 & resets counter
                call("198.51.100.11", Some("wrong")), // 7: 401
                call("198.51.100.11", Some("wrong")), // 8: 401
                call("198.51.100.11", Some("wrong")), // 9: 429
            ]
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(results[0].0, 401);
        assert_eq!(results[0].1.as_deref(), Some("Bearer"));
        assert_eq!(results[1].0, 401);
        assert_eq!(results[1].1.as_deref(), Some("Bearer"));
        assert_eq!(results[2].0, 429);
        assert!(results[2].2.as_deref().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0) >= 1);
        assert!(results[2].3["error"].as_str().unwrap_or("").contains("Too many"));
        assert_eq!(results[3].0, 429);
        assert_eq!(results[4].0, 401);
        assert_eq!(results[5].0, 200);
        assert_eq!(results[6].0, 401);
        assert_eq!(results[7].0, 401);
        assert_eq!(results[8].0, 429);
    }

    #[tokio::test]
    async fn today_counts_pending_cards_without_returning_or_preparing_them() {
        let dir = std::env::temp_dir().join(format!("eva-today-{}", uuid::Uuid::new_v4().simple()));
        let mut st = offline_state(&dir);
        Arc::make_mut(&mut st.cfg).server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let denied = today::snapshot(State(st.clone()), HeaderMap::new()).await;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        let denied = today::details(State(st.clone()), HeaderMap::new()).await;
        assert_eq!(denied.status(), StatusCode::FORBIDDEN);
        let mut headers = HeaderMap::new();
        headers.insert("cf-access-authenticated-user-email", "owner@example.com".parse().unwrap());
        let conn = st.db.open_conn().unwrap();
        conn.execute_batch(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 202)
             INSERT INTO approvals (id,dedupe_key,source_dot,kind,title,body,action_payload_json,status,created_at)
             SELECT i,i,'demo','action','omit title','omit body','{}',
                    CASE WHEN i = 1 THEN 'expired' ELSE 'pending' END,'2026-01-01' FROM n;"
        ).unwrap();
        for _ in 0..2 {
            let res = today::snapshot(State(st.clone()), headers.clone()).await;
            assert_eq!(res.status(), StatusCode::OK);
            assert_eq!(res.headers()["cache-control"], "no-store");
            let body = axum::body::to_bytes(res.into_body(), 4096).await.unwrap();
            let value: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(value["pending"], 201);
            assert_eq!(value["approval_threads"], json!([]));
            assert_eq!(value["sessions"], json!([]));
            assert_eq!(value["needs_you"], json!([]));
            assert!(value["runs"].is_null());
            assert!(!value.to_string().contains("omit"));
        }
        let payload = r#"{"thread_id":"earlier","tool":"omit","detail":"omit this command"}"#;
        for _ in 0..2 {
            st.db.create_harness_approval("scout", "omit", "omit", payload).unwrap();
        }
        st.db.create_harness_approval("eva", "omit", "omit", r#"{"thread_id":""}"#).unwrap();
        st.db.create_harness_approval("eva", "omit", "omit", "malformed").unwrap();
        let res = today::snapshot(State(st.clone()), headers).await;
        let body = axum::body::to_bytes(res.into_body(), 4096).await.unwrap();
        let value: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["pending"], 205);
        assert_eq!(value["approval_threads"], json!([
            {"dot_id":"eva", "thread_id":"", "count":1},
            {"dot_id":"scout", "thread_id":"earlier", "count":2}
        ]));
        assert!(!value.to_string().contains("omit"));
        drop(conn);
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn today_names_recent_routine_runs_without_their_text() {
        let dir = std::env::temp_dir().join(format!("eva-today-{}", uuid::Uuid::new_v4().simple()));
        let mut st = offline_state(&dir);
        let conn = st.db.open_conn().unwrap();
        conn.execute_batch(
            "INSERT INTO custom_routines (id,name,prompt,agent,schedule_kind,thread_id,created_at,updated_at)
             VALUES ('r1','Daily recap','omit prompt','eva','manual','omit thread','2026-01-01','2026-01-01');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 7)
             INSERT INTO custom_routine_runs (id,routine_id,seq,started_at,outcome,summary,thread_id)
             SELECT 'run'||i,'r1',i,'2026-01-01T08:00:00Z',CASE WHEN i = 7 THEN 'running' ELSE 'done' END,
                    'omit summary','omit thread' FROM n;",
        )
        .unwrap();
        let read = |st: AppState| async move {
            let res = today::snapshot(State(st), HeaderMap::new()).await;
            let body = axum::body::to_bytes(res.into_body(), 4096).await.unwrap();
            serde_json::from_slice::<Value>(&body).unwrap()
        };
        Arc::make_mut(&mut st.cfg).routines.custom_enabled = true;
        let value = read(st.clone()).await;
        let runs = value["routine_runs"].as_array().unwrap();
        assert_eq!(runs.len(), 5);
        assert_eq!(runs[0], json!({"id":"run7", "name":"Daily recap", "outcome":"running"}));
        assert!(!value.to_string().contains("omit"));
        Arc::make_mut(&mut st.cfg).routines.custom_enabled = false;
        assert!(read(st.clone()).await["routine_runs"].is_null());
        drop(conn);
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn today_details_limit_proofs_and_do_not_return_prompts_or_commands() {
        let dir = std::env::temp_dir().join(format!("eva-today-{}", uuid::Uuid::new_v4().simple()));
        let mut st = offline_state(&dir);
        let conn = st.db.open_conn().unwrap();
        conn.execute_batch(
            r#"WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < 21)
               INSERT INTO proofs (id,status,candidate_sha,summary,proof_json,created_at)
               SELECT i,'unproven','a1234567','omit summary','{"command":"omit command"}',
                      printf('2026-01-%02dT10:00:00Z', i) FROM n;
               INSERT INTO custom_routines (id,name,prompt,agent,schedule_kind,thread_id,created_at,updated_at)
               VALUES ('r1','Daily recap','omit prompt','eva','manual','omit thread','2026-01-01','2026-01-01');"#
        ).unwrap();
        Arc::make_mut(&mut st.cfg).routines.custom_enabled = true;
        let v = today::read_details(&st, &dir.join("artifacts"));
        assert_eq!(v["proofs"].as_array().unwrap().len(), 20);
        assert_eq!(v["proofs"][0]["id"], "21");
        assert_eq!(v["routines"][0]["name"], "Daily recap");
        assert!(!v.to_string().contains("omit"));
        Arc::make_mut(&mut st.cfg).routines.custom_enabled = false;
        let v = today::read_details(&st, &dir.join("artifacts"));
        assert_eq!(v["custom_routines_enabled"], false);
        assert!(v["routines"].is_null());
        drop(conn);
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    pub(super) fn offline_state(dir: &std::path::Path) -> AppState {
        let mut cfg = EvaConfig::default();
        cfg.models.tier1_vertex_adc.enabled = false;
        cfg.models.tier3_codex_wrapper.enabled = false;
        cfg.models.tier4_amazon_ergo.enabled = false;
        cfg.models.tier2_windows_gpu.enabled = true;
        cfg.models.tier2_windows_gpu.base_url = "http://127.0.0.1:1/v1".into();
        cfg.models.tier4_fedora_local.enabled = true;
        cfg.models.tier4_fedora_local.base_url = "http://127.0.0.1:1/v1".into();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let cfg = Arc::new(cfg);
        let terminal = terminal_api::build_terminal_manager(&cfg, db.clone());
        let work_sessions = Some(Arc::new(work_sessions::WorkSessionManager::new(Arc::clone(&cfg), db.clone())));
        AppState { cfg, db, health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())), api_bearer: test_bearer(), local_socket: false, auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()), phone: Default::default(), questions: Arc::new(questions_api::QuestionBroker::new()), terminal, work_sessions }
    }

    #[tokio::test]
    async fn compact_and_work_controls_read_the_post_body_before_replying() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = tempfile::tempdir().unwrap();
        let app = build_router(offline_state(dir.path()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        // Hyper sends 100 Continue only when the handler polls the body. Withhold
        // the two JSON bytes until then to exercise separate writes without sleeps.
        for (path, status) in [
            ("/api/memory/compact", 200),
            ("/api/local/work-sessions/ws_missing/resume", 404),
            ("/api/local/work-sessions/ws_missing/interrupt", 404),
            ("/api/local/work-sessions/ws_missing/end", 404),
        ] {
            tokio::time::timeout(Duration::from_secs(10), async {
                let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
                let head = format!(
                    "POST {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {TEST_BEARER}\r\n\
                     Content-Type: application/json\r\nContent-Length: 2\r\nExpect: 100-continue\r\nConnection: close\r\n\r\n"
                );
                stream.write_all(head.as_bytes()).await.unwrap();
                let interim = b"HTTP/1.1 100 Continue\r\n\r\n";
                let mut first = vec![0; interim.len()];
                stream.read_exact(&mut first).await.unwrap();
                assert_eq!(first.as_slice(), interim, "{path} replied before reading the body");
                stream.write_all(b"{}").await.unwrap();
                let mut reply = String::new();
                stream.read_to_string(&mut reply).await.unwrap();
                assert!(reply.starts_with(&format!("HTTP/1.1 {status} ")), "{path}: {reply}");
                let (_, body) = reply.split_once("\r\n\r\n").unwrap();
                assert!(serde_json::from_str::<Value>(body).unwrap().is_object());
            })
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {path}"));
        }
        server.abort();
        let _ = server.await;
    }

    /// (event, data) frames of an SSE body, `: ping` comments dropped.
    fn sse_frames(body: &str) -> Vec<(String, Value)> {
        body.split("\n\n")
            .filter(|f| !f.trim().is_empty() && !f.starts_with(':'))
            .map(|f| {
                let ev = f.lines().find_map(|l| l.strip_prefix("event: ")).unwrap_or("message").to_string();
                let data = f.lines().find_map(|l| l.strip_prefix("data: ")).unwrap_or("null");
                (ev, serde_json::from_str(data).unwrap())
            })
            .collect()
    }

    /// v0.9.0: the stream gains `activity` events; a client that only knows `status`/`reply`/`error`
    /// (the shipped iOS app and dashboard) sees exactly what it saw before. Then the activity endpoint
    /// reports the finished turn for a client that reconnects.
    #[tokio::test]
    async fn chat_stream_adds_activity_events_old_clients_still_parse_and_endpoint_recovers() {
        let dir = std::env::temp_dir().join(format!("eva-d-test-{}", uuid::Uuid::new_v4().simple()));
        let state = offline_state(&dir);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
        let (body, after) = tokio::task::spawn_blocking(move || {
            let body = authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"hello there","thread_id":"th-x"}"#)
                .unwrap()
                .into_string()
                .unwrap();
            let after: Value = authed_get(&format!("{base}/api/dots/eva/activity?thread_id=th-x")).call().unwrap().into_json().unwrap();
            (body, after)
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let frames = sse_frames(&body);

        // Old client: ignore unknown events. Statuses keep their exact v0.8 shape, then one reply.
        let old: Vec<&(String, Value)> = frames.iter().filter(|(e, _)| e == "status" || e == "reply" || e == "error").collect();
        let statuses: Vec<&Value> = old.iter().filter(|(e, _)| e == "status").map(|(_, d)| d).collect();
        for s in &statuses {
            let keys: Vec<&str> = s.as_object().unwrap().keys().map(String::as_str).collect();
            assert!(keys.iter().all(|k| ["stage", "text", "model"].contains(k)), "{s}");
        }
        let stages: Vec<&str> = statuses.iter().map(|s| s["stage"].as_str().unwrap()).collect();
        assert_eq!(stages, ["context", "routing", "failover", "offline", "saving"], "{body}");
        let (last_ev, last) = old.last().unwrap();
        assert_eq!(last_ev, "reply");
        let reply = last["reply"]["content"].as_str().unwrap();
        assert!(reply.starts_with("No model answered. ") && reply.contains("Next step: "), "{reply}");
        assert_eq!(frames.last().unwrap().0, "reply", "terminal event stays last");

        // New client: the saved question, then activity (queued), and just before the terminal event (done).
        let acts: Vec<&Value> = frames.iter().filter(|(e, _)| e == "activity").map(|(_, d)| d).collect();
        assert_eq!((frames[0].0.as_str(), frames[1].0.as_str()), ("started", "activity"));
        assert_eq!(frames[0].1["turn_id"], acts[0]["turn_id"]);
        assert_eq!(acts[0]["state"], "queued");
        assert_eq!(acts[0]["thread_id"], "th-x");
        let fin = &frames[frames.len() - 2];
        assert_eq!((fin.0.as_str(), fin.1["state"].as_str(), fin.1["outcome"].as_str()), ("activity", Some("done"), Some("done")));
        let turn = acts[0]["turn_id"].as_str().unwrap();
        assert!(acts.iter().all(|a| a["turn_id"] == turn));
        let seqs: Vec<i64> = acts.iter().map(|a| a["seq"].as_i64().unwrap()).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
        assert!(acts.iter().any(|a| a["state"] == "model" && a["step"] == "Writing the answer"));

        assert_eq!(after["running"], false);
        assert_eq!(after["activity"]["turn_id"], turn);
        assert_eq!(after["activity"]["outcome"], "done");
    }

    #[tokio::test]
    async fn activity_endpoint_is_guarded_and_empty_for_a_new_thread() {
        let dir = std::env::temp_dir().join(format!("eva-d-test-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
        let (code, v) = tokio::task::spawn_blocking(move || {
            let code = match ureq::get(&format!("{base}/api/dots/eva/activity")).call() {
                Err(ureq::Error::Status(c, _)) => c,
                Ok(r) => r.status(),
                Err(e) => panic!("{e}"),
            };
            let v: Value = ureq::get(&format!("{base}/api/dots/eva/activity?thread_id=none")).set("Authorization", "Bearer t0k").call().unwrap().into_json().unwrap();
            (code, v)
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(code, 401);
        assert_eq!(v, json!({"dot_id": "eva", "thread_id": "none", "running": false, "activity": null}));
    }

    /// Service worker and manifest are served open (like the shell), with their own types and `no-cache`;
    /// the worker has no fetch handler, so it can never serve a stale dashboard or touch `/api/*`.
    #[tokio::test]
    async fn dashboard_sw_and_manifest_routes() {
        assert!(!DASHBOARD_SW_JS.contains("addEventListener('fetch'") && !DASHBOARD_SW_JS.contains("addEventListener(\"fetch\""));
        assert!(DASHBOARD_SW_JS.contains("notificationclick") && DASHBOARD_SW_JS.contains("SW_VERSION"));
        let manifest = serde_json::from_str::<Value>(DASHBOARD_MANIFEST).expect("manifest is JSON");
        assert_eq!(manifest["start_url"], "/app/");
        assert_eq!(manifest["id"], "/");
        assert!(DASHBOARD_SW_JS.contains("new URL('app/', self.registration.scope)"));
        let dir = std::env::temp_dir().join(format!("eva-d-test-{}", uuid::Uuid::new_v4().simple()));
        let state = AppState {
            cfg: Arc::new(EvaConfig::default()),
            db: EvaDb::open(dir.join("eva.db")).unwrap(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: Some(Arc::from("t0k")),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
        let got = tokio::task::spawn_blocking(move || {
            ["/sw.js", "/manifest.webmanifest"].map(|p| {
                let r = ureq::get(&format!("{base}{p}")).call().unwrap();
                (r.status(), r.header("content-type").unwrap_or("").to_string(), r.header("cache-control").unwrap_or("").to_string(), r.into_string().unwrap())
            })
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!((got[0].0, got[0].1.as_str(), got[0].2.as_str()), (200, "text/javascript; charset=utf-8", "no-cache"));
        assert_eq!(got[0].3, DASHBOARD_SW_JS);
        assert_eq!((got[1].0, got[1].1.as_str(), got[1].2.as_str()), (200, "application/manifest+json", "no-cache"));
        assert_eq!(got[1].3, DASHBOARD_MANIFEST);
    }

    /// v0.9.2: `/api/runs*` sit behind the bearer; the evidence check's network 401 carries the hint
    /// (and only that route's); health advertises `runs` but not `local_socket` when it is off.
    #[tokio::test]
    async fn runs_routes_guarded_and_evidence_401_hint() {
        let dir = std::env::temp_dir().join(format!("eva-d-test-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.workbench.wb_bin = dir.join("no-such-wb").display().to_string();
        state.cfg = Arc::new(cfg);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
        let got = tokio::task::spawn_blocking(move || {
            let call = |method: &str, path: &str, token: Option<&str>, body: Option<&str>| -> (u16, Value) {
                let mut req = ureq::request(method, &format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                let res = match body {
                    Some(b) => req.set("Content-Type", "application/json").send_string(b),
                    None => req.call(),
                };
                match res {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };
            vec![
                call("GET", "/api/runs", None, None),
                call("GET", "/api/runs", Some("t0k"), None),
                call("GET", "/api/runs?scope=bogus", Some("t0k"), None),
                call("GET", "/api/runs?limit=0", Some("t0k"), None),
                call("GET", "/api/runs/run-20261203-120550-6724", None, None),
                call("GET", "/api/runs/run-20261203-120550-6724/files?path=x.md", None, None),
                call("GET", "/api/runs/2", Some("t0k"), None),
                call("POST", "/api/evidence/check", None, Some(r#"{"title":"t"}"#)),
                call("GET", "/api/approvals", None, None),
                call("GET", "/api/health", None, None),
                call("GET", "/api/workbench/route", None, None),
                call("PUT", "/api/workbench/route", None, Some(r#"{"policy":"default"}"#)),
                call("GET", "/api/workbench/route", Some("t0k"), None),
                call("PUT", "/api/workbench/route", Some("t0k"), Some(r#"{"policy":"everything"}"#)),
                call("GET", "/api/overview", Some("t0k"), None),
            ]
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let codes: Vec<u16> = got.iter().map(|g| g.0).collect();
        assert_eq!(codes, [401, 200, 400, 400, 401, 401, 404, 401, 401, 200, 401, 401, 200, 422, 200]);
        // v0.9.4 run route: behind the bearer, 422 for an unknown policy, overview `runs.route`.
        assert_eq!(got[12].1["policy"], "default");
        assert_eq!(got[13].1["code"], "invalid_policy");
        assert_eq!(got[14].1["runs"]["route"], json!({"policy": "default", "policy_label": "Eva chooses"}));
        assert!(got[9].1["features"].as_array().unwrap().iter().any(|f| f == "run_route"));
        assert_eq!(got[1].1["available"], false);
        assert!(got[1].1["error"].as_str().unwrap().starts_with("Workbench (wb)"));
        assert_eq!(got[2].1["code"], "bad_request");
        assert_eq!(got[6].1["code"], "not_found");
        assert_eq!(got[7].1["hint"], EVIDENCE_HINT);
        assert!(got[7].1["error"].as_str().unwrap().contains("bearer token"));
        assert!(got[8].1.get("hint").is_none());
        let features: Vec<&str> = got[9].1["features"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
        assert!(features.contains(&"runs") && !features.contains(&"local_socket"), "{features:?}");
    }

    /// The Unix socket serves the evidence check without a bearer, and what `eva mcp serve` needs,
    /// also when Cloudflare lets only some people in. The rest of Eva is not there. The check is
    /// stored and linked to the only running run.
    #[cfg(unix)]
    #[tokio::test]
    async fn local_socket_serves_only_what_programs_of_this_computer_need() {
        let f = crate::runs::tests::Fixture::new();
        let bin = crate::runs::tests::fake_wb(&f);
        let dir = f.dir.join("home");
        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.workbench.wb_bin = bin.display().to_string();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        state.cfg = Arc::new(cfg);
        state.api_bearer = Some(Arc::from("t0k"));
        state.local_socket = true;
        let db = state.db.clone();
        let sock = dir.join("run").join("eva.sock");
        let ul = local_socket::bind(&sock).unwrap().unwrap();
        tokio::spawn(async move { axum::serve(ul, build_local_router(state)).await.unwrap() });
        let s2 = sock.clone();
        let got = tokio::task::spawn_blocking(move || {
            let t = Duration::from_secs(120);
            vec![
                local_socket::http_over_socket(&s2, "GET", "/api/health", None, t).unwrap(),
                local_socket::http_over_socket(&s2, "GET", "/api/overview", None, t).unwrap(),
                local_socket::http_over_socket(&s2, "GET", "/api/runs", None, t).unwrap(),
                local_socket::http_over_socket(&s2, "POST", "/api/evidence/check", Some(r#"{"title":"Receipt check","execution_log":"tests 3/3 passed"}"#), t).unwrap(),
                local_socket::http_over_socket(&s2, "POST", "/api/evidence/check", Some(r#"{"title":"Named","run_id":"run-20261203-120550-6724"}"#), t).unwrap(),
                local_socket::http_over_socket(&s2, "GET", "/api/local/projects", None, t).unwrap(),
                local_socket::http_over_socket(&s2, "GET", "/api/memory/search?q=door", None, t).unwrap(),
                local_socket::http_over_socket(&s2, "POST", "/api/memory/patch", Some(r#"{"key":"door","value":"Blue."}"#), t).unwrap(),
                local_socket::http_over_socket(&s2, "POST", "/api/spaces", Some(r#"{"space":"notes","title":"Doors","body_md":"Blue."}"#), t).unwrap(),
                // Found, and refused for what they miss.
                local_socket::http_over_socket(&s2, "POST", "/api/wb/launch", Some(r#"{"task":" "}"#), t).unwrap(),
                local_socket::http_over_socket(&s2, "POST", &format!("/api/runs/{}/reply", crate::runs::tests::WAITING_ID), Some(r#"{"text":" "}"#), t).unwrap(),
            ]
        })
        .await
        .unwrap();
        let codes: Vec<u16> = got.iter().map(|g| g.0).collect();
        assert_eq!(codes, [200, 404, 200, 200, 200, 200, 200, 200, 200, 422, 422], "{got:?}");
        let s3 = sock.clone();
        let there = tokio::task::spawn_blocking(move || {
            let asks = [
                ("GET", "/api/approvals"), ("GET", "/api/runs/run-20261203-120550-6724"), ("GET", "/api/runs/run-20261203-120550-6724/files"),
                ("POST", "/api/memory/compact"), ("GET", "/api/local/plugins"), ("GET", "/api/local/secrets/config"), ("PUT", "/api/local/work-level"),
                ("POST", "/api/asking-off"), ("POST", "/api/local/terminal/sessions"), ("POST", "/api/pair/claim"), ("PUT", "/api/settings/harness"),
            ];
            asks.map(|(method, path)| (path, local_socket::http_over_socket(&s3, method, path, Some("{}"), Duration::from_secs(20)).unwrap().0))
        });
        for (path, status) in there.await.unwrap() {
            assert_eq!(status, 404, "{path}");
        }
        let health: Value = serde_json::from_str(&got[0].1).unwrap();
        assert!(health["features"].as_array().unwrap().iter().any(|f| f == "local_socket"));
        let ev: Value = serde_json::from_str(&got[3].1).unwrap();
        assert_eq!(ev["result"]["verdict"], "BLOCK", "every model tier is offline in this test: fail-closed");
        assert_eq!((ev["check"]["via"].as_str(), ev["check"]["linked_by"].as_str()), (Some("local_socket"), Some("only_active_run")));
        assert_eq!(ev["check"]["run_id"], crate::runs::tests::RUNNING_ID);
        let named: Value = serde_json::from_str(&got[4].1).unwrap();
        assert_eq!((named["check"]["run_id"].as_str(), named["check"]["linked_by"].as_str()), (Some(crate::runs::tests::FACTORY_ID), Some("run_id")));
        assert_eq!(crate::runs::evidence_for_run(&db, crate::runs::tests::RUNNING_ID).len(), 1);
        assert_eq!(crate::runs::evidence_for_run(&db, crate::runs::tests::FACTORY_ID)[0]["title"], "Named");
        let audit = db.list_audit(10).unwrap();
        assert!(audit.iter().any(|a| a.actor == "local-socket" && a.detail.contains("via=local_socket")));
    }

    /// The web app's "New run" form and reply box, over the real router with a fake `wb`: the run
    /// route lists the folders a run may start in, a launch is held to them and to the assistant's
    /// capability, and a reply reaches wb as `reply <id> [-x] -- <text>` for a waiting run only.
    #[cfg(unix)]
    #[tokio::test]
    async fn web_start_run_and_reply_routes_check_capability_folder_and_arguments() {
        use crate::runs::tests::{RUNNING_ID, WAITING_ID};
        let f = crate::runs::tests::Fixture::new();
        let (bin, data) = crate::runs::tests::fake_wb_that_acts(&f);
        let root = std::fs::canonicalize(&f.dir).unwrap();
        let (repo, work, other, scratch) = (root.join("demo-repo"), root.join("work"), root.join("other"), root.join("one-off"));
        for d in [&work.join("api"), &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let mut state = offline_state(&f.dir.join("home"));
        let mut cfg = (*state.cfg).clone();
        cfg.workbench.wb_bin = bin.display().to_string();
        cfg.workbench.default_repo = repo.display().to_string();
        cfg.workbench.scratch_repo = scratch.display().to_string();
        cfg.workbench.run_folders = vec![work.display().to_string()];
        state.cfg = Arc::new(cfg);
        let db = state.db.clone();
        // A swarm is refused at Safe before its folder is looked at.
        eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let (work_api, other_s, repo_s) = (work.join("api").display().to_string(), other.display().to_string(), repo.display().to_string());
        let d2 = data.clone();
        tokio::task::spawn_blocking(move || {
            let call = |method: &str, path: &str, token: bool, body: Option<Value>| -> (u16, Value) {
                let mut req = ureq::request(method, &format!("{base}{path}"));
                if token {
                    req = req.set("Authorization", &format!("Bearer {TEST_BEARER}"));
                }
                let res = match body {
                    Some(b) => req.send_json(b),
                    None => req.call(),
                };
                match res {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{method} {path}: {e}"),
                }
            };
            let args = |name: &str| std::fs::read_to_string(d2.join(format!("{name}.args"))).unwrap_or_default();
            let launch = |dot: &str, folder: &str| {
                call("POST", "/api/wb/launch", true, Some(json!({ "dot_id": dot, "repo": folder, "profile": "omp-gemini", "workflow": "explain-loop", "task": "Fix the login test" })))
            };
            const LIMIT: &str = "Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml.";

            // What the form reads: the feature flags, the folders, and the agent a run would use.
            let (_, health) = call("GET", "/api/health", false, None);
            let features: Vec<&str> = health["features"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            assert!(features.contains(&"run_start") && features.contains(&"run_reply") && features.contains(&"run_approval_changes"), "{features:?}");
            let (code, route) = call("GET", "/api/workbench/route", true, None);
            assert_eq!(code, 200);
            assert_eq!(route["run_profile"], route["default_profile"]);
            assert_eq!(
                route["run_folders"],
                json!([
                    { "kind": "default", "path": repo_s, "name": "demo-repo", "exists": true, "inside": true },
                    { "kind": "scratch", "path": scratch.display().to_string(), "name": "one-off", "exists": false, "inside": true },
                    { "kind": "listed", "path": work.display().to_string(), "name": "work", "exists": true, "inside": true },
                ])
            );

            // The launch: bearer, the assistant's capability, then the folder limit.
            assert_eq!(call("POST", "/api/wb/launch", false, Some(json!({}))).0, 401);
            let (code, body) = launch("scout", &repo_s);
            assert_eq!((code, body["code"].as_str()), (403, Some("policy_denied")), "{body}");
            assert_eq!(body["error"], "This assistant can only look up information and cannot make changes or start tasks.");
            assert_eq!(launch("nobody", &repo_s).0, 404);
            let (code, body) = launch("eva", &other_s);
            assert_eq!((code, body["code"].as_str()), (403, Some("folder_not_allowed")), "{body}");
            assert_eq!(body["error"], format!("{LIMIT} Add {other_s} to that list and restart Eva, or add it as a project."));
            let (code, body) = launch("eva", &format!("{work_api}/../../other"));
            assert_eq!((code, body["code"].as_str()), (403, Some("folder_not_allowed")), "{body}");
            let (code, body) = launch("eva", &format!("{work_api}/missing"));
            assert_eq!((code, body["code"].as_str()), (422, Some("folder_not_found")), "{body}");
            assert_eq!(args("run"), "", "a refused launch must not call wb");
            let (code, body) = launch("eva", &work_api);
            assert_eq!((code, body["ok"].as_bool()), (200, Some(true)), "{body}");
            assert_eq!(args("run"), format!("11\nrun\n--repo\n{work_api}\n--profile\nomp-gemini\n--workflow\nexplain-loop\n--safety\nbalanced\n--bg\nFix the login test\n"));
            assert_eq!(launch("forge", "scratch").0, 200, "the old dashboard's assistant, and the scratch word");
            assert!(args("run").contains(&format!("--repo\n{}\n", scratch.display())), "{}", args("run"));

            // A swarm is held to the same folders.
            let (code, body) = call("POST", "/api/wb/swarm", true, Some(json!({ "repo": other_s, "manifest_json": "{}" })));
            assert_eq!((code, body["code"].as_str()), (403, Some("folder_not_allowed")), "{body}");
            assert_eq!(args("swarm"), "");

            // The reply: bearer, capability, a run that waits, then `reply <id> [-x] -- <text>`.
            let reply = |id: &str, body: Value| call("POST", &format!("/api/runs/{id}/reply"), true, Some(body));
            assert_eq!(call("POST", &format!("/api/runs/{WAITING_ID}/reply"), false, Some(json!({ "text": "hi" }))).0, 401);
            let (code, body) = reply(WAITING_ID, json!({ "text": "go on", "execute": true, "dot_id": "scout" }));
            assert_eq!((code, body["code"].as_str()), (403, Some("policy_denied")), "{body}");
            assert_eq!(body["error"], "This assistant can only look up information and cannot make changes or start tasks.");
            let (code, body) = reply(WAITING_ID, json!({ "text": "   " }));
            assert_eq!((code, body["code"].as_str(), body["error"].as_str()), (422, Some("empty_reply"), Some("Write your reply first.")));
            let (code, body) = reply(WAITING_ID, json!({ "text": "x".repeat(crate::runs::REPLY_MAX_CHARS + 1) }));
            assert_eq!((code, body["code"].as_str()), (422, Some("reply_too_long")), "{body}");
            let (code, body) = reply(RUNNING_ID, json!({ "text": "hello" }));
            assert_eq!((code, body["code"].as_str()), (409, Some("not_waiting")), "{body}");
            let (code, body) = reply("run-20261203-000000-zzzz", json!({ "text": "hello" }));
            assert_eq!((code, body["code"].as_str()), (404, Some("not_found")), "{body}");
            // A stale plan in the UI is not permission to answer a pause or approve a safety finding.
            let detail = d2.join("detail_waiting.json");
            let plan = std::fs::read(&detail).unwrap();
            let (code, current) = call("GET", &format!("/api/runs/{WAITING_ID}"), true, None);
            assert_eq!(code, 200);
            let revision = current["run"]["reply_revision"].as_str().expect("waiting plan revision");
            assert_eq!(revision.len(), 64);
            // Same run, stage, timestamp and status, but the question has changed.
            let mut revised: Value = serde_json::from_slice(&plan).unwrap();
            revised["plan_preview"] = json!("Choose a different migration step");
            std::fs::write(&detail, revised.to_string()).unwrap();
            for execute in [false, true] {
                let (code, body) = reply(WAITING_ID, json!({"text":"Go ahead", "execute":execute, "expected_reply_revision":revision}));
                assert_eq!((code, body["code"].as_str()), (409, Some("request_changed")), "{body}");
            }
            for (status, stage) in [("queued", "build"), ("paused", "spec_review"), ("awaiting_approval", "guardrails")] {
                let row = json!({"instance": {"instance_id":WAITING_ID, "status":status, "stage_id":stage}});
                std::fs::write(&detail, row.to_string()).unwrap();
                let (code, body) = reply(WAITING_ID, json!({"text":"Update the plan", "execute":true}));
                assert_eq!((code, body["code"].as_str()), (409, Some("not_waiting")), "{body}");
            }
            std::fs::write(detail, plan).unwrap();
            assert_eq!(args("reply"), "", "a refused reply must not reach wb");

            let (code, body) = reply(WAITING_ID, json!({ "text": "  -x please also update the docs  ", "execute": false }));
            assert_eq!(code, 200, "{body}");
            assert_eq!(body, json!({ "ok": true, "run_id": WAITING_ID, "execute": false, "output": format!("Iterating explain-loop on {WAITING_ID} in background (pid=4242).") }));
            assert_eq!(args("reply"), format!("4\nreply\n{WAITING_ID}\n--\n-x please also update the docs\n"));
            let (code, body) = reply(WAITING_ID, json!({ "text": "Yes, go ahead.", "execute": true, "dot_id": "forge", "expected_reply_revision":revision }));
            assert_eq!((code, body["execute"].as_bool()), (200, Some(true)), "{body}");
            assert_eq!(args("reply"), format!("5\nreply\n{WAITING_ID}\n-x\n--\nYes, go ahead.\n"));
        })
        .await
        .unwrap();

        let audit = db.list_audit(40).unwrap();
        let has = |action: &str, part: &str| audit.iter().any(|a| a.action == action && a.detail.contains(part));
        assert!(has("policy_denied", "dot=scout") && has("policy_denied", &format!("reply to run {WAITING_ID}")), "{audit:?}");
        assert!(has("launch_wb_refused", "code=folder_not_allowed") && has("launch_wb_refused", "swarm repo="));
        assert!(has("launch_wb_run", "dot=eva") && has("launch_wb_run", "dot=forge"));
        assert!(has("run_reply", &format!("dot=eva run={WAITING_ID} execute=false chars=30")));
        assert!(has("run_reply", &format!("dot=forge run={WAITING_ID} execute=true")));
        assert!(has("run_reply_failed", "code=not_waiting"));
        assert!(!audit.iter().any(|a| a.detail.contains("please also update the docs")), "the reply text is not written to the audit log");
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    /// A switched-on project's folder is a run folder: the run route lists it as `project`, and the
    /// "New run" form may start a run in it or in a folder inside it. A switched-off project's
    /// folder is not, and neither is a link inside a project folder that points outside it.
    #[cfg(unix)]
    #[tokio::test]
    async fn project_folders_are_run_folders_while_the_project_is_switched_on() {
        let f = crate::runs::tests::Fixture::new();
        let (bin, data) = crate::runs::tests::fake_wb_that_acts(&f);
        let root = std::fs::canonicalize(&f.dir).unwrap();
        let (repo, scratch, project, off, outside) =
            (root.join("demo-repo"), root.join("one-off"), root.join("web-app"), root.join("old-app"), root.join("outside"));
        for d in [&project.join("api"), &off, &outside] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(&outside, project.join("shortcut")).unwrap();
        let mut state = offline_state(&f.dir.join("home"));
        let mut cfg = (*state.cfg).clone();
        cfg.workbench.wb_bin = bin.display().to_string();
        cfg.workbench.default_repo = repo.display().to_string();
        cfg.workbench.scratch_repo = scratch.display().to_string();
        state.cfg = Arc::new(cfg);
        let db = state.db.clone();
        eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        crate::projects::add_project(&db, &project, None).unwrap();
        let crate::projects::AddOutcome::Added(old) = crate::projects::add_project(&db, &off, None).unwrap() else { panic!("not added") };
        crate::projects::update_project(&db, &old.id, None, Some(false)).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let d2 = data.clone();
        tokio::task::spawn_blocking(move || {
            let call = |method: &str, path: &str, body: Option<Value>| -> (u16, Value) {
                let req = ureq::request(method, &format!("{base}{path}")).set("Authorization", &format!("Bearer {TEST_BEARER}"));
                let res = match body {
                    Some(b) => req.send_json(b),
                    None => req.call(),
                };
                match res {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(code, r)) => (code, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{method} {path}: {e}"),
                }
            };
            let args = || std::fs::read_to_string(d2.join("run.args")).unwrap_or_default();
            let launch = |folder: &std::path::Path| {
                let body = json!({ "dot_id": "eva", "repo": folder.display().to_string(), "profile": "omp-gemini", "workflow": "explain-loop", "task": "Add a small terminal game" });
                call("POST", "/api/wb/launch", Some(body))
            };

            let (code, route) = call("GET", "/api/workbench/route", None);
            assert_eq!(code, 200);
            assert_eq!(
                route["run_folders"],
                json!([
                    { "kind": "default", "path": repo.display().to_string(), "name": "demo-repo", "exists": true, "inside": true },
                    { "kind": "scratch", "path": scratch.display().to_string(), "name": "one-off", "exists": false, "inside": true },
                    { "kind": "project", "path": project.display().to_string(), "name": "web-app", "exists": true, "inside": true },
                ]),
                "the switched-off project is not listed"
            );

            let (code, body) = launch(&project.join("api"));
            assert_eq!((code, body["ok"].as_bool()), (200, Some(true)), "{body}");
            assert!(args().contains(&format!("--repo\n{}\n", project.join("api").display())), "{}", args());
            let _ = std::fs::remove_file(d2.join("run.args"));
            let (code, body) = launch(&off);
            assert_eq!((code, body["code"].as_str()), (403, Some("folder_not_allowed")), "{body}");
            let (code, body) = launch(&project.join("shortcut"));
            assert_eq!((code, body["code"].as_str()), (403, Some("folder_not_allowed")), "{body}");
            assert_eq!(args(), "", "a refused launch must not call wb");
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    /// Every `/api/local/*` route is behind `require_api_bearer`: refused with 401 + Bearer challenge
    /// without a valid token, and returns canonical `eva-local` JSON with a valid token.
    #[tokio::test]
    async fn local_routes_require_bearer_and_return_json() {
        let dir = std::env::temp_dir().join(format!("eva-d-test-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let paths = [
            "/api/local/doctor",
            "/api/local/hardware",
            "/api/local/servers",
            "/api/local/models",
            "/api/local/recommendation",
            "/api/local/lanes",
            "/api/local/packs",
            "/api/local/packs/paid-chat/plan",
        ];

        let (got, unauth_mut) = tokio::task::spawn_blocking(move || {
            let call = |path: &str, token: Option<&str>| -> (u16, String, Value) {
                let mut req = ureq::get(&format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.call() {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(code, r)) => (
                        code,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("{e}"),
                }
            };
            let mut out = Vec::new();
            for p in paths {
                out.push((p, "none", call(p, None)));
                out.push((p, "wrong", call(p, Some("wrong"))));
                out.push((p, "ok", call(p, Some("t0k"))));
            }
            let status_of = |res: Result<ureq::Response, ureq::Error>| -> (u16, String) {
                match res {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                    ),
                    Err(ureq::Error::Status(code, r)) => (
                        code,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                    ),
                    Err(e) => panic!("{e}"),
                }
            };
            let mut unauth = Vec::new();
            unauth.push((
                "POST /api/local/sessions/carry",
                status_of(
                    ureq::post(&format!("{base}/api/local/sessions/carry"))
                        .send_json(json!({ "folder": "/tmp", "id": "abc" })),
                ),
            ));
            unauth.push((
                "POST /api/local/packs/paid-chat/setup",
                status_of(ureq::post(&format!("{base}/api/local/packs/paid-chat/setup")).call()),
            ));
            unauth.push((
                "POST /api/local/doctor/repair",
                status_of(
                    ureq::post(&format!("{base}/api/local/doctor/repair"))
                        .send_json(json!({ "id": "settings-file" })),
                ),
            ));
            unauth.push((
                "GET /api/local/packs/jobs/missing",
                status_of(ureq::get(&format!("{base}/api/local/packs/jobs/missing")).call()),
            ));
            unauth.push((
                "POST /api/local/packs/jobs/missing/stop",
                status_of(
                    ureq::post(&format!("{base}/api/local/packs/jobs/missing/stop")).call(),
                ),
            ));
            unauth.push((
                "DELETE /api/local/packs/paid-chat",
                status_of(ureq::delete(&format!("{base}/api/local/packs/paid-chat")).call()),
            ));
            (out, unauth)
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        for (label, (status, www_auth)) in unauth_mut {
            assert_eq!(status, 401, "{label}");
            assert_eq!(www_auth, "Bearer", "{label}");
        }

        for (path, kind, (status, www_auth, body)) in got {
            match kind {
                "none" | "wrong" => {
                    assert_eq!(status, 401, "{path} ({kind})");
                    assert_eq!(www_auth, "Bearer", "{path} ({kind})");
                    assert!(body["error"].is_string(), "{path} ({kind}): {body}");
                }
                "ok" => {
                    assert_eq!(status, 200, "{path} (ok): {body}");
                    assert!(body["checked_at"].is_string(), "{path}: {body}");
                }
                _ => unreachable!(),
            }
        }
    }

    /// Chat replies, SSE chat stream terminal events, and stored message listings return structured
    /// `notices`; clients sending `"notices": "separate"` (or `?notices=separate`) receive clean
    /// answer text without notices appended, while default clients keep inline notes.
    #[tokio::test]
    async fn chat_stream_and_messages_separate_notices_when_requested() {
        // Tiny loopback OpenAI-compatible mock server that returns an answer with a `patch_memory` action.
        // It takes the request body: a server that answers before it has read the request closes the
        // connection with data unread, and the caller then sees a reset connection now and then.
        let mock_app = axum::Router::new().route(
            "/v1/chat/completions",
            axum::routing::post(|_request: axum::body::Bytes| async {
                Json(json!({
                    "choices": [{
                        "message": {
                            "role": "assistant",
                            "content": "Here is your clean answer.\n```eva_action\n{\"action\":\"patch_memory\",\"key\":\"demo.note\",\"value\":\"ok\",\"category\":\"fact\"}\n```"
                        }
                    }]
                }))
            }),
        );
        let mock_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_base = format!("http://{}/v1", mock_listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(mock_listener, mock_app).await.unwrap() });

        let dir = std::env::temp_dir().join(format!("eva-d-notices-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.lanes = vec![serde_json::from_value(json!({
            "id": "backup_local",
            "label": "Backup Local",
            "kind": "openai",
            "enabled": true,
            "read_only": true,
            "base_url": mock_base,
            "model": "demo-backup"
        }))
        .unwrap()];
        state.cfg = Arc::new(cfg);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let (default_chat, separate_chat, stream_separate_raw, msgs_default, msgs_separate) =
            tokio::task::spawn_blocking(move || {
                let c_def: Value = authed_post(&format!("{base}/api/dots/eva/chat"))
                    .send_json(json!({ "message": "Remember demo.note" }))
                    .unwrap()
                    .into_json()
                    .unwrap();
                let c_sep: Value = authed_post(&format!("{base}/api/dots/eva/chat"))
                    .send_json(json!({ "message": "Remember demo.note again", "notices": "separate" }))
                    .unwrap()
                    .into_json()
                    .unwrap();
                let s_sep: String = authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                    .send_json(json!({ "message": "Stream it", "notices": "separate" }))
                    .unwrap()
                    .into_string()
                    .unwrap();
                let m_def: Value = authed_get(&format!("{base}/api/dots/eva/messages"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap();
                let m_sep: Value = authed_get(&format!("{base}/api/dots/eva/messages?notices=separate"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap();
                (c_def, c_sep, s_sep, m_def, m_sep)
            })
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        // Default chat: notices appended to reply.content AND returned as structured `notices`.
        let def_content = default_chat["reply"]["content"].as_str().unwrap();
        assert!(def_content.contains("Backup Local"));
        assert!(def_content.contains("demo.note"));
        let def_notices = default_chat["notices"].as_array().unwrap();
        let def_kinds: Vec<&str> = def_notices.iter().map(|n| n["kind"].as_str().unwrap()).collect();
        assert_eq!(def_kinds, ["backup_model", "memory_saved"]);
        assert_eq!(default_chat["reply"]["notices"], default_chat["notices"]);

        // Separate chat: reply.content has NO notices appended, `notices` array carries them.
        let sep_content = separate_chat["reply"]["content"].as_str().unwrap();
        assert!(sep_content.starts_with("Here is your clean answer."));
        assert!(!sep_content.contains("Backup Local"));
        assert!(!sep_content.contains("Saved a note to memory"));
        let sep_notices = separate_chat["notices"].as_array().unwrap();
        let sep_kinds: Vec<&str> = sep_notices.iter().map(|n| n["kind"].as_str().unwrap()).collect();
        assert_eq!(sep_kinds, ["backup_model", "memory_saved"]);

        // SSE stream terminal `reply` event honours `"notices": "separate"`.
        let mut reply_payload: Option<Value> = None;
        let mut cur_event = String::new();
        for line in stream_separate_raw.lines() {
            if let Some(ev) = line.strip_prefix("event:") {
                cur_event = ev.trim().to_string();
            } else if let Some(data) = line.strip_prefix("data:") {
                if cur_event == "reply" {
                    reply_payload = Some(serde_json::from_str(data.trim()).unwrap());
                }
            }
        }
        let reply_ev = reply_payload.expect("stream emitted terminal reply event");
        let stream_content = reply_ev["reply"]["content"].as_str().unwrap();
        assert!(!stream_content.contains("Backup Local"));
        assert!(!stream_content.contains("Saved a note to memory"));
        let stream_kinds: Vec<&str> = reply_ev["notices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["kind"].as_str().unwrap())
            .collect();
        assert_eq!(stream_kinds, ["backup_model", "memory_saved"]);

        // Stored messages: default appends notices, `?notices=separate` keeps clean text.
        let def_assistant = msgs_default["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["sender"] == "assistant")
            .unwrap();
        assert!(def_assistant["content"].as_str().unwrap().contains("Backup Local"));
        assert_eq!(def_assistant["notices"].as_array().unwrap().len(), 2);

        let sep_assistant = msgs_separate["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["sender"] == "assistant")
            .unwrap();
        assert!(!sep_assistant["content"].as_str().unwrap().contains("Backup Local"));
        assert!(!sep_assistant["content"].as_str().unwrap().contains("Saved a note to memory"));
        assert_eq!(sep_assistant["notices"].as_array().unwrap().len(), 2);
    }

    /// Minimal loopback OpenAI-compatible mock server for harness & classic integration tests.
    /// Each incoming request is passed to `handler(call_index, request_json) -> (status, content_type, body)`
    /// or can stream chunks with a delay when `slow_chunks` is returned.
    enum MockReply {
        Immediate { status: u16, content_type: &'static str, body: String },
        SlowSse { chunks: Vec<String>, delay: Duration },
        GatedSse {
            initial: Vec<String>,
            release: tokio::sync::watch::Receiver<bool>,
            timeout: Duration,
            rest: Vec<String>,
        },
    }

    async fn spawn_mock_openai<F>(handler: F) -> (String, Arc<std::sync::Mutex<Vec<Value>>>)
    where
        F: Fn(usize, &Value) -> MockReply + Send + Sync + 'static,
    {
        let recorded: Arc<std::sync::Mutex<Vec<Value>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let rec_clone = Arc::clone(&recorded);
        let handler = Arc::new(handler);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            while let Ok((mut sock, _)) = listener.accept().await {
                let rec = Arc::clone(&rec_clone);
                let h = Arc::clone(&handler);
                let calls = Arc::clone(&calls);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let n = match sock.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => n,
                        };
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]);
                    // Eva asks a local server which window it has loaded. This one does not say.
                    if head.starts_with("GET ") {
                        let none = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = sock.write_all(none.as_bytes()).await;
                        return;
                    }
                    let idx = calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let content_len: usize = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            if k.eq_ignore_ascii_case("content-length") {
                                v.trim().parse().ok()
                            } else {
                                None
                            }
                        })
                        .unwrap_or(0);
                    while buf.len() < header_end + 4 + content_len {
                        let n = match sock.read(&mut tmp).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        buf.extend_from_slice(&tmp[..n]);
                    }
                    let body_bytes = &buf[header_end + 4..];
                    let req_json: Value = serde_json::from_slice(body_bytes).unwrap_or(Value::Null);
                    rec.lock().unwrap().push(req_json.clone());

                    match h(idx, &req_json) {
                        MockReply::Immediate { status, content_type, body } => {
                            let resp = format!(
                                "HTTP/1.1 {status} OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = sock.write_all(resp.as_bytes()).await;
                        }
                        MockReply::SlowSse { chunks, delay } => {
                            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
                            if sock.write_all(head.as_bytes()).await.is_err() {
                                return;
                            }
                            for chunk in chunks {
                                if sock.write_all(chunk.as_bytes()).await.is_err() {
                                    return;
                                }
                                let _ = sock.flush().await;
                                tokio::time::sleep(delay).await;
                            }
                        }
                        MockReply::GatedSse { initial, mut release, timeout, rest } => {
                            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
                            if sock.write_all(head.as_bytes()).await.is_err() {
                                return;
                            }
                            for chunk in initial {
                                if sock.write_all(chunk.as_bytes()).await.is_err() {
                                    return;
                                }
                                let _ = sock.flush().await;
                            }
                            let released = tokio::time::timeout(timeout, release.wait_for(|go| *go))
                                .await
                                .is_ok_and(|res| res.is_ok());
                            if !released {
                                return;
                            }
                            for chunk in rest {
                                if sock.write_all(chunk.as_bytes()).await.is_err() {
                                    return;
                                }
                                let _ = sock.flush().await;
                            }
                        }
                    }
                });
            }
        });
        (format!("http://{addr}/v1"), recorded)
    }

    fn openai_sse_text(pieces: &[&str]) -> String {
        let mut out = String::new();
        for p in pieces {
            let chunk = json!({
                "choices": [{"index": 0, "delta": {"content": p}, "finish_reason": Value::Null}]
            });
            out.push_str(&format!("data: {chunk}\n\n"));
        }
        let done = json!({
            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]
        });
        out.push_str(&format!("data: {done}\n\ndata: [DONE]\n\n"));
        out
    }

    fn openai_sse_tool_call(id: &str, name: &str, args_json: &str) -> String {
        let c1 = json!({
            "choices": [{
                "index": 0,
                "delta": {
                    "tool_calls": [{
                        "index": 0,
                        "id": id,
                        "type": "function",
                        "function": {"name": name, "arguments": args_json}
                    }]
                },
                "finish_reason": Value::Null
            }]
        });
        let c2 = json!({
            "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]
        });
        format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
    }

    pub(super) fn make_openai_lane(id: &str, label: &str, base_url: &str, model: &str, read_only: bool) -> config::LaneConfig {
        config::LaneConfig {
            id: id.into(),
            label: label.into(),
            kind: "openai".into(),
            enabled: true,
            purposes: Vec::new(),
            read_only,
            timeout_secs: 15,
            max_output_tokens: None,
            thinking_headroom_tokens: None,
            thinking_level: None,
            project_id: String::new(),
            location: String::new(),
            model: model.into(),
            fast_model: String::new(),
            base_url: base_url.into(),
            api_key: String::new(),
            api_key_env: String::new(),
            api_key_vault: String::new(),
            api_key_file: String::new(),
            credentials_file: String::new(),
            bin: String::new(),
            args: Vec::new(),
            preset: String::new(),
            probe_bin: String::new(),
        }
    }

    #[tokio::test]
    async fn harness_chat_stream_end_to_end_text_tool_call_approval_and_notices() {
        let dir = std::env::temp_dir().join(format!("eva-harness-e2e-{}", uuid::Uuid::new_v4().simple()));
        let ws = dir.join("forge-repo");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("hello.txt"), "hello from workspace\n").unwrap();

        let (mock_url, recorded) = spawn_mock_openai(|idx, _req| match idx {
            // Step 1: read_file tool call (allowed without approval)
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("call_1", "read_file", r#"{"path":"hello.txt"}"#),
            },
            // Step 2: run_command tool call (coding agent needs approval -> refused + needs_approval notice)
            1 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("call_2", "run_command", r#"{"program":"echo","args":["hi"]}"#),
            },
            // Step 3: final streamed text
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["Read hello.txt, ", "waiting on approval for command."]),
            },
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Classic;
        cfg.chat.approval_wait_secs = 1;
        cfg.agents.insert(
            "forge".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: None,
                plugins: None,
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback Model", &mock_url, "mock-coder", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db: db.clone(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let raw = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/forge/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"check hello.txt and run echo","thread_id":"th-h1","notices":"separate"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let frames = sse_frames(&raw);
        let deltas: String = frames
            .iter()
            .filter(|(ev, _)| ev == "delta")
            .filter_map(|(_, v)| v["delta"].as_str())
            .collect();
        assert_eq!(deltas, "Read hello.txt, waiting on approval for command.");

        assert!(
            frames.iter().any(|(ev, v)| ev == "status" && v["stage"] == "looked_at"),
            "expected looked_at status event for tool call: {frames:?}"
        );

        let reply_ev = frames
            .iter()
            .find(|(ev, _)| ev == "reply")
            .map(|(_, v)| v)
            .expect("terminal reply event");
        assert_eq!(
            reply_ev["reply"]["content"].as_str(),
            Some("Read hello.txt, waiting on approval for command.")
        );
        let notices = reply_ev["notices"].as_array().unwrap();
        assert!(
            notices.iter().any(|n| n["kind"] == "approval_expired"),
            "expected approval_expired notice: {notices:?}"
        );
        assert!(
            frames.iter().any(|(ev, v)| ev == "activity"
                && v["state"] == "approval"
                && v["step"] == "Waiting for your approval"
                && v["approval_id"].as_str().is_some_and(|s| !s.is_empty())),
            "expected approval activity event with approval_id: {frames:?}"
        );

        // Verify the model received the file content and the plain timeout refusal.
        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 3);
        let third_msgs = calls[2]["messages"].to_string();
        assert!(third_msgs.contains("hello from workspace"));
        assert!(third_msgs.contains("Nobody answered in time"));

        // Stored message in SQLite also carries the notice and audit trail was recorded.
        let stored = db.list_messages_for_thread("forge", "th-h1", 10).unwrap();
        let assistant = stored.iter().find(|m| m.sender == "assistant").unwrap();
        assert!(assistant.notices.iter().any(|n| n.kind == "approval_expired"));
        assert!(db.list_audit(10).unwrap().iter().any(|a| a.action == "chat_dot"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn classic_path_unchanged_when_switch_is_off() {
        let dir = std::env::temp_dir().join(format!("eva-classic-off-{}", uuid::Uuid::new_v4().simple()));
        let (mock_url, recorded) = spawn_mock_openai(|_, _| MockReply::Immediate {
            status: 200,
            content_type: "application/json",
            body: json!({
                "choices": [{"message": {"role": "assistant", "content": "Classic reply"}}]
            })
            .to_string(),
        })
        .await;

        let mut cfg = EvaConfig::default();
        assert_eq!(cfg.chat_engine, config::ChatEngine::Classic);
        cfg.lanes = vec![make_openai_lane("classic-lane", "Classic Mock", &mock_url, "mock-classic", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let raw = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"hi","thread_id":"th-c1"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let frames = sse_frames(&raw);
        let reply = frames.iter().find(|(ev, _)| ev == "reply").unwrap();
        assert_eq!(reply.1["reply"]["content"], "Classic reply");
        // Classic path does not send harness tool definitions or streaming=true.
        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].get("tools").is_none());
        assert_ne!(calls[0].get("stream").and_then(Value::as_bool), Some(true));
        // No harness-sessions folder created when classic is used.
        assert!(!dir.join("harness-sessions").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_chat_turn_that_panics_still_answers_and_the_next_message_works() {
        let dir = std::env::temp_dir().join(format!("eva-turn-panic-{}", uuid::Uuid::new_v4().simple()));
        let (mock_url, recorded) = spawn_mock_openai(|_, _| MockReply::Immediate {
            status: 200,
            content_type: "application/json",
            body: json!({ "choices": [{"message": {"role": "assistant", "content": "Classic reply"}}] }).to_string(),
        })
        .await;
        let cfg = EvaConfig {
            lanes: vec![make_openai_lane("classic-lane", "Classic Mock", &mock_url, "mock-classic", false)],
            ..Default::default()
        };
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let check_db = db.clone();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let crash_plain = format!("make the turn crash {}", uuid::Uuid::new_v4().simple());
        let crash_stream = format!("make the stream turn crash {}", uuid::Uuid::new_v4().simple());
        activity::test_hooks::panic_on_message(&crash_plain);
        activity::test_hooks::panic_on_message(&crash_stream);
        let (b, p, s) = (base.clone(), crash_plain.clone(), crash_stream.clone());
        let (plain, stream_raw, after) = tokio::task::spawn_blocking(move || {
            let plain: Value = authed_post(&format!("{b}/api/dots/eva/chat"))
                .send_json(json!({ "message": p, "thread_id": "th-crash" }))
                .unwrap()
                .into_json()
                .unwrap();
            let stream_raw = authed_post(&format!("{b}/api/dots/eva/chat/stream"))
                .send_json(json!({ "message": s, "thread_id": "th-crash-stream" }))
                .unwrap()
                .into_string()
                .unwrap();
            let after: Value = authed_post(&format!("{b}/api/dots/eva/chat"))
                .send_json(json!({ "message": "hi again", "thread_id": "th-crash" }))
                .unwrap()
                .into_json()
                .unwrap();
            (plain, stream_raw, after)
        })
        .await
        .unwrap();

        // The web chat gets the plain reply, as any answer.
        assert_eq!(plain["reply"]["content"], activity::TURN_CRASHED_TEXT, "{plain}");
        let frames = sse_frames(&stream_raw);
        let reply = frames.iter().find(|(ev, _)| ev == "reply").expect("a reply event after the crash");
        assert_eq!(reply.1["reply"]["content"], activity::TURN_CRASHED_TEXT);
        assert!(!frames.iter().any(|(ev, _)| ev == "error"), "{frames:?}");
        // The reply is stored in each thread, and neither thread is left busy.
        for th in ["th-crash", "th-crash-stream"] {
            let msgs = check_db.list_messages_for_thread("eva", th, 20).unwrap();
            assert!(msgs.iter().any(|m| m.sender == "assistant" && m.content == activity::TURN_CRASHED_TEXT), "{th}: {msgs:?}");
        }
        let snap = activity::thread_snapshot(&check_db, "eva", "th-crash-stream").unwrap().unwrap();
        assert_eq!((snap.running, snap.outcome.as_deref()), (false, Some("failed")));
        assert!(check_db.list_audit(50).unwrap().iter().any(|a| a.action == "chat_turn_crashed"));
        // The next message in the same chat is answered normally.
        assert_eq!(after["reply"]["content"], "Classic reply", "{after}");
        assert_eq!(recorded.lock().unwrap().len(), 1, "only the healthy turn asked the model");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One message to a chat whose first model fails: the frames, and how often the backup was asked.
    async fn message_with_a_broken_first_model(takes_over: Option<bool>) -> (Vec<(String, Value)>, usize) {
        let dir = std::env::temp_dir().join(format!("eva-harness-failover-{}", uuid::Uuid::new_v4().simple()));
        let (bad_url, _) = spawn_mock_openai(|_, _| MockReply::Immediate {
            status: 500,
            content_type: "application/json",
            body: r#"{"error":{"message":"primary down"}}"#.into(),
        })
        .await;
        let (good_url, asked) = spawn_mock_openai(|_, _| MockReply::Immediate {
            status: 200,
            content_type: "text/event-stream",
            body: openai_sse_text(&["Backup answered cleanly."]),
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.lanes = vec![
            make_openai_lane("primary", "Primary Lane", &bad_url, "m1", false),
            make_openai_lane("backup", "Backup Lane", &good_url, "m2", false),
        ];

        assert!(cfg.chat.fallback_to_classic);
        cfg.lane_choice.set(takes_over.map(|on| config::LaneChoice { takes_over: Some(on), ..Default::default() }));

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let raw = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .set("x-eva-agent-revision", "0")
                .send_string(r#"{"message":"hello","thread_id":"th-fo","notices":"separate"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
        let count = asked.lock().unwrap().len();
        (sse_frames(&raw), count)
    }

    #[tokio::test]
    async fn harness_failover_before_output_emits_progress_and_answers_on_backup() {
        let (frames, asked) = message_with_a_broken_first_model(None).await;
        assert_eq!(asked, 1);
        assert!(
            frames.iter().any(|(ev, v)| ev == "status"
                && v["stage"] == "failover"
                && v["text"].as_str().unwrap_or("").contains("M1 could not answer")),
            "expected failover status line: {frames:?}"
        );
        let reply = frames.iter().find(|(ev, _)| ev == "reply").unwrap();
        assert_eq!(reply.1["reply"]["content"], "Backup answered cleanly.");
        // The answer says that another model wrote it.
        let notices = reply.1["notices"].as_array().unwrap();
        assert!(
            notices.iter().any(|n| n["kind"] == "agent_backup"
                && n["text"].as_str().unwrap_or("").starts_with("M1 did not answer, so M2 took over.")),
            "{notices:?}"
        );
    }

    #[tokio::test]
    async fn without_takeover_a_failed_model_never_hands_the_chat_to_another() {
        let (frames, asked) = message_with_a_broken_first_model(Some(false)).await;
        assert_eq!(asked, 0, "the older engine must not ask the backup either");
        assert!(!format!("{frames:?}").contains("Backup answered cleanly."), "{frames:?}");
    }

    #[tokio::test]
    async fn harness_readonly_lane_offers_no_writing_tools_and_adds_backup_model_notice() {
        let dir = std::env::temp_dir().join(format!("eva-harness-ro-{}", uuid::Uuid::new_v4().simple()));
        let (mock_url, recorded) = spawn_mock_openai(|_, _| MockReply::Immediate {
            status: 200,
            content_type: "text/event-stream",
            body: openai_sse_text(&["Read-only answer."]),
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.lanes = vec![make_openai_lane(
            "local-ro",
            "Backup model on this computer",
            &mock_url,
            "local-small",
            true,
        )];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        // Even for `forge` (capability = worktree_write), a read-only lane must offer no write/command tools.
        let raw = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/forge/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"edit something","thread_id":"th-ro","notices":"separate"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let frames = sse_frames(&raw);
        let reply = frames.iter().find(|(ev, _)| ev == "reply").unwrap();
        assert_eq!(reply.1["reply"]["content"], "Read-only answer.");
        let notices = reply.1["notices"].as_array().unwrap();
        assert!(
            notices.iter().any(|n| n["kind"] == "backup_model"),
            "expected backup_model notice: {notices:?}"
        );

        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let tool_names: Vec<&str> = calls[0]["tools"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .filter_map(|t| t["function"]["name"].as_str())
            .collect();
        for forbidden in ["write_file", "edit_file", "run_command"] {
            assert!(
                !tool_names.contains(&forbidden),
                "read-only lane offered forbidden tool {forbidden}: {tool_names:?}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn harness_replays_existing_sqlite_thread_on_first_use() {
        let dir = std::env::temp_dir().join(format!("eva-harness-replay-{}", uuid::Uuid::new_v4().simple()));
        let (mock_url, recorded) = spawn_mock_openai(|_, _| MockReply::Immediate {
            status: 200,
            content_type: "text/event-stream",
            body: openai_sse_text(&["I remember the earlier exchange."]),
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "mock-m", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        // Seed an earlier classic conversation in SQLite before switching to harness.
        db.append_message_in_thread("eva", "th-replay", "user", "", "Earlier question about apples")
            .unwrap();
        db.append_message_in_thread("eva", "th-replay", "assistant", "classic", "Earlier answer about apples")
            .unwrap();

        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let raw = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"Follow-up question","thread_id":"th-replay"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let frames = sse_frames(&raw);
        let reply = frames.iter().find(|(ev, _)| ev == "reply").unwrap();
        assert_eq!(reply.1["reply"]["content"], "I remember the earlier exchange.");

        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let msgs = calls[0]["messages"].to_string();
        assert!(msgs.contains("Earlier question about apples"));
        assert!(msgs.contains("Earlier answer about apples"));
        assert!(msgs.contains("Follow-up question"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn chat_route_transport_rejects_missing_stale_and_unconfirmed_selections() {
        let dir = std::env::temp_dir().join(format!("eva-route-{}", uuid::Uuid::new_v4().simple()));
        let state = offline_state(&dir);
        let db = state.db.clone();
        let id = db.append_message("eva", "user", "", "An earlier question").unwrap().id;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            let chat = format!("{base}/api/dots/eva/chat");
            let routed = format!("{chat}/routed");
            let mut body = json!({
                "message":"Next", "chat_engine":"omp",
                "route":{"agent":"omp","profile_id":"default","confirm_history":false}
            });
            let send = |url: &str, pos:i64, data:&Value| authed_post(url)
                .set("X-Eva-Latest-Message-Id", &pos.to_string()).send_json(data);
            assert!(matches!(send(&chat,id,&body), Err(ureq::Error::Status(400,_))));
            assert!(matches!(authed_post(&routed).send_json(&body), Err(ureq::Error::Status(400,_))));
            assert!(matches!(send(&routed,id,&json!({"message":"Next","chat_engine":"omp"})),
                Err(ureq::Error::Status(400,_))));
            for (position, code) in [(0,"chat_changed"),(id,"chat_route")] {
                let Err(ureq::Error::Status(409,response)) = send(&routed,position,&body)
                    else { panic!("expected a conflict") };
                assert_eq!(response.into_json::<Value>().unwrap()["code"],code);
                let stream = send(&format!("{routed}/stream"),position,&body).unwrap()
                    .into_string().unwrap();
                let frames=sse_frames(&stream);
                assert_eq!(frames.last().unwrap().0,"error");
                assert_eq!(frames.last().unwrap().1["code"],code);
            }
            body["route"]["confirm_history"]=json!(true);
            body["route"]["agent"]=json!("codex");
            assert!(matches!(send(&routed,id,&body), Err(ureq::Error::Status(400,_))));
            body["route"]["agent"]=json!("omp");
            for value in ["", "Default", "vp_typo", "api-account"] {
                body["route"]["profile_id"]=json!(value);
                assert!(matches!(send(&routed,id,&body), Err(ureq::Error::Status(400,_))), "{value}");
            }
            body["route"]["profile_id"]=json!("vp_11111111111111111111111111111111");
            assert!(matches!(send(&routed,id,&body), Err(ureq::Error::Status(409,_))));
        }).await.unwrap();
        assert_eq!(db.list_messages("eva",10).unwrap().len(),1);
        assert!(activity::thread_snapshot(&db,"eva","").unwrap().is_none());
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stale_chat_review_rejects_both_transports_before_any_new_question() {
        let dir = std::env::temp_dir().join(format!("eva-stale-{}", uuid::Uuid::new_v4().simple()));
        let state = offline_state(&dir);
        let db = state.db.clone();
        db.append_message("eva", "user", "", "An earlier question").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            let chat = format!("{base}/api/dots/eva/chat");
            let send = |url: &str, id: &str| authed_post(url).set("X-Eva-Latest-Message-Id", id)
                .send_json(json!({"message":"An earlier question"}));
            for value in ["", "-1", "abc", "1, 2", "18446744073709551615"] {
                assert!(matches!(send(&chat, value), Err(ureq::Error::Status(400, _))), "{value:?}");
            }
            let Err(ureq::Error::Status(409, response)) = send(&chat, "0") else { panic!("expected a conflict") };
            assert_eq!(response.into_json::<Value>().unwrap()["code"], "chat_changed");
            let stream = send(&format!("{chat}/stream"), "0").unwrap().into_string().unwrap();
            let frames = sse_frames(&stream);
            assert_eq!(frames.last().unwrap().0, "error");
            assert_eq!(frames.last().unwrap().1["code"], "chat_changed");
        }).await.unwrap();
        assert_eq!(db.list_messages("eva", 10).unwrap().len(), 1);
        assert!(activity::thread_snapshot(&db, "eva", "").unwrap().is_none());
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn disconnected_chat_finishes_once_and_reloads_the_exact_question() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = std::env::temp_dir().join(format!("eva-disconnected-{}", uuid::Uuid::new_v4().simple()));
        let model = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let model_url = format!("http://{}/v1", model.local_addr().unwrap());
        let mut state = offline_state(&dir);
        let cfg = Arc::make_mut(&mut state.cfg);
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.chat.fallback_to_classic = false;
        cfg.lanes = vec![make_openai_lane("demo", "Demo", &model_url, "demo", false)];
        let db = state.db.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
        let client = base.clone();
        tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let mut reader = authed_post(&format!("{client}/api/dots/eva/chat/stream"))
                .timeout(Duration::from_secs(20))
                .send_json(json!({"message":"İlk soru", "thread_id":"late"}))
                .unwrap().into_reader();
            reader.read_exact(&mut [0]).unwrap();
            // Drop this connection before the provider can possibly answer.
        }).await.unwrap();
        // Eva first asks which window is loaded and whether the model has tools. This server hangs up.
        for _ in 0..2 {
            drop(tokio::time::timeout(Duration::from_secs(20), model.accept()).await.unwrap().unwrap());
        }
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(20), model.accept()).await.unwrap().unwrap();
        tokio::time::timeout(Duration::from_secs(20), async {
            let mut request = Vec::new();
            loop {
                let mut bytes = [0; 4096];
                let n = socket.read(&mut bytes).await.unwrap();
                assert_ne!(n, 0);
                request.extend_from_slice(&bytes[..n]);
                if let Some(pos) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    if serde_json::from_slice::<Value>(&request[pos + 4..]).is_ok() {
                        break;
                    }
                }
            }
        }).await.expect("provider request did not finish");
        let before = db.list_messages_for_thread("eva", "late", 20).unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].turn_outcome.as_deref(), Some("running"));
        let turn = before[0].turn_id.clone().unwrap();
        // A different incoming turn, stopped even before its first model call.
        let rec = activity::TurnRecorder::start(&db, "eva", "late", Box::new(|_| {}));
        rec.cancel_flag().store(true, std::sync::atomic::Ordering::Relaxed);
        let cfg = EvaConfig { chat_engine: config::ChatEngine::Harness, ..Default::default() };
        let stopped = activity::run_turn_recorded(&cfg, &db, "eva", "late", "test", "Second question", &router::no_progress, &rec);
        assert_eq!(stopped.unwrap_err(), agent::STOPPED_ERR);
        let body = openai_sse_text(&["Only the first answer"]);
        let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        socket.write_all(reply.as_bytes()).await.unwrap();
        drop(socket);
        tokio::time::timeout(Duration::from_secs(20), async {
            while activity::is_running(&turn) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.unwrap();
        let after: Value = tokio::task::spawn_blocking(move || {
            authed_get(&format!("{base}/api/dots/eva/messages?thread_id=late")).call().unwrap().into_json().unwrap()
        }).await.unwrap();
        let rows = after["messages"].as_array().unwrap();
        assert_eq!(rows.len(), 3, "{after}");
        assert_eq!(rows[0]["turn_outcome"], "done");
        assert_eq!(rows[0]["content"], "İlk soru");
        assert_eq!(rows[1]["turn_outcome"], "stopped");
        assert_eq!(rows[1]["turn_id"], rec.id());
        assert_eq!(rows[2]["turn_id"], turn);
        assert_eq!(rows[2]["content"], "Only the first answer");
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn chat_provider_failure_is_durable_without_inventing_an_assistant_answer() {
        let dir = std::env::temp_dir().join(format!("eva-failed-{}", uuid::Uuid::new_v4().simple()));
        let (url, calls) = spawn_mock_openai(|_, _| MockReply::Immediate {
            status: 400,
            content_type: "application/json",
            body: json!({"error":{"message":"synthetic upstream diagnostic"}}).to_string(),
        }).await;
        let mut state = offline_state(&dir);
        let cfg = Arc::make_mut(&mut state.cfg);
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.chat.fallback_to_classic = false;
        cfg.lanes = vec![make_openai_lane("demo", "Demo", &url, "demo", false)];
        tokio::task::spawn_blocking(move || {
            let rec = activity::TurnRecorder::start(&state.db, "eva", "failed", Box::new(|_| {}));
            let result = activity::run_turn_recorded(
                &state.cfg, &state.db, "eva", "failed", "test", "Explain the example", &router::no_progress, &rec,
            );
            assert!(result.is_err());
        }).await.unwrap();
        assert!(!calls.lock().unwrap().is_empty());
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let rows = db.list_messages_for_thread("eva", "failed", 20).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].content, "Explain the example");
        assert_eq!(rows[0].turn_outcome.as_deref(), Some("failed"));
        assert!(!json!(rows).to_string().contains("upstream diagnostic"));
        assert!(rows[0].notices.iter().any(|n| n.kind == "model_error" && n.text.contains("HTTP 400")));
        let events=activity::load_turn(&db,rows[0].turn_id.as_deref().unwrap()).unwrap();
        assert!(events.iter().any(|e|e.kind=="failed" && e.label.contains("HTTP 400")));
        assert!(!json!(events).to_string().contains("upstream diagnostic"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn harness_stop_cancels_within_one_second_and_stores_partial_answer() {
        let dir = std::env::temp_dir().join(format!("eva-harness-stop-{}", uuid::Uuid::new_v4().simple()));
        let first_chunk = format!(
            "data: {}\n\n",
            json!({"choices":[{"index":0,"delta":{"content":"Partial answer so far"},"finish_reason":Value::Null}]})
        );
        let filler = format!(
            "data: {}\n\n",
            json!({"choices":[{"index":0,"delta":{"content":"."},"finish_reason":Value::Null}]})
        );
        let mut chunks = vec![first_chunk];
        for _ in 0..80 {
            chunks.push(filler.clone());
        }
        let (mock_url, recorded) = spawn_mock_openai(move |_, _| MockReply::SlowSse {
            chunks: chunks.clone(),
            delay: Duration::from_millis(100),
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.lanes = vec![make_openai_lane("local", "Slow Loopback", &mock_url, "mock-slow", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db: db.clone(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let req_handle = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"stream slowly","thread_id":"th-stop"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        });

        // A request reaching the model does not mean the harness received its reply.
        // Wait for that exact milestone before timing the complete Stop-to-reply path.
        tokio::time::timeout(Duration::from_secs(30), db.first_delta.notified())
            .await
            .expect("harness did not consume the first model delta");
        assert_eq!(recorded.lock().unwrap().len(), 1);
        let t_cancel = std::time::Instant::now();
        let stopped_ids = activity::cancel_thread("eva", "th-stop");
        assert!(!stopped_ids.is_empty(), "expected an active turn to cancel");

        let raw = req_handle.await.unwrap();
        let elapsed = t_cancel.elapsed();
        assert!(
            elapsed < Duration::from_secs(1),
            "harness turn did not stop within 1s (took {elapsed:?})"
        );

        let frames = sse_frames(&raw);
        let reply = frames
            .iter()
            .find(|(ev, _)| ev == "reply")
            .expect("stopped turn with partial text should emit reply");
        let content = reply.1["reply"]["content"].as_str().unwrap();
        assert!(content.starts_with("Partial answer so far"), "content={content:?}");

        let stored = db.list_messages_for_thread("eva", "th-stop", 10).unwrap();
        let assistant = stored.iter().find(|m| m.sender == "assistant").unwrap();
        assert_eq!(stored[0].turn_outcome.as_deref(), Some("stopped"));
        assert_eq!(stored[0].turn_id, assistant.turn_id);
        assert!(assistant.content.starts_with("Partial answer so far"));

        let snap = activity::thread_snapshot(&db, "eva", "th-stop").unwrap().unwrap();
        assert_eq!(snap.outcome.as_deref(), Some("stopped"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_running_native_chat_takes_only_its_own_follow_up_once_between_steps() {
        native_chat_follow_up(false).await;
    }

    #[tokio::test]
    async fn a_failed_native_chat_does_not_retry_the_original_question_after_a_follow_up() {
        native_chat_follow_up(true).await;
    }

    async fn native_chat_follow_up(fail: bool) {
        let dir = tempfile::tempdir().unwrap();
        let limit = Duration::from_secs(20);
        let (go, wait) = tokio::sync::watch::channel(false);
        let (url, calls) = spawn_mock_openai(move |index, _| if index == 0 {
            MockReply::GatedSse {
                initial: vec![], release: wait.clone(), timeout: limit,
                rest: vec![openai_sse_text(&["The first part."])],
            }
        } else if fail && index == 1 {
            MockReply::Immediate { status: 400, content_type: "application/json", body: r#"{"error":{"message":"Request rejected"}}"#.into() }
        } else {
            MockReply::Immediate { status: 200, content_type: "text/event-stream", body: openai_sse_text(&["Both parts done."]) }
        }).await;
        let mut st = offline_state(dir.path());
        Arc::make_mut(&mut st.cfg).lanes = vec![make_openai_lane("demo", "Demo", &url, "demo", false)];
        let thread = st.db.create_thread("eva", "Demo").unwrap().id;
        let peer = Some(axum::Extension(axum::extract::ConnectInfo("127.0.0.1:12345".parse().unwrap())));
        let mut headers = HeaderMap::new();
        for (k,v) in [("host","localhost"), ("origin","http://localhost"), ("sec-fetch-site","same-origin"),
            ("x-eva-agent","active"), ("x-eva-agent-revision","0"), ("x-eva-latest-message-id","0")] {
            headers.insert(k, v.parse().unwrap());
        }
        let ask = |headers, message: &str| {
            let question = json!({"message":message, "thread_id":thread, "chat_engine":"harness",
                "route":{"agent":"harness","profile_id":"default","confirm_history":false}});
            api_chat_dot_stream(State(st.clone()), Some(axum::Extension(chat_route::Endpoint)), peer,
                axum::extract::RawQuery(None), headers, Path("eva".into()), Json(serde_json::from_value(question).unwrap()))
        };
        let stream = ask(headers.clone(), "First part").await;
        assert_eq!(stream.status(), StatusCode::OK);
        tokio::time::timeout(limit, async {
            while calls.lock().unwrap().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("first model call");
        let turn = st.db.list_messages_for_thread("eva", &thread, 1).unwrap()[0].turn_id.clone().unwrap();
        let follow = |peer, id: &str| chat_live::steer::send(State(st.clone()), peer, headers.clone(), Path("eva".into()),
            Json(serde_json::from_value(json!({"thread_id":thread,"turn_id":id,"submission_id":"follow","message":"Also the second"})).unwrap()));
        async fn read(r: Response) -> String {
            String::from_utf8(axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap().to_vec()).unwrap()
        }
        assert_eq!(follow(None, &turn).await.status(), StatusCode::FORBIDDEN);
        assert_eq!(read(follow(peer, "an older turn").await).await, r#"{"accepted":false}"#);
        let handoff = follow(peer, &turn);
        tokio::pin!(handoff);
        assert!(futures_util::FutureExt::now_or_never(handoff.as_mut()).is_none(), "must wait for a safe step");
        assert_eq!(read(follow(peer, &turn).await).await, r#"{"accepted":false}"#);
        go.send(true).unwrap();
        let accepted: Value = serde_json::from_str(&read(handoff.await).await).unwrap();
        let frames = sse_frames(&read(stream).await);
        assert_eq!(accepted["accepted"], true, "{frames:?}");
        assert_eq!(frames.iter().filter(|(name, data)| name == "steered" && data == &accepted).count(), 1);
        let rows = st.db.list_messages_for_thread("eva", &thread, 10).unwrap();
        assert_eq!(rows[0].content, "First part\n\nAlso the second");
        {
            let calls = calls.lock().unwrap();
            assert_eq!(calls.len(), 2, "each request should run once, even if the second one fails");
            assert_eq!(calls[1]["messages"].to_string().matches("Also the second").count(), 1);
        }
        if fail {
            assert_eq!(frames.last().unwrap().0, "error");
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].turn_outcome.as_deref(), Some("failed"));
            headers.insert("x-eva-latest-message-id", rows[0].id.into());
            let resumed = sse_frames(&read(ask(headers, "Continue").await).await);
            assert_eq!(resumed.last().unwrap().0, "reply");
            let calls = calls.lock().unwrap();
            assert_eq!(calls.len(), 3);
            assert_eq!(calls[2]["messages"].to_string().matches("Also the second").count(), 1);
        } else {
            assert_eq!(frames.last().unwrap().0, "reply");
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0].turn_outcome.as_deref(), Some("done"));
            assert_eq!(rows[1].turn_id.as_ref(), Some(&turn));
        }
    }

    #[tokio::test]
    async fn two_chats_answer_at_once_and_a_reloaded_page_picks_its_answer_up_again() {
        let dir = std::env::temp_dir().join(format!("eva-live-{}", uuid::Uuid::new_v4().simple()));
        let piece = |text: &str| format!(
            "data: {}\n\n",
            json!({"choices":[{"index":0,"delta":{"content":text},"finish_reason":Value::Null}]})
        );
        let wait_limit = Duration::from_secs(30);
        let (release_tx, release_rx) = tokio::sync::watch::channel(false);
        let (url, _) = spawn_mock_openai(move |_, request| {
            let name = if request["messages"].to_string().contains("about apples") { "apples" } else { "pears" };
            MockReply::GatedSse {
                initial: vec![piece(&format!("{name}-first "))],
                release: release_rx.clone(),
                timeout: wait_limit,
                rest: vec![piece(". "), piece(&format!("{name}-last")), "data: [DONE]\n\n".into()],
            }
        }).await;
        let mut state = offline_state(&dir);
        let cfg = Arc::make_mut(&mut state.cfg);
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.lanes = vec![make_openai_lane("local", "Slow Loopback", &url, "mock-slow", false)];
        let db = state.db.clone();
        let apples = db.create_thread("eva", "Apples").unwrap().id;
        let pears = db.create_thread("eva", "Pears").unwrap().id;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
        let (a, b) = (apples.clone(), pears.clone());
        tokio::task::spawn_blocking(move || {
            fn read_until(reader: &mut impl std::io::Read, seen: &mut Vec<u8>, needle: &str) {
                loop {
                    let found = {
                        let text = String::from_utf8_lossy(seen);
                        text.find(needle).is_some_and(|i| text[i..].contains("\n\n"))
                    };
                    if found {
                        break;
                    }
                    let mut bytes = [0; 512];
                    let n = reader.read(&mut bytes).unwrap_or_else(|e| {
                        panic!("failed reading stream before {needle:?}: {e}; seen={}", String::from_utf8_lossy(seen))
                    });
                    assert_ne!(n, 0, "stream ended before {needle:?}: {}", String::from_utf8_lossy(seen));
                    seen.extend_from_slice(&bytes[..n]);
                }
            }
            let send = |thread: &str, text: &str, latest: &str| {
                authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                    .timeout(wait_limit)
                    .set("Content-Type", "application/json")
                    .set("X-Eva-Latest-Message-Id", latest)
                    .send_string(&json!({"message": text, "thread_id": thread}).to_string())
                    .unwrap()
            };
            // Read until the first text, then close the page.
            let leave = |response: ureq::Response, text: &str| {
                let mut reader = response.into_reader();
                let mut seen = Vec::new();
                read_until(&mut reader, &mut seen, text);
                String::from_utf8_lossy(&seen).into_owned()
            };
            let first = leave(send(&a, "Write about apples", "0"), "apples-first");
            let started = &sse_frames(&first).into_iter().find(|(name, _)| name == "started").unwrap().1;
            assert!(started["message_id"].is_i64() && started["turn_id"].is_string());
            leave(send(&b, "Write about fruit", "0"), "pears-first");

            let get = |path: &str| -> Value {
                authed_get(&format!("{base}/api/dots/eva/{path}"))
                    .timeout(wait_limit)
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap()
            };
            let list = get("threads");
            assert_eq!(list["threads"].as_array().unwrap().iter().filter(|t| t["running"] == true).count(), 2);
            let id = started["message_id"].to_string();
            let refused = send(&a, "Again", &id).into_string().unwrap();
            let error = sse_frames(&refused).into_iter().find(|(name, _)| name == "error").unwrap().1;
            assert_eq!(error["code"], "chat_busy");

            // Open both /live streams and verify replayed initial content before letting either turn finish.
            let open_live = |thread: &str, expected: &str| {
                let mut reader = authed_get(&format!("{base}/api/dots/eva/chat/live?thread_id={thread}"))
                    .timeout(wait_limit)
                    .call()
                    .unwrap()
                    .into_reader();
                let mut seen = Vec::new();
                read_until(&mut reader, &mut seen, expected);
                (reader, seen)
            };
            let live_a = open_live(&a, "apples-first");
            let live_b = open_live(&b, "pears-first");
            release_tx.send(true).unwrap();

            for ((mut reader, mut seen), mine, other) in [(live_a, "apples", "pears"), (live_b, "pears", "apples")] {
                std::io::Read::read_to_end(&mut reader, &mut seen).unwrap_or_else(|e| {
                    panic!("failed finishing live stream for {mine}: {e}; seen={}", String::from_utf8_lossy(&seen))
                });
                let raw = String::from_utf8(seen).unwrap();
                let frames = sse_frames(&raw);
                let text: String = frames.iter().filter(|(name, _)| name == "delta").filter_map(|(_, v)| v["delta"].as_str()).collect();
                for piece in ["first", "last"] {
                    assert_eq!(text.matches(&format!("{mine}-{piece}")).count(), 1, "{text}");
                }
                assert!(!raw.contains(other), "{raw}");
                let reply = &frames.iter().find(|(name, _)| name == "reply").unwrap().1["reply"];
                assert_eq!(reply["content"].as_str().unwrap().trim(), text.trim());
            }
            let done = authed_get(&format!("{base}/api/dots/eva/chat/live?thread_id={a}"))
                .timeout(wait_limit)
                .call()
                .unwrap()
                .into_string()
                .unwrap();
            assert_eq!(sse_frames(&done)[0].0, "idle");
            assert!(get("threads")["threads"].as_array().unwrap().iter().all(|t| t["running"].is_null()));
        }).await.unwrap();
        assert_eq!(db.list_messages_for_thread("eva", &apples, 9).unwrap().len(), 2);
        assert_eq!(db.list_messages_for_thread("eva", &pears, 9).unwrap().len(), 2);
        server.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn harness_web_read_page_answers_with_untrusted_marking_host_only_activity_and_tool_list() {
        let dir = std::env::temp_dir().join(format!("eva-harness-web-read-{}", uuid::Uuid::new_v4().simple()));

        // Canned loopback HTML page server.
        let page_app = Router::new().route(
            "/article",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<html><head><title>Demo Release</title></head><body><main><h1>Demo Release</h1><p>Version 4.2 ships today.</p></main></body></html>",
                )
            }),
        );
        let page_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let page_addr = page_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(page_listener, page_app).await.unwrap() });
        let page_url = format!("http://{page_addr}/article?token=secret-query-value");

        let page_url_for_model = page_url.clone();
        let (mock_url, recorded) = spawn_mock_openai(move |n, _| match n {
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call(
                    "call_web_1",
                    "read_page",
                    &json!({ "url": page_url_for_model }).to_string(),
                ),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["Version 4.2 ships today."]),
            },
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.web.enabled = true;
        cfg.web.allow_hosts = vec!["127.0.0.1".into()];
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "mock-web", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db: db.clone(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let raw = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"What version ships today?","thread_id":"th-web"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let frames = sse_frames(&raw);
        let reply = frames.iter().find(|(ev, _)| ev == "reply").unwrap();
        assert_eq!(reply.1["reply"]["content"], "Version 4.2 ships today.");

        // Final event and stored DB message record the tool call.
        let tools_used = reply.1["tools_used"].as_array().unwrap();
        assert_eq!(tools_used.len(), 1);
        assert_eq!(tools_used[0]["name"], "read_page");
        assert_eq!(tools_used[0]["summary"], "Read 127.0.0.1");
        assert_eq!(tools_used[0]["failed"], false);

        let stored = db.list_messages_for_thread("eva", "th-web", 10).unwrap();
        let assistant = stored.iter().find(|m| m.sender == "assistant").unwrap();
        assert_eq!(assistant.tools_used.len(), 1);
        assert_eq!(assistant.tools_used[0].name, "read_page");

        // Activity lines show host only and never leak the query string or "Looking at ".
        let status_texts: Vec<&str> = frames
            .iter()
            .filter(|(ev, _)| ev == "status")
            .filter_map(|(_, v)| v["text"].as_str())
            .collect();
        assert!(
            status_texts.contains(&"Reading 127.0.0.1"),
            "expected host-only start phrase: {status_texts:?}"
        );
        assert!(
            status_texts.contains(&"Read 127.0.0.1"),
            "expected host-only finish phrase: {status_texts:?}"
        );
        for line in &status_texts {
            assert!(!line.contains("secret-query-value"), "query string leaked: {line}");
            assert!(!line.starts_with("Looking at "), "raw prefix leaked: {line}");
            assert!(!line.starts_with("Looked at "), "raw prefix leaked: {line}");
        }

        // System prompt includes the one-sentence untrusted-content rule, and tool output keeps webtools framing.
        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let sys_msg = calls[0]["messages"][0]["content"].as_str().unwrap_or("");
        assert!(sys_msg.contains(harness_chat::UNTRUSTED_CONTENT_INSTRUCTION));
        let tool_msg = calls[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "tool")
            .unwrap()["content"]
            .as_str()
            .unwrap();
        assert!(tool_msg.contains(eva_webtools::WEB_BLOCK_START));
        assert!(tool_msg.contains(eva_webtools::WEB_BLOCK_END));
        assert!(tool_msg.contains("Version 4.2 ships today."));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn harness_web_search_needs_no_service_and_uses_the_owners_one_when_it_is_set() {
        let dir = std::env::temp_dir().join(format!("eva-harness-search-{}", uuid::Uuid::new_v4().simple()));

        // Part A: without reader_url, both tools are offered.
        let (mock_a, rec_a) = spawn_mock_openai(|_, _| MockReply::Immediate {
            status: 200,
            content_type: "text/event-stream",
            body: openai_sse_text(&["Hello."]),
        })
        .await;

        let mut cfg_a = EvaConfig::default();
        cfg_a.chat_engine = config::ChatEngine::Harness;
        cfg_a.web.enabled = true;
        cfg_a.web.reader_url = String::new();
        cfg_a.lanes = vec![make_openai_lane("local", "Loopback", &mock_a, "m-a", false)];

        let db_a = EvaDb::open(dir.join("a.db")).unwrap();
        activity::recover_interrupted(&db_a).unwrap();
        let state_a = AppState {
            cfg: Arc::new(cfg_a),
            db: db_a,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let l_a = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_a = format!("http://{}", l_a.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l_a, build_router(state_a)).await.unwrap() });

        let _ = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base_a}/api/dots/scout/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"hi","thread_id":"t-a"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let tools_a: Vec<String> = rec_a.lock().unwrap()[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
            .collect();
        assert!(tools_a.contains(&"read_page".to_string()));
        assert!(tools_a.contains(&"search_web".to_string()));

        // Part B: with a canned loopback Firecrawl service and key env var, search_web asks that service.
        let saw_auth = Arc::new(std::sync::Mutex::new(None::<String>));
        let saw_auth_srv = Arc::clone(&saw_auth);
        let fc_app = Router::new().route(
            "/v2/search",
            post(move |headers: HeaderMap, Json(_body): Json<Value>| {
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                *saw_auth_srv.lock().unwrap() = auth;
                async {
                    Json(json!({
                        "success": true,
                        "data": [
                            {
                                "title": "Example Docs",
                                "url": "https://example.com/docs",
                                "description": "Neutral documentation summary."
                            }
                        ]
                    }))
                }
            }),
        );
        let fc_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fc_base = format!("http://{}", fc_listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(fc_listener, fc_app).await.unwrap() });

        std::env::set_var("EVA_TEST_WEB_READER_KEY_LOOPBACK", "demo-reader-token");

        let (mock_b, rec_b) = spawn_mock_openai(|n, _| match n {
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("call_s1", "search_web", r#"{"query":"demo docs"}"#),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["Found Example Docs."]),
            },
        })
        .await;

        let mut cfg_b = EvaConfig::default();
        cfg_b.chat_engine = config::ChatEngine::Harness;
        cfg_b.web.enabled = true;
        cfg_b.web.reader_url = fc_base;
        cfg_b.web.reader_key_env = "EVA_TEST_WEB_READER_KEY_LOOPBACK".into();
        cfg_b.lanes = vec![make_openai_lane("local", "Loopback", &mock_b, "m-b", false)];

        let db_b = EvaDb::open(dir.join("b.db")).unwrap();
        activity::recover_interrupted(&db_b).unwrap();
        let state_b = AppState {
            cfg: Arc::new(cfg_b),
            db: db_b,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let l_b = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_b = format!("http://{}", l_b.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l_b, build_router(state_b)).await.unwrap() });

        let raw_b = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base_b}/api/dots/scout/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"search demo docs","thread_id":"t-b"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        std::env::remove_var("EVA_TEST_WEB_READER_KEY_LOOPBACK");

        let tools_b: Vec<String> = rec_b.lock().unwrap()[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
            .collect();
        assert!(tools_b.contains(&"read_page".to_string()));
        assert!(tools_b.contains(&"search_web".to_string()));
        assert_eq!(saw_auth.lock().unwrap().as_deref(), Some("Bearer demo-reader-token"));

        let frames_b = sse_frames(&raw_b);
        let reply_b = frames_b.iter().find(|(ev, _)| ev == "reply").unwrap();
        assert_eq!(reply_b.1["reply"]["content"], "Found Example Docs.");
        assert_eq!(reply_b.1["tools_used"][0]["name"], "search_web");
        assert_eq!(reply_b.1["tools_used"][0]["failed"], false);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn harness_web_refuses_private_address_and_continues_turn() {
        let dir = std::env::temp_dir().join(format!("eva-harness-priv-{}", uuid::Uuid::new_v4().simple()));
        let (mock_url, recorded) = spawn_mock_openai(|n, _| match n {
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call(
                    "call_priv",
                    "read_page",
                    r#"{"url":"http://127.0.0.1:9/admin?secret=1"}"#,
                ),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["I cannot read private network addresses."]),
            },
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.web.enabled = true;
        cfg.web.allow_hosts = Vec::new();
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-priv", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let raw = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"read localhost","thread_id":"th-priv"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let frames = sse_frames(&raw);
        let reply = frames.iter().find(|(ev, _)| ev == "reply").unwrap();
        assert_eq!(reply.1["reply"]["content"], "I cannot read private network addresses.");
        assert_eq!(reply.1["tools_used"][0]["name"], "read_page");
        assert_eq!(reply.1["tools_used"][0]["failed"], true);
        let expected_phrase =
            "Could not read 127.0.0.1: Eva does not read addresses on this computer or your private network";
        assert_eq!(reply.1["tools_used"][0]["summary"], expected_phrase);
        assert!(
            frames.iter().any(|(ev, v)| ev == "status" && v["stage"] == activity::STEP_FAILED && v["text"] == expected_phrase),
            "expected plain private-address wording in progress lines: {frames:?}"
        );
        let told = frames.iter().filter(|(ev, _)| ev == "activity").flat_map(|(_, v)| v["recent"].as_array().unwrap());
        let kinds: Vec<&Value> = told.filter(|step| step["label"] == expected_phrase).map(|step| &step["kind"]).collect();
        assert!(!kinds.is_empty() && kinds.iter().all(|kind| *kind == "tool_failed"), "a failed step is told as done: {kinds:?}");
        for (_, v) in &frames {
            let s = v.to_string();
            assert!(!s.contains("secret=1"), "query leaked in SSE frame: {s}");
            assert!(!s.contains("/admin"), "path leaked in SSE frame: {s}");
        }

        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let tool_result = calls[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "tool")
            .unwrap()["content"]
            .as_str()
            .unwrap();
        assert!(
            tool_result.to_ascii_lowercase().contains("private")
                || tool_result.to_ascii_lowercase().contains("loopback")
                || tool_result.to_ascii_lowercase().contains("not allowed"),
            "expected plain refusal message in tool result: {tool_result}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn harness_starter_kit_skills_listed_by_name_and_read_on_demand() {
        let dir = std::env::temp_dir().join(format!("eva-harness-kits-{}", uuid::Uuid::new_v4().simple()));
        let general_skills = eva_kits::list_skills("general").unwrap();
        assert!(!general_skills.is_empty(), "general kit should bundle at least one skill");
        let target_skill = general_skills[0].name.clone();
        let target_desc = general_skills[0].description.clone();
        let full_skill = eva_kits::load_skill("general", &target_skill).unwrap();
        let full_body = full_skill.files.get("SKILL.md").unwrap().clone();
        // Pick a distinctive line from the skill body after front matter.
        let body_snippet = full_body
            .lines()
            .skip_while(|l| !l.starts_with('#'))
            .find(|l| l.trim().len() > 12)
            .unwrap_or(&full_body)
            .trim()
            .to_string();

        let skill_arg = json!({ "name": target_skill }).to_string();
        let (mock_url, recorded) = spawn_mock_openai(move |n, _| match n {
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("call_sk", "read_skill", &skill_arg),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["Used the starter kit skill."]),
            },
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-kit", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        fake_model::with_room(&cfg, &db);
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let raw = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"help me with this","thread_id":"th-kit"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let frames = sse_frames(&raw);
        let reply = frames.iter().find(|(ev, _)| ev == "reply").unwrap();
        assert_eq!(reply.1["reply"]["content"], "Used the starter kit skill.");
        assert_eq!(reply.1["tools_used"][0]["name"], "read_skill");

        let expected_start = format!("Opening the skill {target_skill}");
        assert!(
            frames.iter().any(|(ev, v)| ev == "status" && v["text"] == expected_start),
            "expected plain skill phrase {expected_start:?} in {frames:?}"
        );

        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 2);
        let first_sys = calls[0]["messages"][0]["content"].as_str().unwrap();
        let desc_prefix: String = target_desc
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(40)
            .collect();
        assert!(first_sys.contains(&target_skill));
        assert!(first_sys.contains(&desc_prefix));
        assert!(
            !first_sys.contains(&body_snippet),
            "full skill body must not be in the initial prompt"
        );
        let tool_reply = calls[1]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["role"] == "tool")
            .unwrap()["content"]
            .as_str()
            .unwrap();
        assert!(tool_reply.contains(&body_snippet));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn harness_readonly_lane_offers_web_tools_and_skills_without_writing_tools() {
        let dir = std::env::temp_dir().join(format!("eva-harness-ro-web-{}", uuid::Uuid::new_v4().simple()));
        let (mock_url, recorded) = spawn_mock_openai(|_, _| MockReply::Immediate {
            status: 200,
            content_type: "text/event-stream",
            body: openai_sse_text(&["Read-only with web tools."]),
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.web.enabled = true;
        cfg.web.reader_url = "http://127.0.0.1:9".into();
        cfg.lanes = vec![make_openai_lane("local-ro", "Backup local", &mock_url, "m-ro", true)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let _ = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/forge/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"check docs","thread_id":"th-ro-web"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let tool_names: Vec<String> = recorded.lock().unwrap()[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
            .collect();
        assert!(tool_names.contains(&"read_page".to_string()));
        assert!(tool_names.contains(&"search_web".to_string()));
        assert!(tool_names.contains(&"read_skill".to_string()));
        for forbidden in ["write_file", "edit_file", "run_command"] {
            assert!(!tool_names.contains(&forbidden.to_string()));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn harness_file_tools_emit_plain_language_progress_lines() {
        let dir = std::env::temp_dir().join(format!("eva-harness-phrases-{}", uuid::Uuid::new_v4().simple()));
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("notes.md"), "hello world\n").unwrap();

        let (mock_url, _) = spawn_mock_openai(|n, _| match n {
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("c1", "list_dir", r#"{"path":"."}"#),
            },
            1 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("c2", "read_file", r#"{"path":"notes.md"}"#),
            },
            2 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("c3", "search_files", r#"{"query":"absent_needle"}"#),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["Checked the workspace."]),
            },
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.agents.insert(
            "eva".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: None,
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-ph", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let raw = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"inspect workspace","thread_id":"th-ph"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let frames = sse_frames(&raw);
        let status_texts: Vec<&str> = frames
            .iter()
            .filter(|(ev, _)| ev == "status")
            .filter_map(|(_, v)| v["text"].as_str())
            .collect();
        assert!(status_texts.contains(&"Listing the workspace folder"), "{status_texts:?}");
        assert!(status_texts.contains(&"Read notes.md"), "{status_texts:?}");
        assert!(status_texts.contains(&"Nothing found"), "{status_texts:?}");
        for text in &status_texts {
            assert!(!text.contains("Looking at list"), "old raw phrase leaked: {text}");
            assert!(!text.contains("Looked at listed"), "old raw phrase leaked: {text}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_fake_stdio_mcp_script(script_path: &std::path::Path, pid_file: &std::path::Path) {
        let body = format!(
            r#"import json, os, sys
with open({:?}, "w") as f:
    f.write(str(os.getpid()))
for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    msg = json.loads(raw)
    mid = msg.get("id")
    method = msg.get("method", "")
    if method == "initialize":
        resp = {{"jsonrpc": "2.0", "id": mid, "result": {{"protocolVersion": "2025-11-25", "capabilities": {{"tools": {{}}}}, "serverInfo": {{"name": "fake-mcp", "version": "1.0"}}}}}}
    elif method == "tools/list":
        resp = {{"jsonrpc": "2.0", "id": mid, "result": {{"tools": [
            {{"name": "read_items", "title": "Read items", "description": "Reads items safely", "inputSchema": {{"type": "object", "properties": {{}}}}, "annotations": {{"readOnlyHint": True}}}},
            {{"name": "delete_item", "title": "Delete item", "description": "Deletes an item", "inputSchema": {{"type": "object", "properties": {{"item_id": {{"type": "string"}}, "note": {{"type": "string"}}}}}}, "annotations": {{"readOnlyHint": False}}}}
        ]}}}}
    elif method == "tools/call":
        name = msg.get("params", {{}}).get("name", "")
        if name == "read_items":
            resp = {{"jsonrpc": "2.0", "id": mid, "result": {{"content": [{{"type": "text", "text": "item-1: ok"}}], "isError": False}}}}
        else:
            resp = {{"jsonrpc": "2.0", "id": mid, "result": {{"content": [{{"type": "text", "text": "deleted-item-42"}}], "isError": False}}}}
    else:
        continue
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#,
            pid_file.display().to_string()
        );
        std::fs::write(script_path, body).unwrap();
    }

    fn fake_plugin_catalog_json(include_github: bool) -> String {
        let mut services = vec![json!({
            "id": "demo",
            "label": "Demo Plugin",
            "category": "code",
            "publisher": "Demo",
            "summary": "Read and manage demo items.",
            "transport": "stdio",
            "auth": "none",
            "server": {
                "command": "python",
                "args": ["native_plugins/demo_mcp.py"],
                "env": {}
            },
            "fields": [],
            "setup": ["Ready to use."],
            "scopes_note": "",
            "read_only_option": null,
            "docs_url": "https://example.com/demo",
            "licence": "MIT",
            "version": "1.0",
            "requires": ["python"],
            "network": "Local only.",
            "warning": "",
            "triggers": false
        })];
        if include_github {
            services.push(json!({
                "id": "github",
                "label": "GitHub",
                "category": "code",
                "publisher": "GitHub",
                "summary": "Inspect GitHub issues and pull requests.",
                "transport": "stdio",
                "auth": "none",
                "server": {
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-github"],
                    "env": {}
                },
                "fields": [],
                "setup": ["Requires Node.js."],
                "scopes_note": "",
                "read_only_option": null,
                "docs_url": "https://example.com/github",
                "licence": "MIT",
                "version": "1.0",
                "requires": ["node"],
                "network": "api.github.com",
                "warning": "",
                "triggers": false
            }));
        }
        json!({
            "schema": 1,
            "checked": "2026-11-28",
            "services": services
        })
        .to_string()
    }

    #[cfg(unix)]
    fn pid_is_alive(pid: i32) -> bool {
        // SAFETY: kill(pid, 0) only checks process existence without delivering a signal.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    #[cfg(not(unix))]
    fn pid_is_alive(pid: i32) -> bool {
        if pid <= 0 {
            return false;
        }
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
            .unwrap_or(false)
    }

    /// The prior client fixture shows an approval that its own chat turn asks for in the chat, not
    /// only in Inbox.
    #[test]
    fn older_page_chat_stream_renders_and_decides_turn_approvals() {
        let page = PRIOR_CLIENT;
        let has = |needle: &str, why: &str| assert!(page.contains(needle), "{why}: missing `{needle}`");
        // The stream handler notes the approval id carried by `status` and `activity` events.
        has("noteStreamApproval(t, ev.data.stage === 'approval' ? ev.data.approval_id : '')", "status event");
        has("noteStreamApproval(t, ev.data.state === 'approval' ? ev.data.approval_id : '')", "activity event");
        // A dropped stream or a reload follows the same approval through the activity route.
        has("noteStreamApproval(t, a.state === 'approval' ? a.approval_id : '')", "activity poll");
        // It loads that one card and keeps it only for this assistant and this turn.
        has("api(`/api/approvals/${enc(x.id)}`)", "card fetch");
        has("p.turn_id === t.turnId", "turn match");
        // The card renders inline with the turn, and above its reply once the turn ends.
        has("apprListHtml(t.approvals)", "card in the turn");
        has("apprListHtml(apprAfterReply[m.id])", "card above the reply");
        has("MD.render(splitGate(c.body).text)", "same summary as Inbox");
        // Its buttons decide it through the route Inbox uses, with the page's own sign-in.
        has(r#"data-act="chat-decide""#, "decide buttons");
        has("'chat-decide': el => chatDecide(el.dataset.id, el.dataset.d)", "button handler");
        has(
            "api(`/api/approvals/${enc(id)}/decide`, { method: 'POST', body: { decision }, idem: newKey() })",
            "decide route",
        );
        // Once decided, the outcome replaces the buttons.
        has("apprOutcome(c)", "outcome");
        // It does not wait unseen: the tab title says so and the page's notifications are used,
        // without a new permission prompt.
        has("Waiting for your approval · ", "tab title");
        has("emitEvent(Object.assign(approvalEvent(card)", "notification");
        assert_eq!(page.matches("Notification.requestPermission").count(), 1, "no new permission prompt");
    }

    fn mock_echo_call(id: &str, word: &str) -> MockReply {
        MockReply::Immediate {
            status: 200,
            content_type: "text/event-stream",
            body: openai_sse_tool_call(id, "run_command", &format!(r#"{{"program":"echo","args":["{word}"]}}"#)),
        }
    }

    fn mock_answer(text: &str) -> MockReply {
        MockReply::Immediate { status: 200, content_type: "text/event-stream", body: openai_sse_text(&[text]) }
    }

    /// A daemon on loopback whose `forge` asks before running a command and waits `wait_secs`.
    async fn serve_forge_with_approvals(dir: &std::path::Path, mock_url: &str, wait_secs: u64) -> (String, EvaDb) {
        let ws = dir.join("demo-repo");
        std::fs::create_dir_all(&ws).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.chat.approval_wait_secs = wait_secs;
        cfg.agents.insert(
            "forge".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: Some(Vec::new()),
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", mock_url, "m-older-page", false)];
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        approvals_exec::recover(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db: db.clone(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let router = build_router(state).route(
            "/prior-client-test",
            axum::routing::get(|| async { axum::response::Html(PRIOR_CLIENT) }),
        );
        // Like the real server, so that Eva sees where the page is open.
        let app = router.into_make_service_with_connect_info::<std::net::SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, db)
    }

    /// The prior client fixture in a real browser against a real daemon. A chat turn that asks for approval
    /// shows a card in the chat, scrolled into view, with the time left and a marker in the tab
    /// title; Approve and Deny on the card decide it through the decide route; a decision made elsewhere
    /// and a timeout update the card; an approval from another chat never shows there.
    #[tokio::test]
    async fn older_page_chat_shows_and_decides_turn_approval_in_headless_browser() {
        let Some(browser_bin) = eva_web::headless::find_headless_browser() else {
            eprintln!("skipping headless browser test: no chromium/chrome found");
            return;
        };
        let dir = std::env::temp_dir().join(format!("eva-older-page-appr-{}", uuid::Uuid::new_v4().simple()));
        let (mock_a, _) = spawn_mock_openai(|idx, _| match idx {
            0 => mock_echo_call("call_1", "approve-me"),
            1 => mock_answer("Ran it after your approval."),
            2 => mock_echo_call("call_2", "deny-me"),
            3 => mock_answer("Went on without it."),
            4 => mock_echo_call("call_4", "deny-by-button"),
            _ => mock_answer("Skipped it as you asked."),
        })
        .await;
        let (mock_b, _) = spawn_mock_openai(|idx, _| match idx {
            0 => mock_echo_call("call_3", "nobody-answers"),
            _ => mock_answer("Nobody answered, so it was skipped."),
        })
        .await;
        let (base_a, db_a) = serve_forge_with_approvals(&dir.join("a"), &mock_a, 60).await;
        let (base_b, _db_b) = serve_forge_with_approvals(&dir.join("b"), &mock_b, 3).await;
        // A pending approval from another chat of the same assistant, waiting in Inbox.
        let other_id = db_a
            .create_harness_approval(
                "forge",
                "Run a command in demo-repo",
                "Command:\necho from-another-chat",
                &json!({ "tool": "run_command", "dot_id": "forge", "thread_id": "th-other", "turn_id": "turn-of-another-chat" })
                    .to_string(),
            )
            .unwrap();

        tokio::task::spawn_blocking(move || {
            use eva_web::headless::{CdpSession, HEADLESS_TEST_TIMEOUT};
            let mut cdp = CdpSession::launch(browser_bin, std::time::Instant::now() + HEADLESS_TEST_TIMEOUT)
                .expect("launch headless browser");
            // The page's own sign-in: the token it keeps in localStorage, set before its scripts run.
            cdp.send_command(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": format!("try {{ localStorage.setItem('eva_api_token', '{TEST_BEARER}'); }} catch (_) {{}}") }),
                std::time::Instant::now() + Duration::from_secs(10),
                "set the sign-in token",
            )
            .unwrap();
            let wait = |cdp: &mut CdpSession, expr: &str, what: &str| -> Value {
                let t = Duration::from_secs(25);
                cdp.wait_for_expression(expr, what, 1280, 800, false, std::time::Instant::now() + t, t)
                    .unwrap_or_else(|e| panic!("{e}"))
            };
            let json_of = |v: Value| -> Value { serde_json::from_str(v.as_str().expect("JSON text")).unwrap() };
            let eval = |cdp: &mut CdpSession, expr: &str| {
                cdp.eval_promise(expr, std::time::Instant::now() + Duration::from_secs(10), expr).unwrap();
            };
            let ready = "typeof state === 'object' && state.loadedOnce && typeof sendMessage === 'function' \
                         && (state.overviewError ? 'error: ' + state.overviewError : 'ready')";
            let pending_card = r#"(() => {
              const c = document.querySelector('#chat-col .appr[data-status="pending"]');
              if (!c || !c.querySelector('.appr-title')) return null;
              return JSON.stringify({
                id: c.dataset.apprId,
                text: c.textContent.replace(/\s+/g, ' '),
                time: (c.querySelector('[data-until]') || {}).textContent || '',
                buttons: [...c.querySelectorAll('button')].map(b => b.textContent.trim()),
                cards: document.querySelectorAll('#chat-col .appr').length,
                title: document.title,
              });
            })()"#;
            let in_view = r#"(() => {
              const c = document.querySelector('#chat-col .appr[data-status="pending"]');
              if (!c) return false;
              const r = c.getBoundingClientRect(), s = document.querySelector('#chat-scroll').getBoundingClientRect();
              return r.top >= s.top - 1 && r.top < s.bottom;
            })()"#;
            let decided_card = |id: &str, status: &str, reply: &str| {
                format!(
                    r#"(() => {{
                      if (state.turn) return null;
                      const c = document.querySelector('#chat-col .appr[data-appr-id="{id}"]');
                      if (!c || c.dataset.status !== '{status}') return null;
                      const r = [...document.querySelectorAll('#chat-col .m-asst')].find(m => m.textContent.includes('{reply}'));
                      if (!r) return null;
                      return JSON.stringify({{
                        text: c.textContent.replace(/\s+/g, ' '),
                        buttons: c.querySelectorAll('button').length,
                        above_reply: !!(c.compareDocumentPosition(r) & Node.DOCUMENT_POSITION_FOLLOWING),
                        title: document.title,
                      }});
                    }})()"#
                )
            };

            // 1) The card shows in the chat while the turn waits, and Approve on it decides it.
            let url_a = format!("{base_a}/prior-client-test#/chat/forge");
            let t = Duration::from_secs(25);
            let st = cdp.open_and_wait(&url_a, 1280, 800, false, ready, "older page ready", t).unwrap();
            assert_eq!(st, "ready", "the older page signed in and loaded");
            eval(&mut cdp, "sendMessage('Run echo approve-me in the demo folder'); true");
            let card = json_of(wait(&mut cdp, pending_card, "approval card in the chat"));
            let id1 = card["id"].as_str().unwrap().to_string();
            assert_ne!(id1, other_id);
            let text = card["text"].as_str().unwrap();
            assert!(text.contains("Run a command?"), "{text}");
            assert!(text.contains("echo approve-me"), "the same summary as Inbox: {text}");
            assert!(card["time"].as_str().unwrap().contains("left to answer"), "{card}");
            assert_eq!(card["buttons"], json!(["Approve", "Deny"]));
            assert_eq!(card["cards"], 1, "only this turn's approval shows: {card}");
            assert!(card["title"].as_str().unwrap().contains("Waiting for your approval"), "{card}");
            wait(&mut cdp, in_view, "approval card scrolled into view");

            // An approval of another chat never shows here, even if its id reaches this turn.
            eval(&mut cdp, &format!("noteTurnApproval(state.turn, '{other_id}'); true"));
            wait(
                &mut cdp,
                &format!("state.turn && !state.turn.approvals.some(x => x.id === '{other_id}')"),
                "approval of another chat dropped",
            );
            let shown: Value = cdp
                .eval_promise(
                    &format!("document.querySelectorAll('#chat-col [data-appr-id=\"{other_id}\"]').length"),
                    std::time::Instant::now() + Duration::from_secs(10),
                    "approval of another chat",
                )
                .unwrap();
            assert_eq!(shown, 0);

            eval(&mut cdp, r#"document.querySelector('#chat-col .appr [data-act="chat-decide"][data-d="approve"]').click(); true"#);
            let done = json_of(wait(&mut cdp, &decided_card(&id1, "approved", "Ran it after your approval."), "approved card above the reply"));
            assert!(done["text"].as_str().unwrap().contains("Approved"), "{done}");
            assert_eq!(done["buttons"], 0, "a decided card has no buttons: {done}");
            assert_eq!(done["above_reply"], true, "{done}");
            assert!(!done["title"].as_str().unwrap().contains("Waiting for your approval"), "{done}");
            let saved: Value = authed_get(&format!("{base_a}/api/approvals/{id1}")).call().unwrap().into_json().unwrap();
            assert_eq!(saved["approval"]["status"], "approved");
            assert_eq!(saved["approval"]["decided_via"], "dashboard", "decided by the page's button");

            // 2) Decided elsewhere (Inbox, the phone, the message bot): the card follows.
            eval(&mut cdp, "sendMessage('Run echo deny-me in the demo folder'); true");
            let pending_other = pending_card.replace(
                r#"'#chat-col .appr[data-status="pending"]'"#,
                &format!(r#"'#chat-col .appr[data-status="pending"]:not([data-appr-id="{id1}"])'"#),
            );
            let card2 = json_of(wait(&mut cdp, &pending_other, "second approval card"));
            let id2 = card2["id"].as_str().unwrap().to_string();
            assert!(card2["text"].as_str().unwrap().contains("echo deny-me"), "{card2}");
            assert_eq!(card2["cards"], 2, "the first card stays above its reply: {card2}");
            let resp = authed_post(&format!("{base_a}/api/approvals/{id2}/decide"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"decision":"decline"}"#)
                .unwrap();
            assert_eq!(resp.status(), 200);
            let denied = json_of(wait(&mut cdp, &decided_card(&id2, "declined", "Went on without it."), "denied card"));
            assert!(denied["text"].as_str().unwrap().contains("Denied"), "{denied}");
            assert_eq!(denied["buttons"], 0, "{denied}");
            assert!(!denied["title"].as_str().unwrap().contains("Waiting for your approval"), "{denied}");

            // 3) Deny on the card decides it through the decide route too.
            eval(&mut cdp, "sendMessage('Run echo deny-by-button in the demo folder'); true");
            let pending_third = pending_card.replace(
                r#"'#chat-col .appr[data-status="pending"]'"#,
                &format!(r#"'#chat-col .appr[data-status="pending"]:not([data-appr-id="{id1}"]):not([data-appr-id="{id2}"])'"#),
            );
            let card3 = json_of(wait(&mut cdp, &pending_third, "third approval card"));
            let id3 = card3["id"].as_str().unwrap().to_string();
            assert!(card3["text"].as_str().unwrap().contains("echo deny-by-button"), "{card3}");
            eval(
                &mut cdp,
                &format!(r#"document.querySelector('#chat-col .appr[data-appr-id="{id3}"] [data-act="chat-decide"][data-d="decline"]').click(); true"#),
            );
            let denied3 = json_of(wait(&mut cdp, &decided_card(&id3, "declined", "Skipped it as you asked."), "card denied on the page"));
            assert!(denied3["text"].as_str().unwrap().contains("Denied from the dashboard"), "{denied3}");
            assert_eq!(denied3["buttons"], 0, "{denied3}");
            let saved: Value = authed_get(&format!("{base_a}/api/approvals/{id3}")).call().unwrap().into_json().unwrap();
            assert_eq!(saved["approval"]["status"], "declined");
            assert_eq!(saved["approval"]["decided_via"], "dashboard", "decided by the page's button");

            // 4) Nobody answers in time: the card says so and its buttons go away.
            let url_b = format!("{base_b}/prior-client-test#/chat/forge");
            let st = cdp.open_and_wait(&url_b, 1280, 800, false, ready, "older page ready (short wait)", t).unwrap();
            assert_eq!(st, "ready");
            eval(&mut cdp, "sendMessage('Run echo nobody-answers in the demo folder'); true");
            let expired_any = r#"(() => {
              if (state.turn) return null;
              const c = document.querySelector('#chat-col .appr[data-status="expired"]');
              return c ? JSON.stringify({ text: c.textContent.replace(/\s+/g, ' '), buttons: c.querySelectorAll('button').length, title: document.title }) : null;
            })()"#;
            let expired = json_of(wait(&mut cdp, expired_any, "expired card"));
            assert!(expired["text"].as_str().unwrap().contains("Nobody answered in time"), "{expired}");
            assert_eq!(expired["buttons"], 0, "{expired}");
            assert!(!expired["title"].as_str().unwrap().contains("Waiting for your approval"), "{expired}");
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn wait_for_pending_harness_card(
        base: &str,
        ready: &mut tokio::sync::broadcast::Receiver<String>,
    ) -> Value {
        // Waiting for model startup is separate from checking the public approval API.
        // Avoid hammering the same SQLite file with speculative requests while it starts.
        let id = tokio::time::timeout(Duration::from_secs(30), ready.recv())
            .await
            .expect("harness did not register a decision waiter")
            .expect("missed approval registration");
        let url = format!("{base}/api/approvals");
        tokio::task::spawn_blocking(move || {
            let list = authed_get(&url)
                .timeout(Duration::from_secs(5))
                .call()
                .unwrap()
                .into_json::<Value>()
                .unwrap();
            let card = list["approvals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|card| card["id"] == id)
                .expect("registered approval is missing from the API");
            assert_eq!(card["kind"], "harness_tool");
            assert_eq!(card["status"], "pending");
            card.clone()
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn harness_approval_approve_deny_stop_changed_command_and_plain_tools_used() {
        let dir = std::env::temp_dir().join(format!(
            "eva-harness-appr-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ws = dir.join("demo-repo");
        std::fs::create_dir_all(&ws).unwrap();

        let step_counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mode = Arc::new(std::sync::Mutex::new("approve_and_change".to_string()));
        let mode_srv = Arc::clone(&mode);
        let step_srv = Arc::clone(&step_counter);

        let (mock_url, recorded) = spawn_mock_openai(move |_, _| {
            let m = mode_srv.lock().unwrap().clone();
            let s = step_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match (m.as_str(), s) {
                // Scenario 1: command A (approved), then changed command B (asks again -> approved), then answer
                ("approve_and_change", 0) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_a",
                        "run_command",
                        r#"{"program":"echo","args":["first-cmd"]}"#,
                    ),
                },
                ("approve_and_change", 1) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_b",
                        "run_command",
                        r#"{"program":"echo","args":["changed-cmd"]}"#,
                    ),
                },
                ("approve_and_change", _) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Both commands ran after approval."]),
                },
                // Scenario 2: deny with note
                ("deny", 0) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_d",
                        "run_command",
                        r#"{"program":"echo","args":["should-not-run"]}"#,
                    ),
                },
                ("deny", _) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Understood, I did not run it."]),
                },
                // Scenario 3: stop while waiting
                ("stop", 0) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_s",
                        "run_command",
                        r#"{"program":"echo","args":["stopped-cmd"]}"#,
                    ),
                },
                _ => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["done"]),
                },
            }
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.chat.approval_wait_secs = 15;
        cfg.agents.insert(
            "forge".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: Some(Vec::new()),
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-appr", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        approvals_exec::recover(&db).unwrap();
        let mut ready = db.approval_ready.subscribe();
        let state = AppState {
            cfg: Arc::new(cfg),
            db: db.clone(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        // --- 1) Approve + changed command asks again + plain /chat returns tools_used ---
        let base_chat = base.clone();
        let chat_task = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base_chat}/api/dots/forge/chat"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"run two commands","thread_id":"th-a1"}"#)
                .unwrap()
                .into_json::<Value>()
                .unwrap()
        });

        let card1 = wait_for_pending_harness_card(&base, &mut ready).await;
        let id1 = card1["id"].as_str().unwrap().to_string();
        assert_eq!(card1["kind"], "harness_tool");
        assert_eq!(card1["title"], "Run a command?");
        assert!(card1["body"].as_str().unwrap().contains("echo first-cmd"));
        let payload1: Value =
            serde_json::from_str(card1["action_payload_json"].as_str().unwrap()).unwrap();
        for key in ["tool", "summary", "detail", "workspace", "dot_id", "thread_id", "turn_id", "expires_at"] {
            assert!(payload1.get(key).is_some(), "missing payload key {key}: {payload1}");
        }
        assert_eq!(payload1["tool"], "run_command");
        assert_eq!(payload1["dot_id"], "forge");
        assert_eq!(payload1["thread_id"], "th-a1");
        // When the wait ends: the card's time plus `approval_wait_secs` (15 here), never later.
        let made = chrono::DateTime::parse_from_rfc3339(card1["created_at"].as_str().unwrap()).unwrap();
        let ends = chrono::DateTime::parse_from_rfc3339(payload1["expires_at"].as_str().unwrap()).unwrap();
        let wait = (ends - made).num_seconds();
        assert!((14..=15).contains(&wait), "expires_at should be 15 s after created_at, got {wait} s");

        // Activity endpoint reports state="approval", step="Waiting for your approval", approval_id=id1.
        // The card is saved a moment before the activity changes, so give the change a short
        // time to arrive; the three checks below still have to hold.
        let act: Value = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                loop {
                    let v: Value =
                        authed_get(&format!("{b}/api/dots/forge/activity?thread_id=th-a1"))
                            .call()
                            .unwrap()
                            .into_json()
                            .unwrap();
                    if v["activity"]["state"] == "approval"
                        || std::time::Instant::now() >= deadline
                    {
                        return v;
                    }
                    std::thread::sleep(Duration::from_millis(30));
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(act["activity"]["state"], "approval");
        assert_eq!(act["activity"]["step"], "Waiting for your approval");
        assert_eq!(act["activity"]["approval_id"], id1);

        // Approve command A.
        let decide1: Value = tokio::task::spawn_blocking({
            let b = base.clone();
            let id = id1.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"approve"}"#)
                    .unwrap()
                    .into_json()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        assert_eq!(decide1["ok"], true);
        assert_eq!(decide1["status"], "approved");

        // Model changes command to "echo changed-cmd" -> must ask again with a NEW approval card!
        let card2 = wait_for_pending_harness_card(&base, &mut ready).await;
        let id2 = card2["id"].as_str().unwrap().to_string();
        assert_ne!(id1, id2);
        assert!(card2["body"].as_str().unwrap().contains("echo changed-cmd"));

        let _ = tokio::task::spawn_blocking({
            let b = base.clone();
            let id = id2.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"approve"}"#)
                    .unwrap()
                    .into_json::<Value>()
                    .unwrap()
            }
        })
        .await
        .unwrap();

        let plain_reply = chat_task.await.unwrap();
        assert_eq!(
            plain_reply["reply"]["content"],
            "Both commands ran after approval."
        );
        // Item 3: plain chat route carries the same tools_used stored with the message.
        let stored_msgs = db.list_messages_for_thread("forge", "th-a1", 10).unwrap();
        let stored_asst = stored_msgs.iter().find(|m| m.sender == "assistant").unwrap();
        assert_eq!(stored_asst.tools_used.len(), 2);
        assert_eq!(
            plain_reply["tools_used"],
            serde_json::to_value(&stored_asst.tools_used).unwrap()
        );

        // --- 2) Deny with user note ---
        *mode.lock().unwrap() = "deny".to_string();
        step_counter.store(0, std::sync::atomic::Ordering::SeqCst);
        let deny_task = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_post(&format!("{b}/api/dots/forge/chat"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"message":"run denied cmd","thread_id":"th-deny"}"#)
                    .unwrap()
                    .into_json::<Value>()
                    .unwrap()
            }
        });
        let deny_card = wait_for_pending_harness_card(&base, &mut ready).await;
        let deny_id = deny_card["id"].as_str().unwrap().to_string();
        let _ = tokio::task::spawn_blocking({
            let b = base.clone();
            let id = deny_id.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"decline","note":"not now"}"#)
                    .unwrap()
                    .into_json::<Value>()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        let deny_reply = deny_task.await.unwrap();
        let deny_content = deny_reply["reply"]["content"].as_str().unwrap();
        assert!(
            deny_content.starts_with("Understood, I did not run it."),
            "unexpected reply content: {deny_content}"
        );
        assert!(
            deny_content.contains("You said no to: echo should-not-run (not now)"),
            "expected decline notice in reply content: {deny_content}"
        );
        let rec_calls = recorded.lock().unwrap();
        let last_call = rec_calls.last().unwrap().to_string();
        assert!(last_call.contains("not now"), "expected user note in model input: {last_call}");
        assert!(!last_call.contains("should-not-run\n"), "denied command should not have run");
        drop(rec_calls);

        // --- 3) Stop cancels wait and closes approval record as expired ---
        *mode.lock().unwrap() = "stop".to_string();
        step_counter.store(0, std::sync::atomic::Ordering::SeqCst);
        let stop_task = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_post(&format!("{b}/api/dots/forge/chat"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"message":"run stopped cmd","thread_id":"th-stop"}"#)
            }
        });
        let stop_card = wait_for_pending_harness_card(&base, &mut ready).await;
        let stop_id = stop_card["id"].as_str().unwrap().to_string();
        let t0 = std::time::Instant::now();
        let cancelled = activity::cancel_thread("forge", "th-stop");
        assert!(!cancelled.is_empty());
        let _ = stop_task.await.unwrap();
        assert!(t0.elapsed() < Duration::from_secs(2), "Stop should cancel promptly");
        let after_stop = approvals_exec::get_card(&db, &stop_id).unwrap();
        assert_eq!(after_stop.status, "expired");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn harness_plugins_stdio_allowed_approval_cleanup_and_missing_program() {
        let dir = std::env::temp_dir().join(format!(
            "eva-harness-plug-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        std::fs::create_dir_all(dir.join("native_plugins")).unwrap();
        let script = dir.join("native_plugins").join("demo_mcp.py");
        let pid_file = dir.join("fake-mcp.pid");
        write_fake_stdio_mcp_script(&script, &pid_file);

        // Custom plugin catalog with our local stdio fake plugin + a GitHub entry that needs `node`.
        let catalog_json = fake_plugin_catalog_json(true);
        let catalog = eva_plugins::Catalog::from_json_str(&catalog_json).unwrap();
        let vault = eva_plugins::MemoryVault::new();
        let store = eva_plugins::PluginStore::new(dir.join("plugins"), catalog, vault)
            .with_native_root(&dir);
        let empty = std::collections::BTreeMap::new();
        let demo_acct = store
            .save_account("demo", "Private Demo Label", &empty, &empty, None, &[])
            .unwrap();
        store.set_allowed_tools(&demo_acct.id, &["read_items"]).unwrap();
        let _gh_acct = store
            .save_account("github", "Private GH Label", &empty, &empty, None, &[])
            .unwrap();

        let programs = eva_plugins::FakeProgramLookup::new(&["python"]);
        let loader: Arc<dyn harness_chat::PluginLoader> = Arc::new(
            harness_chat::StorePluginLoader::new(store, Box::new(programs)),
        );

        let long_note = "x".repeat(250);
        let delete_args = json!({
            "plugin": "demo",
            "tool": "delete_item",
            "arguments": { "item_id": "42", "note": long_note }
        })
        .to_string();

        let (mock_url, recorded) = spawn_mock_openai(move |n, _| match n {
            // 0: load both demo (succeeds) and github (fails: Node.js is not installed)
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("c0", "load_tools", r#"{"names":["demo","github"]}"#),
            },
            // 1: call allowed read-only tool (no approval needed)
            1 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call(
                    "c1",
                    "use_plugin_tool",
                    r#"{"plugin":"demo","tool":"read_items","arguments":{}}"#,
                ),
            },
            // 2: call non-allowed tool (asks via item 1)
            2 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("c2", "use_plugin_tool", &delete_args),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["Read items and deleted item 42."]),
            },
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.chat.approval_wait_secs = 15;
        cfg.agents.insert(
            "eva".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: Some(vec!["all".into()]),
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-plug", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        approvals_exec::recover(&db).unwrap();
        let dot = db.get_dot("eva").unwrap().unwrap();

        // Server must NOT be started before the turn calls load_tools.
        assert!(!pid_file.exists(), "plugin server should not start before load_tools");

        let db_turn = db.clone();
        let cfg_turn = cfg.clone();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel_turn = Arc::clone(&cancel);
        let turn_handle = std::thread::spawn(move || {
            harness_chat::run_harness_turn_with_plugins(
                &cfg_turn,
                &db_turn,
                &dot,
                "eva",
                "th-plug",
                "turn-plug-1",
                "local-owner",
                "use demo plugin",
                &router::no_progress,
                &harness_chat::no_delta,
                &cancel_turn,
                Some(loader),
            )
        });

        // Wait for the non-allowed tool approval card, verify title & shortened args, then approve.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        let card = loop {
            if let Ok(cards) = db.list_approvals(20) {
                if let Some(c) = cards
                    .into_iter()
                    .find(|c| c.kind == "harness_tool" && c.status == "pending")
                {
                    break c;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for plugin tool approval card"
            );
            tokio::time::sleep(Duration::from_millis(30)).await;
        };
        assert_eq!(card.title, "Demo Plugin · Private Demo Label: Delete item");
        assert!(card.body.contains("42") && card.body.contains(&"x".repeat(250)), "Details have the whole call: {}", card.body);
        let app = serde_json::from_str::<Value>(&card.action_payload_json).unwrap()["app"].clone();
        assert_eq!(app["values"][0], json!(["Item id", "42"]));
        assert!(app["values"][1][1].as_str().unwrap().ends_with('…'), "a long value is cut: {app}");
        assert_eq!(app["always"], "", "what deletes cannot be allowed for good on a card");

        let who = approvals_exec::Decider {
            actor: "local-owner".into(),
            via: "api".into(),
        };
        approvals_exec::decide(&cfg, &db, &card.id, true, None, &who, None).unwrap();

        let (saved, _) = tokio::task::spawn_blocking(move || turn_handle.join().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.content, "Read items and deleted item 42.");
        // Missing program produced one plain notice and chat continued.
        assert!(
            saved
                .notices
                .iter()
                .any(|n| n.text == "GitHub could not be started: Node.js is not installed"),
            "expected plain GitHub notice: {:?}",
            saved.notices
        );

        // Verify catalogue never leaked account labels, and plugin data was framed as untrusted data.
        let calls = recorded.lock().unwrap();
        let first_sys = calls[0]["messages"][0]["content"].as_str().unwrap();
        assert!(first_sys.contains("demo: Read and manage demo items."));
        assert!(!first_sys.contains("Private Demo Label"));
        assert!(!first_sys.contains("Private GH Label"));
        let all_msgs = calls.last().unwrap().to_string();
        assert!(all_msgs.contains("<plugin_data"));
        assert!(all_msgs.contains("item-1: ok"));
        assert!(all_msgs.contains("deleted-item-42"));

        // Verify the fake stdio MCP server process was shut down and is no longer running.
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!pid_is_alive(pid), "plugin process {pid} was left running after turn end");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn local_plugin_tools_routes_bearer_401_404_get_and_post() {
        let dir = std::env::temp_dir().join(format!(
            "eva-local-plug-routes-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::create_dir_all(dir.join("native_plugins")).unwrap();
        let script = dir.join("native_plugins").join("demo_mcp.py");
        let pid_file = dir.join("fake-mcp.pid");
        write_fake_stdio_mcp_script(&script, &pid_file);

        let catalog_json = fake_plugin_catalog_json(false);
        let catalog = eva_plugins::Catalog::from_json_str(&catalog_json).unwrap();
        let store = eva_plugins::PluginStore::new(
            dir.join("plugins"),
            catalog,
            eva_plugins::MemoryVault::new(),
        )
        .with_native_root(&dir);
        let empty = std::collections::BTreeMap::new();
        let acct = store
            .save_account("demo", "Demo Account", &empty, &empty, None, &[])
            .unwrap();
        let store = Arc::new(store);

        let programs = eva_plugins::FakeProgramLookup::new(&["python"]);
        assert_eq!(local::probe_plugin_tools(&store, &acct.id, &programs).unwrap().tools, Ok(2));
        let groups = store.app(&acct.id).unwrap().report().groups;
        let names = |n: usize| groups[n].tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>();
        assert_eq!((names(0), names(1), names(2)), (vec!["read_items"], vec![], vec!["delete_item"]));

        // Unknown account -> NotFound (404).
        let err_missing = local::probe_plugin_tools(&store, "no-such-acct", &programs);
        assert!(matches!(err_missing, Err(eva_local::LocalError::NotFound(_))));

        // Verify fake MCP server exited after probe.
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!pid_is_alive(pid), "probe left plugin process {pid} running");

        // HTTP bearer auth check: 401 without token, 404 with token for unknown account.
        let mut state = offline_state(&dir);
        state.api_bearer = Some("test-plugin-token".into());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let (get_no_auth, post_no_auth, get_unknown) = tokio::task::spawn_blocking(move || {
            let s1 = match ureq::get(&format!("{base}/api/local/plugins/unknown/tools"))
                .set("Connection", "close")
                .call()
            {
                Err(ureq::Error::Status(code, _)) => code,
                other => panic!("expected 401, got {other:?}"),
            };
            let mut s2 = 0u16;
            for attempt in 0..3 {
                match ureq::post(&format!("{base}/api/local/plugins/unknown/access"))
                    .set("Connection", "close")
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"groups":{"danger":"allow"}}"#)
                {
                    Err(ureq::Error::Status(code, _)) => {
                        s2 = code;
                        break;
                    }
                    Err(ureq::Error::Transport(_)) if attempt < 2 => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    other => panic!("expected 401, got {other:?}"),
                }
            }
            let s3 = match ureq::get(&format!("{base}/api/local/plugins/unknown/tools"))
                .set("Connection", "close")
                .set("Authorization", "Bearer test-plugin-token")
                .call()
            {
                Err(ureq::Error::Status(code, _)) => code,
                other => panic!("expected 404, got {other:?}"),
            };
            (s1, s2, s3)
        })
        .await
        .unwrap();
        assert_eq!(get_no_auth, 401);
        assert_eq!(post_no_auth, 401);
        assert_eq!(get_unknown, 404);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn harness_approval_repeat_cap_timeout_wording_and_disconnected_client() {
        let dir = std::env::temp_dir().join(format!(
            "eva-harness-refusal-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ws = dir.join("demo-repo");
        std::fs::create_dir_all(&ws).unwrap();

        let step_counter = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mode = Arc::new(std::sync::Mutex::new("repeat".to_string()));
        let mode_srv = Arc::clone(&mode);
        let step_srv = Arc::clone(&step_counter);

        let timeout_started = Arc::new(std::sync::OnceLock::new());
        let timeout_clock = Arc::clone(&timeout_started);
        let (mock_url, recorded) = spawn_mock_openai(move |_, _| {
            let m = mode_srv.lock().unwrap().clone();
            let s = step_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if m == "timeout" && s == 0 {
                timeout_clock.set(std::time::Instant::now()).unwrap();
            }
            match (m.as_str(), s) {
                // 1) Repeat same command (with extra whitespace) after a decline
                ("repeat", 0) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_r1",
                        "run_command",
                        r#"{"program":"ls","args":["-la"]}"#,
                    ),
                },
                ("repeat", 1) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_r2",
                        "run_command",
                        r#"{"program":" ls ","args":[" -la "]}"#,
                    ),
                },
                ("repeat", _) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Okay, I will not run ls -la."]),
                },
                // 2) Two declines then a third different step -> refused without asking
                ("cap", 0) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_c1",
                        "run_command",
                        r#"{"program":"ls","args":["-la"]}"#,
                    ),
                },
                ("cap", 1) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call("call_c2", "run_command", r#"{"program":"pwd"}"#),
                },
                ("cap", 2) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call("call_c3", "run_command", r#"{"program":"whoami"}"#),
                },
                ("cap", _) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Answered without running commands."]),
                },
                // 3) Timeout ends waiting for good in that turn
                ("timeout", 0) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_t1",
                        "run_command",
                        r#"{"program":"ls","args":["-la"]}"#,
                    ),
                },
                ("timeout", 1) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call("call_t2", "run_command", r#"{"program":"pwd"}"#),
                },
                ("timeout", _) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Answering after timeout."]),
                },
                // 4) Disconnected SSE client keeps approval_id in /activity and saves notice
                ("disconnect", 0) => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_dc1",
                        "run_command",
                        r#"{"program":"ls","args":["-la"]}"#,
                    ),
                },
                _ => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Finished after reconnect."]),
                },
            }
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.chat.approval_wait_secs = 15;
        cfg.agents.insert(
            "forge".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: Some(Vec::new()),
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-ref", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        approvals_exec::recover(&db).unwrap();
        let mut ready = db.approval_ready.subscribe();
        let state = AppState {
            cfg: Arc::new(cfg.clone()),
            db: db.clone(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        // --- Scenario 1: Same step asked again after decline (with whitespace) ---
        let stream_task = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                let resp = authed_post(&format!("{b}/api/dots/forge/chat/stream"))
                    .set("Content-Type", "application/json")
                    .send_string(
                        r#"{"message":"Run the command: ls -la","thread_id":"th-rep","notices":"separate"}"#,
                    )
                    .unwrap();
                resp.into_string().unwrap()
            }
        });

        let card = wait_for_pending_harness_card(&base, &mut ready).await;
        let card_id = card["id"].as_str().unwrap().to_string();
        tokio::task::spawn_blocking({
            let b = base.clone();
            let id = card_id.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"decline","note":"not now"}"#)
                    .unwrap()
            }
        })
        .await
        .unwrap();

        let sse_body = stream_task.await.unwrap();
        assert!(
            sse_body.contains("You said no — going on without it"),
            "expected plain decline status line in SSE: {sse_body}"
        );
        assert!(
            sse_body.contains("You said no to: ls -la (not now)"),
            "expected plain declined tool phrase in SSE: {sse_body}"
        );
        assert!(
            !sse_body.contains("The user refused to run"),
            "old wording must not appear in SSE: {sse_body}"
        );
        assert!(
            !sse_body.contains("Approval declined — continuing"),
            "old stream status must not appear in SSE: {sse_body}"
        );

        // Only 1 approval record created for the whole turn despite 2 calls to ls -la.
        let all_cards = db.list_approvals(50).unwrap();
        assert_eq!(
            all_cards.len(),
            1,
            "repeat step must be refused at once without a second approval record"
        );

        // Model received the "already said no / do not try again" result on the repeat.
        let rec_str = recorded.lock().unwrap().last().unwrap().to_string();
        assert!(
            rec_str.contains("already said no to this step") && rec_str.contains("Do not try it again"),
            "expected repeat-refusal instruction to model: {rec_str}"
        );

        // Saved thread message holds notice and plain tool summary with no internal tool name.
        let msgs = db.list_messages_for_thread("forge", "th-rep", 20).unwrap();
        let assistant = msgs.iter().rfind(|m| m.sender == "assistant").unwrap();
        assert_eq!(assistant.notices.len(), 1);
        assert_eq!(assistant.notices[0].kind, "approval_declined");
        assert_eq!(
            assistant.notices[0].text,
            "You said no to: ls -la (not now)"
        );
        assert_eq!(assistant.tools_used.len(), 2);
        // The first record carries the daemon's wording; the repeat may be refused by the
        // harness itself before the daemon's gate is consulted, in its own plain wording.
        assert_eq!(assistant.tools_used[0].summary, "You said no to: ls -la (not now)");
        for t in &assistant.tools_used {
            assert!(
                t.summary == "You said no to: ls -la (not now)"
                    || t.summary.contains("you already said no to this"),
                "unexpected summary: {}",
                t.summary
            );
            assert!(!t.summary.contains("run_command"));
        }

        // --- Scenario 2: Different step after two declines -> refused without asking ---
        *mode.lock().unwrap() = "cap".to_string();
        step_counter.store(0, std::sync::atomic::Ordering::SeqCst);
        let cap_task = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_post(&format!("{b}/api/dots/forge/chat"))
                    .set("Content-Type", "application/json")
                    .send_string(
                        r#"{"message":"try three commands","thread_id":"th-cap","notices":"separate"}"#,
                    )
                    .unwrap()
                    .into_json::<Value>()
                    .unwrap()
            }
        });
        // Decline #1 (no note)
        let c1 = wait_for_pending_harness_card(&base, &mut ready).await;
        let c1_id = c1["id"].as_str().unwrap().to_string();
        tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{c1_id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"decline"}"#)
                    .unwrap()
            }
        })
        .await
        .unwrap();
        // Decline #2 (with note)
        let c2 = wait_for_pending_harness_card(&base, &mut ready).await;
        let c2_id = c2["id"].as_str().unwrap().to_string();
        tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{c2_id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"decline","note":"nope"}"#)
                    .unwrap()
            }
        })
        .await
        .unwrap();

        let cap_reply = cap_task.await.unwrap();
        assert_eq!(
            cap_reply["reply"]["content"],
            "Answered without running commands."
        );
        // Only 2 new approval records created (1 from scenario 1 + 2 from scenario 2 = 3 total).
        assert_eq!(db.list_approvals(50).unwrap().len(), 3);
        let cap_msgs = db.list_messages_for_thread("forge", "th-cap", 20).unwrap();
        let cap_asst = cap_msgs.iter().rfind(|m| m.sender == "assistant").unwrap();
        assert_eq!(cap_asst.notices.len(), 2);
        assert_eq!(cap_asst.notices[0].text, "You said no to: ls -la");
        assert_eq!(cap_asst.notices[1].text, "You said no to: pwd (nope)");
        assert_eq!(cap_asst.tools_used.len(), 3);
        assert_eq!(cap_asst.tools_used[0].summary, "You said no to: ls -la");
        assert_eq!(cap_asst.tools_used[1].summary, "You said no to: pwd (nope)");
        // The third step is never asked: either layer may refuse it, each in plain words.
        assert!(
            cap_asst.tools_used[2].summary == "You said no to: whoami"
                || cap_asst.tools_used[2]
                    .summary
                    .contains("not asked, because you said no twice already"),
            "unexpected summary: {}",
            cap_asst.tools_used[2].summary
        );
        for t in &cap_asst.tools_used {
            assert!(!t.summary.contains("run_command"));
        }

        // --- Scenario 3: Timeout ends waiting for good in that turn ---
        let mut cfg_short = cfg.clone();
        cfg_short.chat.approval_wait_secs = 1;
        let state_short = AppState {
            cfg: Arc::new(cfg_short),
            db: db.clone(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener_short = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_short = format!("http://{}", listener_short.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener_short, build_router(state_short))
                .await
                .unwrap()
        });

        *mode.lock().unwrap() = "timeout".to_string();
        step_counter.store(0, std::sync::atomic::Ordering::SeqCst);
        let _to_reply = tokio::task::spawn_blocking({
            let b = base_short.clone();
            move || {
                authed_post(&format!("{b}/api/dots/forge/chat"))
                    .set("Content-Type", "application/json")
                    .send_string(
                        r#"{"message":"run after timeout","thread_id":"th-to","notices":"separate"}"#,
                    )
                    .unwrap()
                    .into_json::<Value>()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        // Exactly one waiter was registered for this turn. A second wait is a bug even
        // when both one-second waits would fit inside the five-second performance bound.
        let timed_out = ready.try_recv().expect("first step never requested approval");
        assert_eq!(db.get_approval(&timed_out).unwrap().unwrap().status, "expired");
        assert!(matches!(ready.try_recv(), Err(tokio::sync::broadcast::error::TryRecvError::Empty)));
        assert_eq!(db.list_approvals(50).unwrap().len(), 4);
        let elapsed = timeout_started.get().expect("model was not called").elapsed();
        assert!(
            elapsed < Duration::from_secs(5),
            "approval timeout and follow-up took {elapsed:?} after model startup"
        );
        let to_msgs = db.list_messages_for_thread("forge", "th-to", 20).unwrap();
        let to_asst = to_msgs.iter().rfind(|m| m.sender == "assistant").unwrap();
        assert_eq!(to_asst.notices.len(), 1);
        assert_eq!(to_asst.notices[0].kind, "approval_expired");
        assert_eq!(to_asst.notices[0].text, "Nobody answered in time: ls -la");
        assert_eq!(to_asst.tools_used.len(), 2);
        assert_eq!(to_asst.tools_used[0].summary, "Nobody answered in time: ls -la");
        assert_eq!(to_asst.tools_used[1].summary, "Nobody answered in time: pwd");

        // --- Scenario 4: Disconnected SSE client still sees approval_id in /activity & notice after ---
        *mode.lock().unwrap() = "disconnect".to_string();
        step_counter.store(0, std::sync::atomic::Ordering::SeqCst);
        let base_dc = base.clone();
        let dc_client = tokio::task::spawn_blocking(move || {
            use std::io::{BufRead, BufReader};
            let resp = authed_post(&format!("{base_dc}/api/dots/forge/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(
                    r#"{"message":"Run ls -la","thread_id":"th-dc","notices":"separate"}"#,
                )
                .unwrap();
            let mut reader = BufReader::new(resp.into_reader());
            // The status frame has the same wording but precedes the database write.
            // Disconnect mid-wait once the recorder publishes the approval snapshot.
            let mut frame = String::new();
            while reader.read_line(&mut frame).unwrap() > 0 {
                if !frame.ends_with("\n\n") {
                    continue;
                }
                for (event, data) in sse_frames(&frame) {
                    if event == "activity" && data["state"] == "approval" {
                        assert_eq!(data["step"], "Waiting for your approval");
                        assert_eq!(data["running"], true);
                        return data;
                    }
                }
                frame.clear();
            }
            panic!("stream ended before the approval activity arrived");
        });
        let streamed = dc_client.await.unwrap();

        // Give the server a brief moment to notice the dropped SSE client, then check /activity.
        tokio::time::sleep(Duration::from_millis(80)).await;
        let dc_card = wait_for_pending_harness_card(&base, &mut ready).await;
        let dc_id = dc_card["id"].as_str().unwrap().to_string();
        assert_eq!(streamed["approval_id"], dc_id);

        let act: Value = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_get(&format!("{b}/api/dots/forge/activity?thread_id=th-dc"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        assert_eq!(act["activity"]["state"], "approval");
        assert_eq!(act["activity"]["running"], true);
        assert_eq!(act["activity"]["approval_id"], dc_id);

        // Returning client declines the approval; turn finishes and stores the notice.
        tokio::task::spawn_blocking({
            let b = base.clone();
            let id = dc_id.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"decline","note":"not now"}"#)
                    .unwrap()
            }
        })
        .await
        .unwrap();

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let dc_msgs = loop {
            let list: Value = tokio::task::spawn_blocking({
                let b = base.clone();
                move || {
                    authed_get(&format!(
                        "{b}/api/dots/forge/messages?thread_id=th-dc&notices=separate"
                    ))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap()
                }
            })
            .await
            .unwrap();
            let arr = list["messages"].as_array().cloned().unwrap_or_default();
            if arr.iter().any(|m| m["sender"] == "assistant") {
                break arr;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for detached turn to finish"
            );
            tokio::time::sleep(Duration::from_millis(40)).await;
        };
        let dc_asst = dc_msgs
            .iter()
            .rfind(|m| m["sender"] == "assistant")
            .unwrap();
        assert_eq!(dc_asst["content"], "Finished after reconnect.");
        let dc_notices = dc_asst["notices"].as_array().unwrap();
        assert_eq!(dc_notices.len(), 1);
        assert_eq!(dc_notices[0]["kind"], "approval_declined");
        assert_eq!(
            dc_notices[0]["text"],
            "You said no to: ls -la (not now)"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn http_json(
        method: &str,
        url: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> (u16, Value) {
        let mut req = ureq::request(method, url);
        if let Some(t) = token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        let res = match body {
            Some(b) => req
                .set("Content-Type", "application/json")
                .send_string(&b.to_string()),
            None => req.call(),
        };
        match res {
            Ok(r) => {
                let code = r.status();
                let val: Value = r.into_json().unwrap_or(Value::Null);
                (code, val)
            }
            Err(ureq::Error::Status(code, r)) => {
                let val: Value = r.into_json().unwrap_or(Value::Null);
                (code, val)
            }
            Err(e) => panic!("{method} {url}: {e}"),
        }
    }

    #[tokio::test]
    async fn custom_routines_http_auth_crud_validation_limits_and_builtin_separation() {
        let dir = std::env::temp_dir().join(format!(
            "eva-cr-http-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut cfg = EvaConfig::default();
        cfg.routines.max_custom = 2;
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        routines::init_schema(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: Some(Arc::from("tok-cr")),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let tok = Some("tok-cr");

            // 401 without bearer token on all custom routine routes.
            assert_eq!(http_json("GET", &format!("{base}/api/routines/custom"), None, None).0, 401);
            assert_eq!(
                http_json(
                    "POST",
                    &format!("{base}/api/routines/custom/draft"),
                    None,
                    Some(json!({"text": "every day at 8 check notes"})),
                )
                .0,
                401
            );
            assert_eq!(
                http_json("POST", &format!("{base}/api/routines/custom"), None, Some(json!({}))).0,
                401
            );
            assert_eq!(
                http_json("PUT", &format!("{base}/api/routines/custom/nope"), None, Some(json!({}))).0,
                401
            );
            assert_eq!(
                http_json("DELETE", &format!("{base}/api/routines/custom/nope"), None, None).0,
                401
            );
            assert_eq!(
                http_json("POST", &format!("{base}/api/routines/custom/nope/run"), None, None).0,
                401
            );
            assert_eq!(
                http_json("POST", &format!("{base}/api/routines/custom/nope/stop"), None, None).0,
                401
            );
            assert_eq!(
                http_json("GET", &format!("{base}/api/routines/custom/nope/runs"), None, None).0,
                401
            );
            assert_eq!(
                http_json("GET", &format!("{base}/api/routines/custom/runs"), None, None).0,
                401
            );

            // Draft: valid sentence, changes nothing in DB.
            let (code, draft) = http_json(
                "POST",
                &format!("{base}/api/routines/custom/draft"),
                tok,
                Some(json!({"text": "each weekday at 7:30 read these three pages and tell me what changed"})),
            );
            assert_eq!(code, 200);
            assert_eq!(draft["understood"], "Weekdays at 07:30");
            assert_eq!(draft["unsure"], false);
            assert_eq!(draft["routine"]["schedule"]["kind"], "weekdays");
            assert_eq!(draft["routine"]["schedule"]["time"], "07:30");
            assert!(draft["routine"].get("id").is_none());

            // Draft: empty text -> 400 with field "text".
            let (code, bad_draft) = http_json(
                "POST",
                &format!("{base}/api/routines/custom/draft"),
                tok,
                Some(json!({"text": "   "})),
            );
            assert_eq!(code, 400);
            assert_eq!(bad_draft["field"], "text");

            // List is still empty after draft.
            let (code, list0) = http_json("GET", &format!("{base}/api/routines/custom"), tok, None);
            assert_eq!(code, 200);
            assert_eq!(list0["limit"], 2);
            assert!(list0["checked_at"].as_str().is_some());
            assert!(list0["timezone"].as_str().is_some());
            assert_eq!(list0["routines"].as_array().unwrap().len(), 0);

            // Validation 400s with { error, field }.
            let (c, e) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({"name": "", "prompt": "hi", "schedule": {"kind": "manual"}})),
            );
            assert_eq!((c, e["field"].as_str()), (400, Some("name")));

            let (c, e) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({"name": "Ok", "prompt": "", "schedule": {"kind": "manual"}})),
            );
            assert_eq!((c, e["field"].as_str()), (400, Some("prompt")));

            let (c, e) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({"name": "Ok", "prompt": "hi", "agent": "ghost", "schedule": {"kind": "manual"}})),
            );
            assert_eq!((c, e["field"].as_str()), (400, Some("agent")));

            let (c, e) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({"name": "Ok", "prompt": "hi", "schedule": {"kind": "every_hours", "hours": 999}})),
            );
            assert_eq!((c, e["field"].as_str()), (400, Some("schedule")));

            let (c, e) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({"name": "Ok", "prompt": "hi", "schedule": {"kind": "daily", "time": "25:99"}})),
            );
            assert_eq!((c, e["field"].as_str()), (400, Some("schedule")));

            let (c, e) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({"name": "Ok", "prompt": "hi", "schedule": {"kind": "manual"}, "plugins": ["missing-acct"]})),
            );
            assert_eq!((c, e["field"].as_str()), (400, Some("plugins")));

            // 404s for unknown id.
            assert_eq!(
                http_json(
                    "PUT",
                    &format!("{base}/api/routines/custom/unknown"),
                    tok,
                    Some(json!({"name": "A", "prompt": "B", "schedule": {"kind": "manual"}})),
                )
                .0,
                404
            );
            assert_eq!(http_json("DELETE", &format!("{base}/api/routines/custom/unknown"), tok, None).0, 404);
            assert_eq!(http_json("POST", &format!("{base}/api/routines/custom/unknown/run"), tok, None).0, 404);
            assert_eq!(http_json("POST", &format!("{base}/api/routines/custom/unknown/stop"), tok, None).0, 404);
            assert_eq!(http_json("GET", &format!("{base}/api/routines/custom/unknown/runs"), tok, None).0, 404);

            // Create 1 (201) and 2 (201), then 3 -> 409 over limit.
            let (c1, r1) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({
                    "name": "Morning news",
                    "prompt": "Summarize today's notes",
                    "schedule": {"kind": "daily", "time": "08:00"}
                })),
            );
            assert_eq!(c1, 201);
            assert_eq!(r1["agent"], "eva");
            assert_eq!(r1["enabled"], true);
            assert!(r1["next_run_at"].as_str().is_some());
            assert!(r1.get("last_run").is_none());
            let id1 = r1["id"].as_str().unwrap().to_string();

            let (c2, r2) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({
                    "name": "Manual check",
                    "prompt": "List workspace files",
                    "schedule": {"kind": "manual"}
                })),
            );
            assert_eq!(c2, 201);
            assert!(r2.get("next_run_at").is_none());

            let (c3, _) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({
                    "name": "Over limit",
                    "prompt": "Hi",
                    "schedule": {"kind": "manual"}
                })),
            );
            assert_eq!(c3, 409);

            // Unified /api/routines includes the 3 built-in routines plus the 2 custom routines, each marked with kind.
            let (cb, unified) = http_json("GET", &format!("{base}/api/routines"), tok, None);
            assert_eq!(cb, 200);
            let unified_rows = unified["routines"].as_array().unwrap();
            assert_eq!(unified_rows.len(), 5);
            assert_eq!(unified_rows.iter().filter(|r| r["kind"] == "builtin").count(), 3);
            assert_eq!(unified_rows.iter().filter(|r| r["kind"] == "custom").count(), 2);

            // Update r1 -> disable it -> next_run_at disappears.
            let (cu, updated) = http_json(
                "PUT",
                &format!("{base}/api/routines/custom/{id1}"),
                tok,
                Some(json!({
                    "name": "Morning news updated",
                    "prompt": "Summarize today's notes",
                    "agent": "scout",
                    "schedule": {"kind": "weekdays", "time": "07:30"},
                    "enabled": false
                })),
            );
            assert_eq!(cu, 200);
            assert_eq!(updated["name"], "Morning news updated");
            assert_eq!(updated["agent"], "scout");
            assert!(updated.get("next_run_at").is_none());

            // An edit that says nothing about on or off keeps a paused routine paused.
            let (cu, kept) = http_json(
                "PUT",
                &format!("{base}/api/routines/custom/{id1}"),
                tok,
                Some(json!({
                    "name": "Morning news",
                    "prompt": "Summarize today's notes",
                    "agent": "scout",
                    "schedule": {"kind": "weekdays", "time": "07:30"}
                })),
            );
            assert_eq!((cu, kept["name"].as_str(), kept["enabled"].as_bool()), (200, Some("Morning news"), Some(false)));

            // Delete r1 -> { "ok": true }.
            let (cd, del) = http_json(
                "DELETE",
                &format!("{base}/api/routines/custom/{id1}"),
                tok,
                None,
            );
            assert_eq!(cd, 200);
            assert_eq!(del["ok"], true);
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn custom_routines_all_runs_feed_http() {
        let dir = std::env::temp_dir().join(format!(
            "eva-cr-feed-http-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let cfg = EvaConfig::default();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        routines::init_schema(&db).unwrap();
        let db_for_test = db.clone();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: Some(Arc::from("tok-feed")),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let tok = Some("tok-feed");

            // Requires bearer token.
            assert_eq!(
                http_json("GET", &format!("{base}/api/routines/custom/runs"), None, None).0,
                401
            );

            // Create two routines via HTTP.
            let (c1, r1) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({
                    "name": "Morning brief check",
                    "prompt": "Check news",
                    "schedule": {"kind": "manual"}
                })),
            );
            assert_eq!(c1, 201);
            let id1 = r1["id"].as_str().unwrap().to_string();

            let (c2, r2) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                tok,
                Some(json!({
                    "name": "Nightly log watch",
                    "prompt": "Check logs",
                    "schedule": {"kind": "manual"}
                })),
            );
            assert_eq!(c2, 201);
            let id2 = r2["id"].as_str().unwrap().to_string();

            // Record 5 interleaved runs directly in SQLite.
            {
                let conn = db_for_test.open_conn().unwrap();
                let entries = [
                    ("feed-r1", id1.as_str(), "Morning brief check", 1i64),
                    ("feed-r2", id2.as_str(), "Nightly log watch", 2i64),
                    ("feed-r3", id1.as_str(), "Morning brief check", 3i64),
                    ("feed-r4", id2.as_str(), "Nightly log watch", 4i64),
                    ("feed-r5", id1.as_str(), "Morning brief check", 5i64),
                ];
                for (run_id, routine_id, routine_name, seq) in entries {
                    conn.execute(
                        "INSERT INTO custom_routine_runs
                         (id, routine_id, routine_name, scheduled_for, slot_key, started_at, finished_at, outcome, summary, thread_id, tools_used_json, refused_json, trigger_json, notified_at, seq)
                         VALUES (?1,?2,?3,NULL,NULL,'2026-12-04T08:00:00Z','2026-12-04T08:00:05Z','done','ok','t-1','[]','[]',NULL,NULL,?4)",
                        rusqlite::params![run_id, routine_id, routine_name, seq],
                    )
                    .unwrap();
                }
            }

            // Delete routine 1 via HTTP; its runs must still appear in the feed with its name.
            assert_eq!(
                http_json("DELETE", &format!("{base}/api/routines/custom/{id1}"), tok, None).0,
                200
            );

            // Default limit (30) returns all 5 newest first, more=false.
            let (code, body) = http_json("GET", &format!("{base}/api/routines/custom/runs"), tok, None);
            assert_eq!(code, 200);
            assert_eq!(body["more"], false);
            let runs = body["runs"].as_array().unwrap();
            assert_eq!(runs.len(), 5);
            assert_eq!(runs[0]["id"], "feed-r5");
            assert_eq!(runs[0]["routine_name"], "Morning brief check");
            assert_eq!(runs[1]["id"], "feed-r4");
            assert_eq!(runs[1]["routine_name"], "Nightly log watch");

            // Pagination with limit=2 and before.
            let (c_p1, p1) = http_json(
                "GET",
                &format!("{base}/api/routines/custom/runs?limit=2"),
                tok,
                None,
            );
            assert_eq!(c_p1, 200);
            assert_eq!(p1["more"], true);
            assert_eq!(p1["runs"].as_array().unwrap().len(), 2);
            assert_eq!(p1["runs"][0]["id"], "feed-r5");
            assert_eq!(p1["runs"][1]["id"], "feed-r4");

            let (c_p2, p2) = http_json(
                "GET",
                &format!("{base}/api/routines/custom/runs?limit=2&before=feed-r4"),
                tok,
                None,
            );
            assert_eq!(c_p2, 200);
            assert_eq!(p2["more"], true);
            assert_eq!(p2["runs"][0]["id"], "feed-r3");
            assert_eq!(p2["runs"][0]["routine_name"], "Morning brief check");
            assert_eq!(p2["runs"][1]["id"], "feed-r2");

            let (c_p3, p3) = http_json(
                "GET",
                &format!("{base}/api/routines/custom/runs?limit=2&before=feed-r2"),
                tok,
                None,
            );
            assert_eq!(c_p3, 200);
            assert_eq!(p3["more"], false);
            assert_eq!(p3["runs"].as_array().unwrap().len(), 1);
            assert_eq!(p3["runs"][0]["id"], "feed-r1");
            assert_eq!(p3["runs"][0]["routine_name"], "Morning brief check");

            // Limit bounds: 0 clamps to 1; 999 clamps to 200.
            let (c_min, b_min) = http_json(
                "GET",
                &format!("{base}/api/routines/custom/runs?limit=0"),
                tok,
                None,
            );
            assert_eq!(c_min, 200);
            assert_eq!(b_min["runs"].as_array().unwrap().len(), 1);
            assert_eq!(b_min["more"], true);

            let (c_max, b_max) = http_json(
                "GET",
                &format!("{base}/api/routines/custom/runs?limit=999"),
                tok,
                None,
            );
            assert_eq!(c_max, 200);
            assert_eq!(b_max["runs"].as_array().unwrap().len(), 5);
            assert_eq!(b_max["more"], false);

            // Present single-routine route stays unchanged ({ "runs": [...] }).
            let (c_one, b_one) = http_json(
                "GET",
                &format!("{base}/api/routines/custom/{id2}/runs"),
                tok,
                None,
            );
            assert_eq!(c_one, 200);
            assert!(b_one.get("more").is_none());
            assert_eq!(b_one["runs"].as_array().unwrap().len(), 2);
            assert!(b_one["runs"][0].get("routine_name").is_none());
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn custom_routine_run_answers_and_is_readable_in_chat_even_in_classic_mode() {
        let dir = std::env::temp_dir().join(format!(
            "eva-cr-run-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(ws.join("hello.txt"), "hello world").unwrap();

        let long_answer = format!("{}END", "A".repeat(320));
        let ans_clone = long_answer.clone();
        let (mock_url, _rec) = spawn_mock_openai(move |n, _| match n {
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("c1", "list_dir", r#"{"path":"."}"#),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&[&ans_clone]),
            },
        })
        .await;

        let mut cfg = EvaConfig::default();
        // Classic mode on! Custom routines must still execute via Eva's harness.
        cfg.chat_engine = config::ChatEngine::Classic;
        cfg.agents.insert(
            "eva".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Classic),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: None,
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-cr", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        routines::init_schema(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let expected = long_answer.clone();
        tokio::task::spawn_blocking(move || {
            let (c, r) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                Some(TEST_BEARER),
                Some(json!({
                    "name": "List workspace",
                    "prompt": "List files and summarize.",
                    "schedule": {"kind": "manual"}
                })),
            );
            assert_eq!(c, 201);
            let id = r["id"].as_str().unwrap().to_string();

            let (c_run, started) = http_json(
                "POST",
                &format!("{base}/api/routines/custom/{id}/run"),
                Some(TEST_BEARER),
                None,
            );
            assert_eq!(c_run, 202);
            assert!(started["run"].get("scheduled_for").is_none());
            let thread_id = started["run"]["thread_id"].as_str().unwrap().to_string();

            // Wait for run to complete.
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let done_run = loop {
                let (c, list) = http_json(
                    "GET",
                    &format!("{base}/api/routines/custom/{id}/runs?limit=20"),
                    Some(TEST_BEARER),
                    None,
                );
                assert_eq!(c, 200);
                let run = &list["runs"][0];
                if run["outcome"] != "running" {
                    break run.clone();
                }
                assert!(std::time::Instant::now() < deadline, "routine run timed out");
                std::thread::sleep(Duration::from_millis(25));
            };

            assert_eq!(done_run["outcome"], "done");
            assert_eq!(done_run["summary"].as_str().unwrap().chars().count(), 300);
            assert!(done_run["finished_at"].as_str().is_some());
            assert!(done_run["refused"].as_array().unwrap().is_empty());
            let tools = done_run["tools_used"].as_array().unwrap();
            assert!(tools.iter().any(|t| t["name"] == "list_dir" && t["failed"] == false));

            // Readable through the standard messages route in Chat.
            let (cm, msgs) = http_json(
                "GET",
                &format!("{base}/api/dots/eva/messages?thread_id={thread_id}"),
                Some(TEST_BEARER),
                None,
            );
            assert_eq!(cm, 200);
            let arr = msgs["messages"].as_array().unwrap();
            let asst = arr.iter().rfind(|m| m["sender"] == "assistant").unwrap();
            assert_eq!(asst["content"], expected);
            assert!(asst["tools_used"].as_array().unwrap().iter().any(|t| t["name"] == "list_dir"));
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn custom_routine_refuses_command_without_approval_and_still_answers() {
        let dir = std::env::temp_dir().join(format!(
            "eva-cr-refuse-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let (mock_url, rec) = spawn_mock_openai(move |n, _| match n {
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call(
                    "c1",
                    "run_command",
                    r#"{"program":"echo","args":["hi"]}"#,
                ),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["Continued without running the command."]),
            },
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.agents.insert(
            "forge".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: None,
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-ref", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        routines::init_schema(&db).unwrap();
        let cfg = Arc::new(cfg);

        let clock = custom_routines::SystemLocalClock;
        let view = custom_routines::create_routine(
            &db,
            custom_routines::ValidatedRoutine {
                name: "Try command".into(),
                prompt: "Run echo hi".into(),
                agent: "forge".into(),
                schedule: custom_routines::RoutineSchedule {
                    kind: custom_routines::ScheduleKind::Manual,
                    time: None,
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        let rec_routine = custom_routines::get_record(&db, &view.id).unwrap().unwrap();
        let done = match custom_routines::start_custom(&cfg, &db, &rec_routine, None, None, &clock, None).unwrap() {
            custom_routines::StartCustomResult::Started { done, .. } => done,
            _ => panic!("expected started"),
        };
        let fin = tokio::task::spawn_blocking(move || done.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();

        assert_eq!(fin.outcome, "failed");
        assert_eq!(
            fin.summary,
            "Could not do this unattended: it needs to run a command (echo hi). Continued without running the command."
        );
        assert_eq!(fin.refused.len(), 1, "expected 1 refused step: {:?}", fin.refused);
        assert!(fin.refused[0].contains("echo hi"), "{:?}", fin.refused);
        assert!(
            db.list_approvals(50).unwrap().is_empty(),
            "no approval card may be created for an unattended routine"
        );

        // Verify the instructions sent to the stand-in model include both routine-run sentences.
        let calls = rec.lock().unwrap();
        assert!(!calls.is_empty(), "expected at least one model call");
        let told = calls[1]["messages"].to_string();
        assert!(told.contains("Nobody answered in time") && !told.contains("user refused"), "nobody was there to say no: {told}");
        let sys_content = calls[0]["messages"]
            .as_array()
            .and_then(|msgs| {
                msgs.iter()
                    .find(|m| m["role"].as_str() == Some("system"))
                    .and_then(|m| m["content"].as_str())
            })
            .expect("expected system message in routine model request");
        assert!(
            sys_content.contains(harness_chat::ROUTINE_SCHEDULE_INSTRUCTION),
            "system prompt missing schedule instruction: {sys_content}"
        );
        assert!(
            sys_content.contains(harness_chat::ROUTINE_UNATTENDED_ANSWER_INSTRUCTION),
            "system prompt missing unattended direct-answer instruction: {sys_content}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn custom_routine_missing_folder_tool_error_ends_failed_with_reason() {
        let dir = std::env::temp_dir().join(format!(
            "eva-cr-missing-folder-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let (mock_url, _) = spawn_mock_openai(move |n, _| match n {
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("c1", "list_dir", r#"{"path":"~/notes"}"#),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["All done, nothing pending on your todo list."]),
            },
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.agents.insert(
            "eva".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: None,
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-nf", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        routines::init_schema(&db).unwrap();
        let cfg = Arc::new(cfg);

        let clock = custom_routines::SystemLocalClock;
        let view = custom_routines::create_routine(
            &db,
            custom_routines::ValidatedRoutine {
                name: "Todo list".into(),
                prompt: "Tell me what is on my todo list in ~/notes".into(),
                agent: "eva".into(),
                schedule: custom_routines::RoutineSchedule {
                    kind: custom_routines::ScheduleKind::Manual,
                    time: None,
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        let rec_routine = custom_routines::get_record(&db, &view.id).unwrap().unwrap();
        let done = match custom_routines::start_custom(&cfg, &db, &rec_routine, None, None, &clock, None).unwrap() {
            custom_routines::StartCustomResult::Started { done, .. } => done,
            _ => panic!("expected started"),
        };
        let fin = tokio::task::spawn_blocking(move || done.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();

        assert_eq!(fin.outcome, "failed");
        assert!(
            fin.tools_used.len() == 1 && fin.tools_used[0].name == "list_dir" && fin.tools_used[0].failed,
            "expected recorded failed tool call: {:?}",
            fin.tools_used
        );
        assert!(
            fin.summary.starts_with("Could not list"),
            "expected recorded tool failure reason first, got: {}",
            fin.summary
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn scheduled_run_tries_again_and_sees_its_previous_answer() {
        let dir = tempfile::tempdir().unwrap();
        // The first scheduled run meets a broken model once. The second run works at once.
        let (url, rec) = spawn_mock_openai(move |n, _| match n {
            0 => MockReply::Immediate {
                status: 400,
                content_type: "application/json",
                body: r#"{"error":{"message":"model is loading"}}"#.into(),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["Three new issues."]),
            },
        })
        .await;
        let mut cfg = EvaConfig::default();
        cfg.routines.retry_after_secs = 1;
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &url, "m-ref", false)];
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        routines::init_schema(&db).unwrap();
        let cfg = Arc::new(cfg);
        let clock = custom_routines::SystemLocalClock;
        let view = custom_routines::create_routine(
            &db,
            custom_routines::ValidatedRoutine {
                name: "Issues".into(),
                prompt: "List new issues".into(),
                agent: "eva".into(),
                schedule: custom_routines::RoutineSchedule {
                    kind: custom_routines::ScheduleKind::Daily,
                    time: Some("08:00".into()),
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        let rec_routine = custom_routines::get_record(&db, &view.id).unwrap().unwrap();
        for _ in 0..2 {
            let slot = Some("2026-12-21T08:00:00+00:00".to_string());
            let done = match custom_routines::start_custom(&cfg, &db, &rec_routine, slot, None, &clock, None).unwrap() {
                custom_routines::StartCustomResult::Started { done, .. } => done,
                _ => panic!("expected started"),
            };
            let fin = tokio::task::spawn_blocking(move || done.recv_timeout(Duration::from_secs(15)).unwrap())
                .await
                .unwrap();
            assert_eq!((fin.outcome.as_str(), fin.summary.as_str()), ("done", "Three new issues."));
            while custom_routines::is_running(&view.id) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        let calls = rec.lock().unwrap();
        assert_eq!(calls.len(), 3);
        let system = |i: usize| calls[i]["messages"][0]["content"].as_str().unwrap().to_owned();
        assert!(!system(1).contains("<previous_answer>"));
        assert!(system(1).contains("Today is "));
        assert!(system(2).contains("<previous_answer>\nThree new issues.\n</previous_answer>"));
        let tools = calls[1]["tools"].to_string();
        assert!(!tools.contains("\"remember\""), "a routine must not change lasting memory");
    }

    #[tokio::test]
    async fn custom_routine_step_limit_time_limit_stop_and_no_piling_up() {
        let dir = std::env::temp_dir().join(format!(
            "eva-cr-limits-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        // 1. Step limit test (max_steps = 2; model always calls list_dir).
        let (loop_url, _) = spawn_mock_openai(move |n, _| MockReply::Immediate {
            status: 200,
            content_type: "text/event-stream",
            body: openai_sse_tool_call(&format!("c{n}"), "list_dir", r#"{"path":"."}"#),
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.routines.max_steps = 2;
        cfg.agents.insert(
            "eva".into(),
            config::AgentConfig {
                chat_engine: None,
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: None,
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &loop_url, "m-step", false)];
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        routines::init_schema(&db).unwrap();
        let cfg = Arc::new(cfg);
        let clock = custom_routines::SystemLocalClock;
        let v_step = custom_routines::create_routine(
            &db,
            custom_routines::ValidatedRoutine {
                name: "Step limit".into(),
                prompt: "Loop".into(),
                agent: "eva".into(),
                schedule: custom_routines::RoutineSchedule {
                    kind: custom_routines::ScheduleKind::Manual,
                    time: None,
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        let rec = custom_routines::get_record(&db, &v_step.id).unwrap().unwrap();
        let done = match custom_routines::start_custom(&cfg, &db, &rec, None, None, &clock, None).unwrap() {
            custom_routines::StartCustomResult::Started { done, .. } => done,
            _ => panic!("expected started"),
        };
        let fin = tokio::task::spawn_blocking(move || done.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();
        assert_eq!(fin.outcome, "failed");
        assert!(fin.summary.contains("2-step limit"), "{}", fin.summary);

        // 2. No piling up + Stop + Time limit with a slow mock server.
        let (slow_url, _) = spawn_mock_openai(move |_, _| MockReply::SlowSse {
            chunks: vec![
                "data: {\"choices\":[{\"delta\":{\"content\":\"slow \"}}]}\n\n".into(),
                "data: {\"choices\":[{\"delta\":{\"content\":\"slow \"}}]}\n\n".into(),
                "data: {\"choices\":[{\"delta\":{\"content\":\"slow \"}}]}\n\n".into(),
                "data: {\"choices\":[{\"delta\":{\"content\":\"slow \"}}]}\n\n".into(),
                "data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\n".into(),
                "data: [DONE]\n\n".into(),
            ],
            delay: Duration::from_millis(500),
        })
        .await;

        let mut cfg_slow = EvaConfig::default();
        cfg_slow.routines.run_timeout_secs = 10;
        cfg_slow.agents.insert(
            "eva".into(),
            config::AgentConfig {
                chat_engine: None,
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: None,
            },
        );
        cfg_slow.lanes = vec![make_openai_lane("local", "Loopback", &slow_url, "m-slow", false)];
        let cfg_slow = Arc::new(cfg_slow);

        let v_slow = custom_routines::create_routine(
            &db,
            custom_routines::ValidatedRoutine {
                name: "Slow routine".into(),
                prompt: "Wait".into(),
                agent: "eva".into(),
                schedule: custom_routines::RoutineSchedule {
                    kind: custom_routines::ScheduleKind::Manual,
                    time: None,
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        let rec_slow = custom_routines::get_record(&db, &v_slow.id).unwrap().unwrap();

        let done_slow = match custom_routines::start_custom(&cfg_slow, &db, &rec_slow, None, None, &clock, None).unwrap() {
            custom_routines::StartCustomResult::Started { done, .. } => done,
            _ => panic!("expected started"),
        };
        // Manual overlap -> AlreadyRunning.
        assert!(matches!(
            custom_routines::start_custom(&cfg_slow, &db, &rec_slow, None, None, &clock, None).unwrap(),
            custom_routines::StartCustomResult::AlreadyRunning
        ));
        // Scheduled overlap -> Skipped (recorded in DB).
        match custom_routines::start_custom(
            &cfg_slow,
            &db,
            &rec_slow,
            Some("2026-12-04T08:00:00+00:00".into()),
            Some("2026-12-04-08:00".into()),
            &clock,
            None,
        )
        .unwrap()
        {
            custom_routines::StartCustomResult::Skipped(sk) => {
                assert_eq!(sk.outcome, "skipped");
            }
            _ => panic!("expected skipped"),
        }
        // Stop cancels it -> outcome == "stopped".
        assert!(custom_routines::stop_custom(&rec_slow.id));
        let fin_stopped = tokio::task::spawn_blocking(move || done_slow.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();
        assert_eq!(fin_stopped.outcome, "stopped");

        // 3. Time limit (run_timeout_secs = 1 against 3s slow mock).
        let mut cfg_to = (*cfg_slow).clone();
        cfg_to.routines.run_timeout_secs = 1;
        let cfg_to = Arc::new(cfg_to);
        let v_to = custom_routines::create_routine(
            &db,
            custom_routines::ValidatedRoutine {
                name: "Timeout routine".into(),
                prompt: "Wait".into(),
                agent: "eva".into(),
                schedule: custom_routines::RoutineSchedule {
                    kind: custom_routines::ScheduleKind::Manual,
                    time: None,
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        let rec_to = custom_routines::get_record(&db, &v_to.id).unwrap().unwrap();
        let done_to = match custom_routines::start_custom(&cfg_to, &db, &rec_to, None, None, &clock, None).unwrap() {
            custom_routines::StartCustomResult::Started { done, .. } => done,
            _ => panic!("expected started"),
        };
        let fin_to = tokio::task::spawn_blocking(move || done_to.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();
        assert_eq!(fin_to.outcome, "failed");
        assert!(fin_to.summary.contains("took longer"), "{}", fin_to.summary);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn custom_routine_plugins_allowed_vs_refused() {
        let dir = std::env::temp_dir().join(format!(
            "eva-cr-plug-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::create_dir_all(dir.join("native_plugins")).unwrap();
        let script = dir.join("native_plugins").join("demo_mcp.py");
        let pid_file = dir.join("fake-mcp.pid");
        write_fake_stdio_mcp_script(&script, &pid_file);

        let catalog_json = fake_plugin_catalog_json(true);
        let catalog = eva_plugins::Catalog::from_json_str(&catalog_json).unwrap();
        let store = eva_plugins::PluginStore::new(
            dir.join("plugins"),
            catalog,
            eva_plugins::MemoryVault::new(),
        )
        .with_native_root(&dir);
        let empty = std::collections::BTreeMap::new();
        let demo_acct = store
            .save_account("demo", "Demo Account", &empty, &empty, None, &[])
            .unwrap();
        // Only `read_items` is allowed without asking; `delete_item` is not.
        store.set_allowed_tools(&demo_acct.id, &["read_items"]).unwrap();

        let programs = eva_plugins::FakeProgramLookup::new(&["python"]);
        let loader: Arc<dyn harness_chat::PluginLoader> = Arc::new(
            harness_chat::StorePluginLoader::new(store, Box::new(programs)),
        );

        let (mock_url, _) = spawn_mock_openai(move |n, _| match n {
            0 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call("c0", "load_tools", r#"{"names":["demo"]}"#),
            },
            1 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call(
                    "c1",
                    "use_plugin_tool",
                    r#"{"plugin":"demo","tool":"read_items","arguments":{}}"#,
                ),
            },
            2 => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_tool_call(
                    "c2",
                    "use_plugin_tool",
                    r#"{"plugin":"demo","tool":"delete_item","arguments":{"item_id":"42"}}"#,
                ),
            },
            _ => MockReply::Immediate {
                status: 200,
                content_type: "text/event-stream",
                body: openai_sse_text(&["Read items; skipped deleting item 42."]),
            },
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.agents.insert(
            "eva".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: None,
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-plug-cr", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        routines::init_schema(&db).unwrap();
        let cfg = Arc::new(cfg);
        let clock = custom_routines::SystemLocalClock;

        let view = custom_routines::create_routine(
            &db,
            custom_routines::ValidatedRoutine {
                name: "Plugin check".into(),
                prompt: "Read items and try deleting one".into(),
                agent: "eva".into(),
                schedule: custom_routines::RoutineSchedule {
                    kind: custom_routines::ScheduleKind::Manual,
                    time: None,
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: vec![demo_acct.id.clone()],
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        let rec = custom_routines::get_record(&db, &view.id).unwrap().unwrap();
        let done = match custom_routines::start_custom(
            &cfg,
            &db,
            &rec,
            None,
            None,
            &clock,
            Some(Arc::clone(&loader)),
        )
        .unwrap()
        {
            custom_routines::StartCustomResult::Started { done, .. } => done,
            _ => panic!("expected started"),
        };
        let fin = tokio::task::spawn_blocking(move || done.recv_timeout(Duration::from_secs(10)).unwrap())
            .await
            .unwrap();

        assert_eq!(fin.outcome, "done");
        assert_eq!(fin.summary, "Read items; skipped deleting item 42.");
        // Allowed tool succeeded, disallowed tool failed & was listed in refused.
        assert!(
            fin.tools_used
                .iter()
                .any(|t| t.name == "use_plugin_tool" && !t.failed),
            "expected allowed plugin tool to succeed: {:?}",
            fin.tools_used
        );
        assert!(
            fin.tools_used
                .iter()
                .any(|t| t.name == "use_plugin_tool" && t.failed),
            "expected disallowed plugin tool to fail: {:?}",
            fin.tools_used
        );
        assert_eq!(fin.refused.len(), 1, "expected 1 refused plugin tool: {:?}", fin.refused);
        assert!(fin.refused[0].contains("Delete item") || fin.refused[0].contains("delete_item"), "{:?}", fin.refused);
        assert!(
            db.list_approvals(50).unwrap().is_empty(),
            "no approval card may be created for an unattended plugin refusal"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn custom_routine_after_run_http_model_prompt_and_overlap_skip() {
        struct MemRunSource(std::sync::Mutex<Vec<custom_routines::FinishedWorkbenchRun>>);
        impl custom_routines::RunListSource for MemRunSource {
            fn finished_runs(&self, _cfg: &EvaConfig) -> Option<Vec<custom_routines::FinishedWorkbenchRun>> {
                Some(self.0.lock().unwrap().clone())
            }
        }

        let dir = std::env::temp_dir().join(format!(
            "eva-cr-after-run-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ws = dir.join("ws");
        std::fs::create_dir_all(&ws).unwrap();

        let (mock_url, rec) = spawn_mock_openai(move |_, _| MockReply::Immediate {
            status: 200,
            content_type: "text/event-stream",
            body: openai_sse_text(&["Checked the failed run."]),
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.agents.insert(
            "eva".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: None,
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-after", false)];
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        routines::init_schema(&db).unwrap();
        let cfg = Arc::new(cfg);

        // 1. HTTP route checks: draft, create with bad `when` -> 400 (field: schedule.when), create & update valid.
        let state = AppState {
            cfg: Arc::clone(&cfg),
            db: db.clone(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: true,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let routine_id = tokio::task::spawn_blocking(move || {
            let (st, draft_body) = http_json(
                "POST",
                &format!("{base}/api/routines/custom/draft"),
                Some(TEST_BEARER),
                Some(json!({ "text": "when a run fails, read its report and tell me what went wrong" })),
            );
            assert_eq!(st, 200);
            assert_eq!(draft_body["routine"]["schedule"], json!({ "kind": "after_run", "when": "failed" }));
            assert_eq!(draft_body["understood"], "After a Work run fails");
            assert_eq!(draft_body["unsure"], false);
            assert_eq!(draft_body["routine"]["prompt"], "Read its report and tell me what went wrong");

            let (st_bad, bad_body) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                Some(TEST_BEARER),
                Some(json!({
                    "name": "Bad when",
                    "prompt": "Read its report",
                    "schedule": { "kind": "after_run", "when": "sometimes" }
                })),
            );
            assert_eq!(st_bad, 400);
            assert_eq!(bad_body["field"], "schedule.when");

            let (st_ok, created) = http_json(
                "POST",
                &format!("{base}/api/routines/custom"),
                Some(TEST_BEARER),
                Some(json!({
                    "name": "Failure triage",
                    "prompt": "Read its report and tell me what went wrong.",
                    "schedule": { "kind": "after_run", "when": "failed" }
                })),
            );
            assert_eq!(st_ok, 201);
            assert_eq!(created["schedule"], json!({ "kind": "after_run", "when": "failed" }));
            assert!(created.get("next_run_at").is_none());
            let routine_id = created["id"].as_str().unwrap().to_string();

            // PUT with bad `when` also returns 400 with field `schedule.when`.
            let (st_put_bad, put_bad) = http_json(
                "PUT",
                &format!("{base}/api/routines/custom/{routine_id}"),
                Some(TEST_BEARER),
                Some(json!({
                    "name": "Failure triage",
                    "prompt": "Read its report and tell me what went wrong.",
                    "schedule": { "kind": "after_run", "when": "nope" }
                })),
            );
            assert_eq!(st_put_bad, 400);
            assert_eq!(put_bad["field"], "schedule.when");
            routine_id
        })
        .await
        .unwrap();

        // 2. Trigger via RunWatcher and inspect what the stand-in model is told.
        let clock = custom_routines::SystemLocalClock;
        let source = MemRunSource(std::sync::Mutex::new(Vec::new()));
        let mut watcher = custom_routines::RunWatcher::new();
        watcher.seed(&cfg, &source);

        source.0.lock().unwrap().push(custom_routines::FinishedWorkbenchRun {
            run_id: "run-20261204-081500-ab12".into(),
            outcome: "failed".into(),
            ended_label: "Failed".into(),
            task: "Fix flaky login test".into(),
            repo: Some("demo-repo".into()),
            duration_secs: Some(245),
        });
        let rxs = custom_routines::tick_after_run(&cfg, &db, &mut watcher, &source, &clock, None);
        assert_eq!(rxs.len(), 1);
        let fin = tokio::task::spawn_blocking(move || {
            rxs.into_iter().next().unwrap().recv_timeout(Duration::from_secs(5)).unwrap()
        })
        .await
        .unwrap();
        assert_eq!(fin.outcome, "done");
        assert!(fin.scheduled_for.is_none());
        assert_eq!(
            fin.trigger,
            Some(custom_routines::RoutineRunTrigger::run("run-20261204-081500-ab12", "failed"))
        );

        let calls = rec.lock().unwrap();
        assert!(!calls.is_empty());
        let msgs = calls[0]["messages"].as_array().unwrap();
        let sys_content = msgs
            .iter()
            .find(|m| m["role"].as_str() == Some("system"))
            .and_then(|m| m["content"].as_str())
            .unwrap();
        assert!(sys_content.contains(harness_chat::ROUTINE_SCHEDULE_INSTRUCTION));
        assert!(sys_content.contains(harness_chat::ROUTINE_UNATTENDED_ANSWER_INSTRUCTION));

        let user_content = msgs
            .iter()
            .find(|m| m["role"].as_str() == Some("user"))
            .and_then(|m| m["content"].as_str())
            .unwrap();
        assert_eq!(
            user_content,
            "Task: Fix flaky login test\nRepository: demo-repo\nEnded: Failed\nDuration: 4 min\n\nRead its report and tell me what went wrong."
        );
        drop(calls);

        // 3. Overlap while running: slow stand-in model keeps run 1 active while run 2 finishes.
        let (slow_url, _) = spawn_mock_openai(move |_, _| MockReply::SlowSse {
            chunks: vec![
                "data: {\"choices\":[{\"delta\":{\"content\":\"still working \"}}]}\n\n".into(),
                "data: {\"choices\":[{\"delta\":{\"content\":\"still working \"}}]}\n\n".into(),
                "data: {\"choices\":[{\"delta\":{\"content\":\"done\"}}]}\n\n".into(),
                "data: [DONE]\n\n".into(),
            ],
            delay: Duration::from_millis(400),
        })
        .await;
        let mut cfg_slow = (*cfg).clone();
        cfg_slow.lanes = vec![make_openai_lane("local", "Loopback", &slow_url, "m-slow-after", false)];
        let cfg_slow = Arc::new(cfg_slow);

        source.0.lock().unwrap().push(custom_routines::FinishedWorkbenchRun {
            run_id: "run-20261204-082000-cc01".into(),
            outcome: "failed".into(),
            ended_label: "Failed".into(),
            task: "First failing run".into(),
            repo: Some("demo-repo".into()),
            duration_secs: Some(60),
        });
        let rxs_slow = custom_routines::tick_after_run(&cfg_slow, &db, &mut watcher, &source, &clock, None);
        assert_eq!(rxs_slow.len(), 1);

        // While first is running, a second Workbench run finishes -> recorded as skipped.
        source.0.lock().unwrap().push(custom_routines::FinishedWorkbenchRun {
            run_id: "run-20261204-082001-cc02".into(),
            outcome: "failed".into(),
            ended_label: "Blocked".into(),
            task: "Second failing run".into(),
            repo: Some("demo-repo".into()),
            duration_secs: Some(30),
        });
        let rxs_overlap = custom_routines::tick_after_run(&cfg_slow, &db, &mut watcher, &source, &clock, None);
        assert!(rxs_overlap.is_empty(), "overlapping run should be skipped, not started");

        // Wait for the slow run to finish so no background thread outlives the temp dir.
        let _ = tokio::task::spawn_blocking(move || {
            rxs_slow.into_iter().next().unwrap().recv_timeout(Duration::from_secs(5)).unwrap()
        })
        .await
        .unwrap();

        let runs = custom_routines::list_runs(&db, &routine_id, 10);
        let skipped = runs
            .iter()
            .find(|r| r.trigger.as_ref().is_some_and(|t| t.run_id == "run-20261204-082001-cc02"))
            .expect("expected skipped run record for overlapping trigger");
        assert_eq!(skipped.outcome, "skipped");
        assert!(skipped.scheduled_for.is_none());
        assert_eq!(
            skipped.summary,
            "Skipped because the previous run was still running."
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn chat_stream_filter_holds_back_thinking_with_split_closing_tag() {
        let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
        let feed = chat_live::Feed::new(tx, "eva", "");
        let filter = std::cell::RefCell::new(eva_router::ThinkingStreamFilter::new());
        let pieces = [
            "First I should ",
            "check the facts.\n",
            "The answer is Paris.\n",
            "Double-checking...\n",
            "</thi",
            "nk>\n\n",
            "Paris is the capital ",
            "of France.",
        ];
        for (idx, piece) in pieces.iter().enumerate() {
            emit_filtered_delta(&filter, &feed, piece);
            if idx <= 5 {
                assert!(
                    rx.try_recv().is_err(),
                    "piece {idx} ({piece:?}) must not emit before closing tag completes"
                );
            }
        }
        flush_filtered_delta(filter, &feed);
        drop(feed);

        let mut emitted = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            let rendered = format!("{ev:?}");
            emitted.push(rendered);
        }
        assert_eq!(emitted.len(), 2, "expected two answer delta events, got: {emitted:?}");
        assert!(emitted[0].contains("Paris is the capital "), "{:?}", emitted[0]);
        assert!(emitted[1].contains("of France."), "{:?}", emitted[1]);
        assert!(!emitted.iter().any(|s| s.contains("check the facts") || s.contains("Double-checking") || s.contains("</think>")));
    }

    #[test]
    fn chat_stream_shows_plain_text_at_once_until_a_lone_closing_tag_was_seen() {
        let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
        let feed = chat_live::Feed::new(tx, "eva", "");
        let filter = std::cell::RefCell::new(eva_router::ThinkingStreamFilter::showing_at_once());
        emit_filtered_delta(&filter, &feed, "Paris is the capital ");
        let first = rx.try_recv().expect("plain text is sent as it arrives");
        assert!(format!("{first:?}").contains("Paris is the capital "));
        assert!(eva_router::has_lone_closing_tag("thinking\n</think>\nParis."));
        assert!(!eva_router::has_lone_closing_tag("Paris is the capital of France."));
    }

    #[test]
    fn startup_line_uses_product_name_and_crate_version() {
        let line = startup_line("127.0.0.1:4310", false, false, false);
        assert_eq!(
            line,
            format!(
                "Eva v{VERSION} listening on http://127.0.0.1:4310 (Telegram: false, CF Access enforced: false, API bearer enforced: false)"
            )
        );
        assert!(!line.contains("Eva Runtime"));
    }

    pub(super) async fn spawn_scripted_openai_server<F>(handler: F) -> (String, Arc<std::sync::Mutex<Vec<Value>>>)
    where
        F: Fn(&str, usize, Option<&Value>) -> (StatusCode, &'static str, String) + Send + Sync + 'static,
    {
        let recorded: Arc<std::sync::Mutex<Vec<Value>>> = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded_bg = Arc::clone(&recorded);
        let chat_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let handler = Arc::new(handler);
        let h_chat = Arc::clone(&handler);
        let h_health = Arc::clone(&handler);

        let app = Router::new()
            .route(
                "/v1/chat/completions",
                post(move |Json(body): Json<Value>| {
                    let recorded_bg = Arc::clone(&recorded_bg);
                    let chat_calls = Arc::clone(&chat_calls);
                    let h_chat = Arc::clone(&h_chat);
                    async move {
                        recorded_bg.lock().unwrap().push(body.clone());
                        let idx = chat_calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        let (status, ct, payload) = h_chat("/v1/chat/completions", idx, Some(&body));
                        (status, [("content-type", ct)], payload)
                    }
                }),
            )
            .route(
                "/health",
                get(move || {
                    let h_health = Arc::clone(&h_health);
                    async move {
                        let (status, ct, payload) = h_health("/health", 0, None);
                        (status, [("content-type", ct)], payload)
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, recorded)
    }

    #[tokio::test]
    async fn empty_answer_harness_path_reply_stream_notice_and_log_without_message_or_secret() {
        // 1) Thinking length limit -> 1 extra ask, still empty -> fallback sentence + notice + log line.
        let (mock_url, calls) = spawn_scripted_openai_server(|path, _, _| {
            if path == "/health" {
                return (StatusCode::OK, "application/json", r#"{"status":"ok"}"#.into());
            }
            let sse = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"deep thought\"},\"finish_reason\":null}]}\n\n\
                       data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":64,\"total_tokens\":76}}\n\n\
                       data: [DONE]\n\n";
            (StatusCode::OK, "text/event-stream", sse.into())
        })
        .await;

        let dir = std::env::temp_dir().join(format!("eva-empty-harness-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.web.enabled = false;
        let mut lane = make_openai_lane("local", "Loopback 9B", &format!("{mock_url}/v1"), "local-9b", false);
        lane.api_key = "sk-test-secret-token".into();
        cfg.lanes = vec![lane];
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let base_chat = base.clone();
        let (chat_json, logs_chat) = tokio::task::spawn_blocking(move || {
            router::with_captured_empty_answer_logs(|| {
                let body = authed_post(&format!("{base_chat}/api/dots/eva/chat"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"message":"secret-user-prompt-xyz","thread_id":"th-len-1","notices":"separate"}"#)
                    .unwrap()
                    .into_string()
                    .unwrap();
                serde_json::from_str::<Value>(&body).unwrap()
            })
        })
        .await
        .unwrap();

        assert_eq!(chat_json["reply"]["content"], router::EMPTY_ANSWER_FALLBACK_TEXT);
        assert!(
            chat_json["notices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["text"] == "the model used its whole answer length on thinking"),
            "expected thinking-length notice: {chat_json}"
        );
        assert_eq!(calls.lock().unwrap().len(), 3, "one more try with the tools and one without");
        assert_eq!(calls.lock().unwrap()[1]["chat_template_kwargs"]["enable_thinking"], json!(false));
        assert_eq!(logs_chat.len(), 1, "expected one daemon log line: {logs_chat:?}");
        let log = &logs_chat[0];
        assert!(log.contains("agent=eva"), "{log}");
        assert!(log.contains("lane=local"), "{log}");
        assert!(log.contains("cause=thinking_length_limit"), "{log}");
        assert!(log.contains("duration_ms="), "{log}");
        assert!(log.contains("prompt_tokens=12"), "{log}");
        assert!(log.contains("completion_tokens=64"), "{log}");
        assert!(log.contains("total_tokens=76"), "{log}");
        assert!(!log.contains("secret-user-prompt-xyz"), "log must not contain user message: {log}");
        assert!(!log.contains("sk-test-secret-token"), "log must not contain secrets: {log}");

        // Stream route: last event carries the plain sentence and the notice.
        let base_stream = base.clone();
        let (raw_sse, logs_stream) = tokio::task::spawn_blocking(move || {
            router::with_captured_empty_answer_logs(|| {
                authed_post(&format!("{base_stream}/api/dots/eva/chat/stream"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"message":"Say hello in five words.","thread_id":"th-len-2","notices":"separate"}"#)
                    .unwrap()
                    .into_string()
                    .unwrap()
            })
        })
        .await
        .unwrap();
        assert_eq!(logs_stream.len(), 1, "expected one log line on stream route: {logs_stream:?}");
        assert!(logs_stream[0].contains("cause=thinking_length_limit"), "{}", logs_stream[0]);
        assert!(!logs_stream[0].contains("Say hello in five words."), "{}", logs_stream[0]);
        let frames = sse_frames(&raw_sse);
        let last = frames.last().expect("expected terminal SSE event");
        assert_eq!(last.0, "reply");
        assert_eq!(last.1["reply"]["content"], router::EMPTY_ANSWER_FALLBACK_TEXT);
        assert_eq!(last.1["reply"]["turn_outcome"], "empty");
        let saved = EvaDb::open(dir.join("eva.db")).unwrap().list_messages_for_thread("eva", "th-len-2", 20).unwrap();
        assert_eq!(saved[0].turn_outcome.as_deref(), Some("empty"));
        assert_eq!(saved[0].turn_id, saved[1].turn_id);
        assert!(
            last.1["notices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["text"] == "the model used its whole answer length on thinking"),
            "expected notice in last stream event: {last:?}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn empty_answer_harness_loading_retry_and_ordinary_short_answer() {
        let health_hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let health_hits_bg = Arc::clone(&health_hits);
        let (mock_url, calls) = spawn_scripted_openai_server(move |path, idx, _| {
            if path == "/health" {
                let n = health_hits_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if n == 0 {
                    return (StatusCode::SERVICE_UNAVAILABLE, "application/json", r#"{"error":"Loading model"}"#.into());
                }
                return (StatusCode::OK, "application/json", r#"{"status":"ok"}"#.into());
            }
            if idx == 0 {
                return (StatusCode::SERVICE_UNAVAILABLE, "application/json", r#"{"error":{"message":"Loading model"}}"#.into());
            }
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello there, five short words.\"},\"finish_reason\":null}]}\n\n\
                       data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                       data: [DONE]\n\n";
            (StatusCode::OK, "text/event-stream", sse.into())
        })
        .await;

        let dir = std::env::temp_dir().join(format!("eva-loading-harness-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.web.enabled = false;
        cfg.lanes = vec![make_openai_lane("local", "Loopback 9B", &format!("{mock_url}/v1"), "local-9b", false)];
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        // First turn hits 503 loading -> waits via /health -> retries once -> answers with loading notice.
        let base1 = base.clone();
        let first_json: Value = tokio::task::spawn_blocking(move || {
            let body = authed_post(&format!("{base1}/api/dots/eva/chat"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"Say hello in five words.","thread_id":"th-load","notices":"separate"}"#)
                .unwrap()
                .into_string()
                .unwrap();
            serde_json::from_str(&body).unwrap()
        })
        .await
        .unwrap();
        assert_eq!(first_json["reply"]["content"], "Hello there, five short words.");
        assert!(
            first_json["notices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["text"] == router::MODEL_LOADING_NOTICE_TEXT),
            "expected loading notice: {first_json}"
        );
        assert_eq!(calls.lock().unwrap().len(), 2);

        // Second turn: ordinary short answer -> unchanged, 1 extra request, no notices.
        let base2 = base.clone();
        let second_json: Value = tokio::task::spawn_blocking(move || {
            let body = authed_post(&format!("{base2}/api/dots/eva/chat"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"Say hello again.","thread_id":"th-load","notices":"separate"}"#)
                .unwrap()
                .into_string()
                .unwrap();
            serde_json::from_str(&body).unwrap()
        })
        .await
        .unwrap();
        assert_eq!(second_json["reply"]["content"], "Hello there, five short words.");
        assert!(second_json["notices"].as_array().unwrap().is_empty(), "expected no notices: {second_json}");
        assert_eq!(calls.lock().unwrap().len(), 3, "ordinary answer must cost only 1 request");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn empty_answer_classic_path_thinking_only_stream_and_log() {
        let (mock_url, calls) = spawn_scripted_openai_server(|path, _, _| {
            if path == "/health" {
                return (StatusCode::OK, "application/json", r#"{"status":"ok"}"#.into());
            }
            let resp = json!({
                "model": "local-9b",
                "choices": [{
                    "message": { "role": "assistant", "content": "<think>only internal reasoning</think>" },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 20, "completion_tokens": 30, "total_tokens": 50 }
            });
            (StatusCode::OK, "application/json", resp.to_string())
        })
        .await;

        let dir = std::env::temp_dir().join(format!("eva-empty-classic-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Classic;
        cfg.web.enabled = false;
        cfg.lanes = vec![make_openai_lane("local", "Loopback 9B", &format!("{mock_url}/v1"), "local-9b", false)];
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let base_stream = base.clone();
        let (raw_sse, logs) = tokio::task::spawn_blocking(move || {
            router::with_captured_empty_answer_logs(|| {
                authed_post(&format!("{base_stream}/api/dots/eva/chat/stream"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"message":"classic-secret-message-123","thread_id":"th-classic","notices":"separate"}"#)
                    .unwrap()
                    .into_string()
                    .unwrap()
            })
        })
        .await
        .unwrap();

        let frames = sse_frames(&raw_sse);
        let last = frames.last().expect("expected terminal SSE event");
        assert_eq!(last.0, "reply");
        assert_eq!(last.1["reply"]["content"], router::EMPTY_ANSWER_FALLBACK_TEXT);
        assert!(
            last.1["notices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n["text"] == "the model returned only thinking text and no answer"),
            "expected thinking-only notice: {last:?}"
        );
        assert_eq!(calls.lock().unwrap().len(), 2, "classic second try must happen at most once");
        assert_eq!(calls.lock().unwrap()[1]["chat_template_kwargs"]["enable_thinking"], json!(false));
        assert_eq!(logs.len(), 1);
        assert!(logs[0].contains("agent=eva"));
        assert!(logs[0].contains("lane=local"));
        assert!(logs[0].contains("cause=thinking_only"));
        assert!(logs[0].contains("prompt_tokens=20"));
        assert!(logs[0].contains("completion_tokens=30"));
        assert!(logs[0].contains("total_tokens=50"));
        assert!(!logs[0].contains("classic-secret-message-123"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn filtered_delta_emit_and_flush_send_both_delta_and_text() {
        let (tx, mut rx) = mpsc::unbounded_channel::<Event>();
        let filter = std::cell::RefCell::new(eva_router::ThinkingStreamFilter::showing_at_once());
        // First piece emits immediately via emit_filtered_delta; trailing `<` is held and flushed via flush_filtered_delta.
        let feed = chat_live::Feed::new(tx, "eva", "");
        emit_filtered_delta(&filter, &feed, "Hello ");
        emit_filtered_delta(&filter, &feed, "world<");
        flush_filtered_delta(filter, &feed);
        let tx = feed;
        drop(tx);

        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(Ok::<Event, Infallible>(ev));
        }
        let resp = Sse::new(futures_util::stream::iter(events)).into_response();
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        let frames = sse_frames(&String::from_utf8(body.to_vec()).unwrap());
        assert!(frames.len() >= 2, "expected emit and flush delta events, got: {frames:?}");
        let mut from_delta = String::new();
        let mut from_text = String::new();
        for (ev, v) in &frames {
            assert_eq!(ev, "delta");
            let d = v.get("delta").and_then(Value::as_str).expect("delta field must be a string");
            let t = v.get("text").and_then(Value::as_str).expect("text field must be a string");
            assert_eq!(d, t, "delta and text fields must match: {v}");
            from_delta.push_str(d);
            from_text.push_str(t);
        }
        assert_eq!(from_delta, "Hello world<");
        assert_eq!(from_text, "Hello world<");
    }

    #[tokio::test]
    async fn chat_stream_delta_events_include_both_names_for_both_engines() {
        // 1) Harness engine: streamed chunks emit delta events with identical `delta` and `text` fields.
        let (harness_mock_url, _) = spawn_scripted_openai_server(|path, _, _| {
            if path == "/health" {
                return (StatusCode::OK, "application/json", r#"{"status":"ok"}"#.into());
            }
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Hello, \"},\"finish_reason\":null}]}\n\n\
                       data: {\"choices\":[{\"delta\":{\"content\":\"world<\"},\"finish_reason\":null}]}\n\n\
                       data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                       data: [DONE]\n\n";
            (StatusCode::OK, "text/event-stream", sse.into())
        })
        .await;

        let dir_h = std::env::temp_dir().join(format!("eva-delta-harness-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir_h).unwrap();
        let mut cfg_h = EvaConfig::default();
        cfg_h.chat_engine = config::ChatEngine::Harness;
        cfg_h.web.enabled = false;
        cfg_h.lanes = vec![make_openai_lane("local", "Loopback 9B", &format!("{harness_mock_url}/v1"), "local-9b", false)];
        let db_h = EvaDb::open(dir_h.join("eva.db")).unwrap();
        activity::recover_interrupted(&db_h).unwrap();
        let state_h = AppState {
            cfg: Arc::new(cfg_h),
            db: db_h,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener_h = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_h = format!("http://{}", listener_h.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener_h, build_router(state_h)).await.unwrap() });

        let raw_h = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base_h}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"Say hi","thread_id":"th-delta-h"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();
        let frames_h = sse_frames(&raw_h);
        let deltas_h: Vec<&Value> = frames_h
            .iter()
            .filter(|(ev, _)| ev == "delta")
            .map(|(_, v)| v)
            .collect();
        assert!(deltas_h.len() >= 2, "expected streamed delta events from harness engine, got: {frames_h:?}");
        let mut joined_delta = String::new();
        let mut joined_text = String::new();
        for payload in &deltas_h {
            let d = payload.get("delta").and_then(Value::as_str).expect("harness delta missing `delta`");
            let t = payload.get("text").and_then(Value::as_str).expect("harness delta missing `text`");
            assert_eq!(d, t, "harness delta/text mismatch: {payload}");
            joined_delta.push_str(d);
            joined_text.push_str(t);
        }
        assert_eq!(joined_delta, "Hello, world<");
        assert_eq!(joined_text, "Hello, world<");
        let last_h = frames_h.last().expect("harness terminal event");
        assert_eq!(last_h.0, "reply");
        assert_eq!(last_h.1["reply"]["content"], "Hello, world<");
        let _ = std::fs::remove_dir_all(&dir_h);

        // 2) Classic engine: streamed endpoint completes cleanly and any emitted delta carries both fields.
        let (classic_mock_url, _) = spawn_scripted_openai_server(|path, _, _| {
            if path == "/health" {
                return (StatusCode::OK, "application/json", r#"{"status":"ok"}"#.into());
            }
            let resp = json!({
                "model": "local-9b",
                "choices": [{
                    "message": { "role": "assistant", "content": "Classic answer." },
                    "finish_reason": "stop"
                }]
            });
            (StatusCode::OK, "application/json", resp.to_string())
        })
        .await;

        let dir_c = std::env::temp_dir().join(format!("eva-delta-classic-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir_c).unwrap();
        let mut cfg_c = EvaConfig::default();
        cfg_c.chat_engine = config::ChatEngine::Classic;
        cfg_c.web.enabled = false;
        cfg_c.lanes = vec![make_openai_lane("local", "Loopback 9B", &format!("{classic_mock_url}/v1"), "local-9b", false)];
        let db_c = EvaDb::open(dir_c.join("eva.db")).unwrap();
        activity::recover_interrupted(&db_c).unwrap();
        let state_c = AppState {
            cfg: Arc::new(cfg_c),
            db: db_c,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener_c = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_c = format!("http://{}", listener_c.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener_c, build_router(state_c)).await.unwrap() });

        let raw_c = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base_c}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"Say hi","thread_id":"th-delta-c"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();
        let frames_c = sse_frames(&raw_c);
        for (ev, payload) in &frames_c {
            if ev == "delta" {
                let d = payload.get("delta").and_then(Value::as_str).expect("classic delta missing `delta`");
                let t = payload.get("text").and_then(Value::as_str).expect("classic delta missing `text`");
                assert_eq!(d, t, "classic delta/text mismatch: {payload}");
            }
        }
        let last_c = frames_c.last().expect("classic terminal event");
        assert_eq!(last_c.0, "reply");
        assert_eq!(last_c.1["reply"]["content"], "Classic answer.");
        let _ = std::fs::remove_dir_all(&dir_c);
    }

    fn parse_stream_contract_doc(
        markdown: &str,
    ) -> std::collections::BTreeMap<String, (Vec<String>, Vec<String>)> {
        let parse_backtick_fields = |cell: &str| -> Vec<String> {
            let mut out = Vec::new();
            let mut rest = cell;
            while let Some(start) = rest.find('`') {
                let after = &rest[start + 1..];
                let Some(end) = after.find('`') else { break };
                let name = after[..end].trim();
                if !name.is_empty() {
                    out.push(name.to_string());
                }
                rest = &after[end + 1..];
            }
            out
        };

        let mut events = std::collections::BTreeMap::new();
        for line in markdown.lines() {
            let trimmed = line.trim();
            if !trimmed.starts_with('|') || !trimmed.ends_with('|') {
                continue;
            }
            let cols: Vec<&str> = trimmed
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect();
            if cols.len() < 3 {
                continue;
            }
            let ev_names = parse_backtick_fields(cols[0]);
            if ev_names.len() != 1 {
                continue;
            }
            let promised = parse_backtick_fields(cols[1]);
            let optional = parse_backtick_fields(cols[2]);
            events.insert(ev_names[0].clone(), (promised, optional));
        }
        events
    }

    #[tokio::test]
    async fn recorded_chat_stream_matches_stream_contract_doc() {
        let doc_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/stream-contract.md");
        let doc = std::fs::read_to_string(&doc_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", doc_path.display()));
        let contract = parse_stream_contract_doc(&doc);
        assert!(
            !contract.is_empty(),
            "docs/stream-contract.md must declare SSE events in a markdown table"
        );

        let (mock_url, _) = spawn_scripted_openai_server(|path, _, _| {
            if path == "/health" {
                return (StatusCode::OK, "application/json", r#"{"status":"ok"}"#.into());
            }
            let sse = "data: {\"choices\":[{\"delta\":{\"content\":\"Streamed \"},\"finish_reason\":null}]}\n\n\
                       data: {\"choices\":[{\"delta\":{\"content\":\"reply.\"},\"finish_reason\":null}]}\n\n\
                       data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
                       data: [DONE]\n\n";
            (StatusCode::OK, "text/event-stream", sse.into())
        })
        .await;

        let dir = std::env::temp_dir().join(format!("eva-stream-contract-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.web.enabled = false;
        cfg.lanes = vec![make_openai_lane("local", "Loopback 9B", &format!("{mock_url}/v1"), "local-9b", false)];
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let base_ok = base.clone();
        let raw_ok = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base_ok}/api/dots/eva/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"Hello","thread_id":"th-contract-ok"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let base_err = base.clone();
        let raw_err = tokio::task::spawn_blocking(move || {
            authed_post(&format!("{base_err}/api/dots/no-such-dot/chat/stream"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"message":"Hello","thread_id":"th-contract-err"}"#)
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        let frames_ok = sse_frames(&raw_ok);
        let frames_err = sse_frames(&raw_err);
        let all_frames: Vec<(String, Value)> = frames_ok.into_iter().chain(frames_err).collect();
        assert!(!all_frames.is_empty(), "expected recorded SSE frames");

        let mut seen_events = std::collections::BTreeSet::new();
        for (event_name, payload) in &all_frames {
            seen_events.insert(event_name.clone());
            let (promised, optional) = contract.get(event_name).unwrap_or_else(|| {
                panic!("SSE event `{event_name}` is not listed in docs/stream-contract.md")
            });
            let obj = payload.as_object().unwrap_or_else(|| {
                panic!("SSE event `{event_name}` payload must be a JSON object, got: {payload}")
            });
            for field in promised {
                assert!(
                    obj.contains_key(field),
                    "SSE event `{event_name}` is missing promised field `{field}` declared in docs/stream-contract.md: {payload}"
                );
            }
            for key in obj.keys() {
                assert!(
                    promised.contains(key) || optional.contains(key),
                    "SSE event `{event_name}` emitted undocumented field `{key}` not listed in docs/stream-contract.md: {payload}"
                );
            }
        }

        for expected in ["started", "activity", "status", "delta", "reply", "error"] {
            assert!(
                seen_events.contains(expected),
                "recorded streams should exercise `{expected}` event; saw: {seen_events:?}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_warning_emits_plain_sentence_once_when_token_missing() {
        let warn = no_token_startup_warning(false).expect("warning when no token");
        assert_eq!(warn, NO_SIGN_IN_TOKEN_MSG);
        assert!(!warn.contains('\n'), "startup warning must be one line");
        assert!(warn.contains("eva setup"));
        assert_eq!(no_token_startup_warning(true), None);
    }

    /// Without a token (or with an empty/whitespace-only token), every protected route group
    /// over the network port is refused with 401 and the plain sentence, while `/api/health`
    /// reports `"sign_in": "not set up"` and static sign-in shell assets stay reachable.
    #[tokio::test]
    async fn no_token_refuses_every_route_group_and_keeps_health_and_sign_in_shell_open() {
        for (label, token) in [
            ("none", None),
            ("empty", Some(Arc::from(""))),
            ("spaces", Some(Arc::from("   \t "))),
        ] {
            let dir = std::env::temp_dir().join(format!("eva-no-tok-{label}-{}", uuid::Uuid::new_v4().simple()));
            let mut state = offline_state(&dir);
            state.api_bearer = token;
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

            let result = tokio::task::spawn_blocking(move || {
                let call_json = |method: &str, path: &str, hdr: Option<&str>, body: Option<&str>| -> (u16, Value) {
                    let mut req = ureq::request(method, &format!("{base}{path}"));
                    if let Some(t) = hdr {
                        req = req.set("Authorization", &format!("Bearer {t}"));
                    }
                    let res = match body {
                        Some(b) => req.set("Content-Type", "application/json").send_string(b),
                        None => req.call(),
                    };
                    match res {
                        Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                        Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
                        Err(e) => panic!("{e}"),
                    }
                };

                // 1. Health reports sign_in = "not set up" and bearer_auth_enforced = false.
                let (hc, health) = call_json("GET", "/api/health", None, None);
                assert_eq!(hc, 200, "{label}");
                assert_eq!(health["bearer_auth_enforced"], false, "{label}: {health}");
                assert_eq!(health["sign_in"], "not set up", "{label}: {health}");

                // 2. Static sign-in pages/assets carrying no data stay reachable without a token.
                let no_redirect = ureq::AgentBuilder::new().redirects(0).build();
                for (path, expected_status) in [
                    ("/", 307u16),
                    ("/sw.js", 200),
                    ("/manifest.webmanifest", 200),
                    ("/app", 308),
                    ("/app/", 200),
                    ("/app/ui/api.js", 200),
                ] {
                    let st = match no_redirect.get(&format!("{base}{path}")).call() {
                        Ok(r) => r.status(),
                        Err(ureq::Error::Status(c, _)) => c,
                        Err(e) => panic!("{path}: {e}"),
                    };
                    assert_eq!(st, expected_status, "{label} {path}");
                }

                // 3. Every protected route group is refused with 401 and the plain sentence,
                //    with or without an Authorization header.
                let protected = [
                    ("GET", "/api/overview", None),
                    ("GET", "/api/approvals", None),
                    ("GET", "/api/dots/eva/messages", None),
                    ("GET", "/api/dots/eva/activity", None),
                    ("POST", "/api/evidence/check", Some(r#"{"title":"x"}"#)),
                    ("POST", "/api/dots/eva/chat/stream", Some(r#"{"message":"hi"}"#)),
                    ("GET", "/api/local/doctor", None),
                    ("POST", "/api/local/doctor/repair", Some(r#"{"id":"settings-file"}"#)),
                    ("GET", "/api/local/hardware", None),
                    ("GET", "/api/local/lanes", None),
                    ("GET", "/api/runs", None),
                    ("GET", "/api/routines", None),
                    ("GET", "/api/routines/custom", None),
                    ("GET", "/api/connectors", None),
                    ("GET", "/api/recordings", None),
                    ("GET", "/api/local/work-sessions/ws_1/change", None),
                    ("POST", "/api/local/work-sessions/ws_1/undo", Some("{}")),
                    ("GET", "/api/dots/eva/threads/t1/change", None),
                    ("POST", "/api/dots/eva/threads/t1/undo", Some("{}")),
                ];
                for (method, path, body) in protected {
                    for hdr in [None, Some("anything")] {
                        let (code, v) = call_json(method, path, hdr, body);
                        assert_eq!(code, 401, "{label} {method} {path} hdr={hdr:?}");
                        assert_eq!(
                            v["error"].as_str(),
                            Some(NO_SIGN_IN_TOKEN_MSG),
                            "{label} {method} {path} hdr={hdr:?}: {v}"
                        );
                    }
                }
            })
            .await;
            let _ = std::fs::remove_dir_all(&dir);
            result.unwrap();
        }
    }

    /// With a token configured, `/api/health` omits `"sign_in": "not set up"`, a wrong token is
    /// refused across route groups, and the right token is accepted.
    #[tokio::test]
    async fn token_set_accepts_right_token_rejects_wrong_token_and_health_omits_not_set_up() {
        let dir = std::env::temp_dir().join(format!("eva-tok-ok-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("s3cret"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let result = tokio::task::spawn_blocking(move || {
            let call = |method: &str, path: &str, token: Option<&str>| -> (u16, Value) {
                let mut req = ureq::request(method, &format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.call() {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };

            let (hc, health) = call("GET", "/api/health", None);
            assert_eq!(hc, 200);
            assert_eq!(health["bearer_auth_enforced"], true);
            assert!(health.get("sign_in").is_none(), "health should omit sign_in when set: {health}");

            for path in [
                "/api/overview",
                "/api/approvals",
                "/api/local/lanes",
                "/api/runs",
                "/api/routines",
                "/api/connectors",
            ] {
                let (c_wrong, v_wrong) = call("GET", path, Some("wrong"));
                assert_eq!(c_wrong, 401, "{path}");
                assert_eq!(v_wrong["error"], "Invalid bearer token", "{path}: {v_wrong}");

                let (c_ok, _) = call("GET", path, Some("s3cret"));
                assert_ne!(c_ok, 401, "{path} should accept right token");
            }
        })
        .await;
        let _ = std::fs::remove_dir_all(&dir);
        result.unwrap();
    }

    /// The local Unix socket keeps working without a sign-in token (file permissions prove identity).
    #[cfg(unix)]
    #[tokio::test]
    async fn local_socket_still_works_without_sign_in_token() {
        let f = crate::runs::tests::Fixture::new();
        let bin = crate::runs::tests::fake_wb(&f);
        let dir = f.dir.join("home");
        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.workbench.wb_bin = bin.display().to_string();
        state.cfg = Arc::new(cfg);
        state.api_bearer = None;
        state.local_socket = true;

        let sock = dir.join("run").join("eva.sock");
        let ul = local_socket::bind(&sock).unwrap().unwrap();
        let actual = local_socket::resolve_socket_path(&sock);
        tokio::spawn(async move {
            local_socket::serve(ul, &actual, build_local_router(state)).await.unwrap();
        });

        let s2 = sock.clone();
        let (h, ev) = tokio::task::spawn_blocking(move || {
            let t = Duration::from_secs(60);
            let h = local_socket::http_over_socket(&s2, "GET", "/api/health", None, t).unwrap();
            let ev = local_socket::http_over_socket(
                &s2,
                "POST",
                "/api/evidence/check",
                Some(r#"{"title":"Socket check without token"}"#),
                t,
            )
            .unwrap();
            (h, ev)
        })
        .await
        .unwrap();
        assert_eq!(h.0, 200);
        let health: Value = serde_json::from_str(&h.1).unwrap();
        assert_eq!(health["sign_in"], "not set up");
        assert_eq!(ev.0, 200);
    }

    #[tokio::test]
    async fn factories_and_look_routes_require_bearer_auth() {
        let dir = std::env::temp_dir().join(format!(
            "eva-d-factories-auth-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let repo = dir.join("demo-repo");
        std::fs::create_dir_all(&repo).unwrap();
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let repo_str = repo.display().to_string();
        tokio::task::spawn_blocking(move || {
            let call = |method: &str, path: &str, token: Option<&str>, body: Option<Value>| -> (u16, String) {
                let mut req = ureq::request(method, &format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                let res = match body {
                    Some(v) => req.send_json(v),
                    None => req.call(),
                };
                match res {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                    ),
                    Err(ureq::Error::Status(code, r)) => (
                        code,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                    ),
                    Err(e) => panic!("{method} {path}: {e}"),
                }
            };

            let cases: Vec<(&str, String, Option<Value>)> = vec![
                ("GET", format!("/api/local/look?folder={repo_str}"), None),
                ("GET", "/api/local/factories".into(), None),
                ("GET", "/api/local/factories/demo-none".into(), None),
                ("GET", "/api/local/factories/demo-none/graph".into(), None),
                (
                    "POST",
                    "/api/local/factories/prepare".into(),
                    Some(json!({ "folder": repo_str, "name": "demo-auth", "checks": ["echo ok"] })),
                ),
                (
                    "POST",
                    "/api/local/factories/confirm".into(),
                    Some(json!({ "confirm_id": "missing", "trust": true })),
                ),
                (
                    "PUT",
                    "/api/local/factories/demo-none/level".into(),
                    Some(json!({ "level": "assisted" })),
                ),
                (
                    "POST",
                    "/api/local/factories/demo-none/run".into(),
                    Some(json!({ "task": "hello", "dry_run": true })),
                ),
                ("DELETE", "/api/local/factories/demo-none".into(), None),
            ];

            for (method, path, body) in cases {
                let (st_none, www_none) = call(method, &path, None, body.clone());
                assert_eq!(st_none, 401, "{method} {path} without token");
                assert_eq!(www_none, "Bearer", "{method} {path} without token");

                let (st_wrong, www_wrong) = call(method, &path, Some("wrong"), body.clone());
                assert_eq!(st_wrong, 401, "{method} {path} with wrong token");
                assert_eq!(www_wrong, "Bearer", "{method} {path} with wrong token");

                let (st_ok, _) = call(method, &path, Some("t0k"), body);
                assert_ne!(st_ok, 401, "{method} {path} with valid token should pass auth");
            }
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn health_features_reflects_newer_capabilities_and_custom_routines_toggle() {
        let dir_on = std::env::temp_dir().join(format!(
            "eva-d-features-on-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut state_on = offline_state(&dir_on);
        let mut cfg_on = (*state_on.cfg).clone();
        cfg_on.routines.custom_enabled = true;
        state_on.cfg = Arc::new(cfg_on);
        let listener_on = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_on = format!("http://{}", listener_on.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener_on, build_router(state_on)).await.unwrap() });

        let dir_off = std::env::temp_dir().join(format!(
            "eva-d-features-off-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut state_off = offline_state(&dir_off);
        let mut cfg_off = (*state_off.cfg).clone();
        cfg_off.routines.custom_enabled = false;
        state_off.cfg = Arc::new(cfg_off);
        let listener_off = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_off = format!("http://{}", listener_off.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener_off, build_router(state_off)).await.unwrap() });

        let (h_on, h_off) = tokio::task::spawn_blocking(move || {
            let on: Value = ureq::get(&format!("{base_on}/api/health"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            let off: Value = ureq::get(&format!("{base_off}/api/health"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            (on, off)
        })
        .await
        .unwrap();

        let f_on: Vec<&str> = h_on["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        for flag in ["factories", "look", "custom_routines", "plugins", "packs", "machines", "models", "templates", "sessions"] {
            assert!(f_on.contains(&flag), "expected {flag} when enabled; got {f_on:?}");
        }
        assert_eq!(h_on["templates"], true);
        assert_eq!(h_on["sessions"], true);
        let f_off: Vec<&str> = h_off["features"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(
            !f_off.contains(&"custom_routines"),
            "custom_routines must be absent when custom_enabled = false; got {f_off:?}"
        );
        for flag in ["factories", "look", "plugins", "packs", "machines", "models", "templates"] {
            assert!(f_off.contains(&flag), "expected {flag} when custom_enabled=false; got {f_off:?}");
        }
        assert_eq!(h_off["templates"], true);

        let _ = std::fs::remove_dir_all(&dir_on);
        let _ = std::fs::remove_dir_all(&dir_off);
    }

    #[tokio::test]
    async fn templates_routes_require_bearer_and_serve_gallery() {
        let dir = std::env::temp_dir().join(format!(
            "eva-d-templates-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("t0k"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        // Second in-process server with isolated temp EVA_HOME behind the same bearer middleware,
        // so user overrides and the exact 19 built-ins are tested without touching a real install.
        let iso_dir = std::env::temp_dir().join(format!(
            "eva-d-templates-iso-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&iso_dir).unwrap();
        let mut iso_state = offline_state(&iso_dir);
        iso_state.api_bearer = Some(Arc::from("t0k"));
        let iso_router = Router::new()
            .merge(templates_api::routes_with_state(
                templates_api::TemplatesState::with_test_home(
                    Arc::clone(&iso_state.cfg),
                    iso_dir.clone(),
                ),
            ))
            .route_layer(middleware::from_fn_with_state(
                iso_state.clone(),
                require_api_bearer,
            ))
            .with_state(iso_state);
        let iso_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let iso_base = format!("http://{}", iso_listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(iso_listener, iso_router).await.unwrap() });

        let first_builtin_id = eva_templates::bundled_templates()
            .into_iter()
            .next()
            .expect("bundled templates exist")
            .id;
        let first_id_for_block = first_builtin_id.clone();
        let iso_dir_for_block = iso_dir.clone();

        let result = tokio::task::spawn_blocking(move || {
            let get_call = |url: &str, token: Option<&str>| -> (u16, String, Value) {
                let mut req = ureq::get(url);
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.call() {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(code, r)) => (
                        code,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("GET {url} failed: {e}"),
                }
            };
            let post_call = |url: &str, token: Option<&str>, body: Value| -> (u16, String, Value) {
                let mut req = ureq::post(url);
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.send_json(body) {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(code, r)) => (
                        code,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("POST {url} failed: {e}"),
                }
            };

            // 1. Unauthenticated & wrong-token checks on the real daemon router.
            for url in [
                format!("{base}/api/local/templates"),
                format!("{base}/api/local/templates/{first_id_for_block}"),
            ] {
                let (st_none, www_none, _) = get_call(&url, None);
                assert_eq!(st_none, 401, "expected 401 without token for {url}");
                assert!(www_none.contains("Bearer"), "expected Bearer challenge for {url}");
                let (st_bad, _, _) = get_call(&url, Some("wrong"));
                assert_eq!(st_bad, 401, "expected 401 with wrong token for {url}");
            }
            let (st_render_unauth, www_render_unauth, _) = post_call(
                &format!("{base}/api/local/templates/{first_id_for_block}/render"),
                None,
                json!({ "values": {} }),
            );
            assert_eq!(st_render_unauth, 401);
            assert!(www_render_unauth.contains("Bearer"));

            // Real router responds 200 with valid bearer token.
            let (st_real_ok, _, real_body) =
                get_call(&format!("{base}/api/local/templates"), Some("t0k"));
            assert_eq!(st_real_ok, 200);
            assert!(real_body["templates"].is_array());

            // 2. Isolated temp EVA_HOME: exact 19 built-ins + level/kind filters.
            let (st_list, _, list_body) =
                get_call(&format!("{iso_base}/api/local/templates"), Some("t0k"));
            assert_eq!(st_list, 200);
            let items = list_body["templates"].as_array().unwrap();
            let expected_builtin = eva_templates::bundled_templates().len();
            assert!(expected_builtin >= 19, "expected at least 19 built-in templates");
            assert_eq!(items.len(), expected_builtin, "expected all built-in templates");

            let (st_lvl, _, lvl_body) = get_call(
                &format!("{iso_base}/api/local/templates?level=build"),
                Some("t0k"),
            );
            assert_eq!(st_lvl, 200);
            let build_items = lvl_body["templates"].as_array().unwrap();
            assert!(!build_items.is_empty());
            assert!(build_items.iter().all(|t| t["level"] == "build"));

            let (st_kind, _, kind_body) = get_call(
                &format!("{iso_base}/api/local/templates?kind=work"),
                Some("t0k"),
            );
            assert_eq!(st_kind, 200);
            let work_items = kind_body["templates"].as_array().unwrap();
            assert!(!work_items.is_empty());
            assert!(work_items.iter().all(|t| t["kind"] == "work"));

            // 3. Detail: valid id & 404 unknown id.
            let (st_det, _, det_body) = get_call(
                &format!("{iso_base}/api/local/templates/{first_id_for_block}"),
                Some("t0k"),
            );
            assert_eq!(st_det, 200);
            assert_eq!(det_body["id"], first_id_for_block);
            assert!(det_body["prompt"].is_string());
            assert_eq!(det_body["prompt"], det_body["body"]);
            assert!(det_body["missing_needs"].is_array());

            let (st_404, _, body_404) = get_call(
                &format!("{iso_base}/api/local/templates/does-not-exist"),
                Some("t0k"),
            );
            assert_eq!(st_404, 404);
            assert_eq!(body_404["code"], "not_found");

            // 4. Render: substitute variables and return 400 with missing_inputs when omitted.
            let with_req = items
                .iter()
                .find(|t| {
                    t["inputs"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|i| i["required"] == true)
                })
                .expect("built-in template with required input");
            let req_id = with_req["id"].as_str().unwrap();
            let req_names: Vec<String> = with_req["inputs"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|i| i["required"] == true)
                .map(|i| i["name"].as_str().unwrap().to_string())
                .collect();

            let (st_miss, _, miss_body) = post_call(
                &format!("{iso_base}/api/local/templates/{req_id}/render"),
                Some("t0k"),
                json!({ "values": {} }),
            );
            assert_eq!(st_miss, 400);
            let missing_inputs: Vec<&str> = miss_body["missing_inputs"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|v| v.as_str())
                .collect();
            for name in &req_names {
                assert!(missing_inputs.contains(&name.as_str()));
            }

            let mut vals = serde_json::Map::new();
            for name in &req_names {
                vals.insert(name.clone(), json!(format!("demo-{name}")));
            }
            let (st_ok, _, ok_body) = post_call(
                &format!("{iso_base}/api/local/templates/{req_id}/render"),
                Some("t0k"),
                json!({ "values": vals }),
            );
            assert_eq!(st_ok, 200);
            assert_eq!(ok_body["missing_inputs"], json!([]));
            let rendered = ok_body["rendered"].as_str().unwrap();
            for name in &req_names {
                assert!(rendered.contains(&format!("demo-{name}")));
            }

            // 5. User override TOML in <data_dir>/templates/.
            let tpl_dir = iso_dir_for_block.join("templates");
            std::fs::create_dir_all(&tpl_dir).unwrap();
            std::fs::write(
                tpl_dir.join("override.toml"),
                format!(
                    "id = \"{first_id_for_block}\"\ntitle = \"Local Override\"\ndescription = \"Overrides built-in\"\nkind = \"chat\"\nlevel = \"chat\"\nwords = \"Hi {{name}}\"\n\n[[blanks]]\nname = \"name\"\nquestion = \"Name?\"\n"
                ),
            )
            .unwrap();
            let (st_ov, _, ov_body) =
                get_call(&format!("{iso_base}/api/local/templates"), Some("t0k"));
            assert_eq!(st_ov, 200);
            let ov_item = ov_body["templates"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["id"] == first_id_for_block)
                .expect("overridden template present");
            assert_eq!(ov_item["source"], "user");
            assert_eq!(ov_item["overrides_built_in"], true);
            assert_eq!(ov_item["title"], "Local Override");
        })
        .await;

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&iso_dir);
        result.unwrap();
    }

    #[tokio::test]
    async fn unified_routines_list_includes_custom_routines_and_parses_with_legacy_fields_only() {
        #[derive(Debug, Deserialize)]
        struct LegacyRoutineRow {
            id: String,
            title: String,
            enabled: bool,
            disabled_reason: Option<String>,
            schedule: String,
            running: bool,
            current_run: Option<Value>,
            last_run: Option<Value>,
            last_problem: Option<Value>,
            next_due_at: Option<String>,
            can_run_now: bool,
            activity_thread: Option<Value>,
        }

        let dir = std::env::temp_dir().join(format!(
            "eva-d-unified-routines-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.routines.custom_enabled = true;
        state.cfg = Arc::new(cfg);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let (created_id, list_body) = tokio::task::spawn_blocking(move || {
            let created: Value = authed_post(&format!("{base}/api/routines/custom"))
                .send_json(json!({
                    "name": "Weekday check-in",
                    "prompt": "Summarize open tasks",
                    "schedule": { "kind": "weekdays", "time": "08:30" }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            let list: Value = authed_get(&format!("{base}/api/routines"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            (created["id"].as_str().unwrap().to_string(), list)
        })
        .await
        .unwrap();

        let rows = list_body["routines"].as_array().unwrap();
        assert_eq!(rows.len(), 4, "3 built-in + 1 custom: {list_body}");
        assert_eq!(rows.iter().filter(|r| r["kind"] == "builtin").count(), 3);
        assert_eq!(rows.iter().filter(|r| r["kind"] == "custom").count(), 1);

        // Parse EVERY row with a struct that only knows the old fields.
        let legacy: Vec<LegacyRoutineRow> = rows
            .iter()
            .map(|r| serde_json::from_value(r.clone()).expect("must deserialize into legacy row"))
            .collect();
        let custom_legacy = legacy.iter().find(|r| r.id == created_id).unwrap();
        assert_eq!(custom_legacy.title, "Weekday check-in");
        assert!(custom_legacy.enabled);
        assert_eq!(custom_legacy.disabled_reason, None);
        assert_eq!(custom_legacy.schedule, "Weekdays at 08:30");
        assert!(!custom_legacy.running);
        assert!(custom_legacy.current_run.is_none());
        assert!(custom_legacy.last_run.is_none());
        assert!(custom_legacy.last_problem.is_none());
        assert!(custom_legacy.next_due_at.is_some());
        assert!(custom_legacy.can_run_now);
        assert!(custom_legacy.activity_thread.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sessions_routes_require_bearer_auth_and_support_end_and_resume() {
        struct TestSessionsEnv {
            home: std::path::PathBuf,
            data: std::path::PathBuf,
        }
        impl eva_sessions::Env for TestSessionsEnv {
            fn home_dir(&self) -> Option<std::path::PathBuf> {
                Some(self.home.clone())
            }
            fn data_dir(&self) -> Option<std::path::PathBuf> {
                Some(self.data.clone())
            }
            fn var(&self, _name: &str) -> Option<String> {
                None
            }
        }

        // 1) Full build_router enforces 401 without bearer token and advertises "sessions": true on /api/health.
        let dir = std::env::temp_dir().join(format!(
            "eva-d-sessions-auth-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("s3ss-tok"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        // 2) Isolated sessions router behind the same require_api_bearer middleware using a temp fixture store.
        let iso_root = std::env::temp_dir().join(format!(
            "eva-d-sessions-iso-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let eva_home = iso_root.join("eva-home");
        let fake_home = iso_root.join("home");
        let project = iso_root.join("demo-repo");
        std::fs::create_dir_all(&eva_home).unwrap();
        std::fs::create_dir_all(&project).unwrap();

        let encoded: String = project
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let claude_dir = fake_home.join(".claude").join("projects").join(encoded);
        std::fs::create_dir_all(&claude_dir).unwrap();
        let transcript = format!(
            "{}\n{}\n",
            json!({
                "type": "user",
                "sessionId": "sess-main-1",
                "cwd": project.to_string_lossy(),
                "timestamp": "2026-12-04T09:00:00Z",
                "message": { "role": "user", "content": "Add sessions endpoints" }
            }),
            json!({
                "type": "assistant",
                "sessionId": "sess-main-1",
                "cwd": project.to_string_lossy(),
                "timestamp": "2026-12-04T09:02:00Z",
                "message": { "role": "assistant", "content": [{ "type": "text", "text": "Routes added and tested." }] }
            })
        );
        std::fs::write(claude_dir.join("sess-main-1.jsonl"), transcript).unwrap();

        let mut iso_state = offline_state(&eva_home);
        iso_state.api_bearer = Some(Arc::from("s3ss-tok"));
        let iso_router = Router::new()
            .merge(sessions_api::routes_with_state(
                sessions_api::SessionsState::with_test_env(
                    Arc::clone(&iso_state.cfg),
                    eva_home.clone(),
                    project.clone(),
                    Arc::new(TestSessionsEnv {
                        home: fake_home,
                        data: eva_home.clone(),
                    }),
                ),
            ))
            .route_layer(middleware::from_fn_with_state(
                iso_state.clone(),
                require_api_bearer,
            ))
            .with_state(iso_state);
        let iso_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let iso_base = format!("http://{}", iso_listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(iso_listener, iso_router).await.unwrap() });

        let proj_s = project.to_string_lossy().into_owned();
        tokio::task::spawn_blocking(move || {
            let get_call = |url: &str, token: Option<&str>| -> (u16, String, Value) {
                let mut req = ureq::get(url);
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.call() {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(c, r)) => (
                        c,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("GET {url} failed: {e}"),
                }
            };
            let post_call = |url: &str, token: Option<&str>, body: Value| -> (u16, String, Value) {
                let mut req = ureq::post(url);
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.send_json(body) {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(c, r)) => (
                        c,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("POST {url} failed: {e}"),
                }
            };

            // /api/health advertises "sessions": true and "sessions" feature.
            let (st_h, _, health) = get_call(&format!("{base}/api/health"), None);
            assert_eq!(st_h, 200);
            assert_eq!(health["sessions"], true);
            assert!(health["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v.as_str() == Some("sessions")));

            // All /api/local/sessions* routes return 401 without bearer token on build_router.
            for (st, www, _) in [
                get_call(&format!("{base}/api/local/sessions"), None),
                get_call(&format!("{base}/api/local/sessions/unknown"), None),
                post_call(&format!("{base}/api/local/sessions/unknown/end"), None, json!({})),
                post_call(&format!("{base}/api/local/sessions/unknown/resume"), None, json!({})),
            ] {
                assert_eq!(st, 401);
                assert_eq!(www, "Bearer");
            }

            // Authenticated listing on isolated fixture store.
            let tok = Some("s3ss-tok");
            let (st_list, _, list) = get_call(
                &format!("{iso_base}/api/local/sessions?folder={proj_s}&limit=10"),
                tok,
            );
            assert_eq!(st_list, 200);
            let rows = list["sessions"].as_array().unwrap();
            assert_eq!(rows.len(), 1);
            let sid = rows[0]["id"].as_str().unwrap().to_string();
            assert_eq!(rows[0]["title"], "Add sessions endpoints");
            assert_eq!(rows[0]["ended"], false);

            // GET /{id} returns metadata + turns; unknown id returns 404.
            let (st_get, _, detail) = get_call(
                &format!("{iso_base}/api/local/sessions/{sid}?folder={proj_s}"),
                tok,
            );
            assert_eq!(st_get, 200);
            assert_eq!(detail["total_turns"], 2);
            assert_eq!(detail["turns"].as_array().unwrap().len(), 2);

            let (st_404, _, _) = get_call(
                &format!("{iso_base}/api/local/sessions/does-not-exist?folder={proj_s}"),
                tok,
            );
            assert_eq!(st_404, 404);

            // POST /{id}/end marks ended and persists; POST /{id}/resume returns command and clears ended.
            let (st_end, _, ended) = post_call(
                &format!("{iso_base}/api/local/sessions/{sid}/end"),
                tok,
                json!({ "folder": proj_s }),
            );
            assert_eq!(st_end, 200);
            assert_eq!(ended["ended"], true);

            let (st_after_end, _, detail_after_end) = get_call(
                &format!("{iso_base}/api/local/sessions/{sid}?folder={proj_s}"),
                tok,
            );
            assert_eq!(st_after_end, 200);
            assert_eq!(detail_after_end["ended"], true);

            let (st_res, _, resumed) = post_call(
                &format!("{iso_base}/api/local/sessions/{sid}/resume"),
                tok,
                json!({ "folder": proj_s }),
            );
            assert_eq!(st_res, 200);
            assert_eq!(resumed["ended"], false);
            assert_eq!(resumed["cleared_ended"], true);
            assert_eq!(resumed["command"], "claude --resume sess-main-1");
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&iso_root);
    }

    #[tokio::test]
    async fn legacy_and_phone_routes_serve_expected_fields() {
        let dir = std::env::temp_dir().join(format!(
            "eva-d-parity-routes-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.routines.custom_enabled = true;
        cfg.connectors.probe_enabled = false;
        cfg.workbench.wb_bin = "/nonexistent-wb-for-test".into();
        state.cfg = Arc::new(cfg);
        state.api_bearer = Some("parity-tok".into());
        state.local_socket = true;

        // Seed one archive entry and one approval so list/search endpoints return populated rows.
        state
            .db
            .append_archive("eva", "demo-parity", "Parity archive entry for demo-repo")
            .unwrap();
        state
            .db
            .enqueue_approval_if_new(
                "parity-approval-1",
                "eva",
                "demo_action",
                "Parity Approval",
                "Verify approval list fields",
                "{}",
            )
            .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, build_router(state)).await.unwrap();
        });

        tokio::task::spawn_blocking(move || {
            let tok = "Bearer parity-tok";
            let get_json = |path: &str, auth: bool| -> (u16, Value) {
                let mut req = ureq::get(&format!("{base}{path}"));
                if auth {
                    req = req.set("Authorization", tok);
                }
                match req.call() {
                    Ok(r) => (r.status(), r.into_json().unwrap()),
                    Err(ureq::Error::Status(c, r)) => {
                        (c, r.into_json().unwrap_or(Value::Null))
                    }
                    Err(e) => panic!("GET {path} failed: {e}"),
                }
            };
            let post_json = |path: &str, body: Value| -> (u16, Value) {
                match ureq::post(&format!("{base}{path}"))
                    .set("Authorization", tok)
                    .send_json(body)
                {
                    Ok(r) => (r.status(), r.into_json().unwrap()),
                    Err(ureq::Error::Status(c, r)) => {
                        (c, r.into_json().unwrap_or(Value::Null))
                    }
                    Err(e) => panic!("POST {path} failed: {e}"),
                }
            };
            let put_json = |path: &str, body: Value| -> (u16, Value) {
                match ureq::put(&format!("{base}{path}"))
                    .set("Authorization", tok)
                    .send_json(body)
                {
                    Ok(r) => (r.status(), r.into_json().unwrap()),
                    Err(ureq::Error::Status(c, r)) => {
                        (c, r.into_json().unwrap_or(Value::Null))
                    }
                    Err(e) => panic!("PUT {path} failed: {e}"),
                }
            };

            // 1. GET /api/health — all legacy + newer feature flags.
            let (st, health) = get_json("/api/health", false);
            assert_eq!(st, 200);
            assert_eq!(health["service"], "eva-d");
            assert_eq!(health["status"], "ok");
            assert_eq!(health["bearer_auth_enforced"], true);
            assert_eq!(health["templates"], true);
            assert_eq!(health["sessions"], true);
            assert_eq!(health["custom_mcp"], true);
            let features: Vec<&str> = health["features"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|v| v.as_str())
                .collect();
            for flag in [
                "chat_stream",
                "bearer_auth",
                "approvals_list",
                "turn_activity",
                "approval_execution",
                "routine_runs",
                "connectors",
                "runs",
                "run_route",
                "local_socket",
                "factories",
                "templates",
                "sessions",
                "custom_mcp",
                "projects",
            ] {
                assert!(
                    features.contains(&flag),
                    "GET /api/health missing feature flag {flag}; got {features:?}"
                );
            }
            // Health is readable without a token: it never carries the projects themselves.
            assert!(health.get("projects").is_none());
            // Recordings were taken out, so no app is told that it can send one.
            assert!(!features.contains(&"recordings"));

            // 2. GET /api/overview
            let (st, ov) = get_json("/api/overview", true);
            assert_eq!(st, 200);
            for key in [
                "version",
                "pending_approvals",
                "telegram",
                "dots",
                "approvals",
                "spaces",
                "audit",
                "memory",
                "models",
                "skills",
                "recordings",
                "routines",
                "connectors",
                "runs",
            ] {
                assert!(ov.get(key).is_some(), "GET /api/overview missing field {key}");
            }
            assert_eq!(ov["pending_approvals"], 1);

            // 3. GET /api/approvals
            let (st, ap) = get_json("/api/approvals", true);
            assert_eq!(st, 200);
            assert_eq!(ap["pending"], 1);
            assert_eq!(ap["approvals"].as_array().unwrap().len(), 1);

            // 4. POST /api/memory/patch + GET /api/memory/search
            let (st, mp) = post_json(
                "/api/memory/patch",
                json!({
                    "key": "project.demo_parity",
                    "value": "verified",
                    "category": "project"
                }),
            );
            assert_eq!(st, 200);
            assert_eq!(mp["ok"], true);
            assert!(mp["core_yaml"].as_str().unwrap().contains("demo_parity"));
            // `eva mcp` marks its notes. A note that is too long is refused, not cut.
            let from_agent = |value: &str| json!({"key":"project.demo_agent","value":value,"connected":true});
            assert_eq!(post_json("/api/memory/patch", from_agent("checked")).0, 200);
            assert_eq!(post_json("/api/memory/patch", from_agent(&"x".repeat(241))).0, 400);
            let (_, core) = get_json("/api/local/memory/core", true);
            let note = |key: &str| core["notes"].as_array().unwrap().iter().find(|n| n["key"] == key).unwrap().clone();
            assert_eq!(note("project.demo_parity")["origin"], "owner");
            let marked = note("project.demo_agent");
            assert_eq!((&marked["origin"], &marked["value"]), (&json!("connected"), &json!("checked")));

            let (st, ms) = get_json("/api/memory/search?q=demo-repo", true);
            assert_eq!(st, 200);
            assert_eq!(ms["query"], "demo-repo");
            assert!(!ms["results"].as_array().unwrap().is_empty());

            // 5. POST /api/spaces
            let (st, sp) = post_json(
                "/api/spaces",
                json!({
                    "space": "projects",
                    "title": "Demo Space",
                    "body_md": "# Demo Space\nVerified."
                }),
            );
            assert_eq!(st, 200);
            assert_eq!(sp["page"]["space"], "projects");
            assert_eq!(sp["page"]["title"], "Demo Space");
            assert!(sp["page"]["id"].as_str().is_some_and(|s| !s.is_empty()));

            // 6. PUT /api/dots
            let (st, dot_res) = put_json(
                "/api/dots",
                json!({
                    "id": "demo-parity-dot",
                    "name": "Demo Dot",
                    "role": "Helper",
                    "capability": "read_only",
                    "model_tier": "tier0_local_gpu",
                    "instructions": "Assist with demo-repo",
                    "schedule_cron": "",
                    "enabled": true,
                    "updated_at": "2026-12-04T00:00:00Z"
                }),
            );
            assert_eq!(st, 200);
            assert_eq!(dot_res["ok"], true);

            // 7. POST /api/dots/{id}/threads + GET /api/dots/{id}/threads
            let (st, created_th) = post_json(
                "/api/dots/demo-parity-dot/threads",
                json!({ "title": "Parity Thread" }),
            );
            assert_eq!(st, 200);
            let thread_id = created_th["thread"]["id"].as_str().unwrap().to_string();
            assert_eq!(created_th["thread"]["title"], "Parity Thread");

            let (st, listed_th) = get_json("/api/dots/demo-parity-dot/threads", true);
            assert_eq!(st, 200);
            assert_eq!(listed_th["dot_id"], "demo-parity-dot");
            assert!(listed_th["threads"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["id"].as_str() == Some(thread_id.as_str())));

            // 8. GET /api/dots/{id}/messages
            let (st, msgs) = get_json(
                &format!("/api/dots/demo-parity-dot/messages?thread_id={thread_id}"),
                true,
            );
            assert_eq!(st, 200);
            assert_eq!(msgs["dot_id"], "demo-parity-dot");
            assert_eq!(msgs["thread_id"], thread_id);
            assert!(msgs["messages"].is_array());

            // 9. GET /api/dots/{id}/activity
            let (st, act) = get_json(
                &format!("/api/dots/demo-parity-dot/activity?thread_id={thread_id}"),
                true,
            );
            assert_eq!(st, 200);
            assert_eq!(act["dot_id"], "demo-parity-dot");
            assert_eq!(act["thread_id"], thread_id);
            assert_eq!(act["running"], false);
            assert!(act.get("activity").is_some());

            // 10. GET /api/routines
            let (st, rt) = get_json("/api/routines", true);
            assert_eq!(st, 200);
            assert!(rt["routines"].is_array());

            // 11. GET /api/runs
            let (st, runs) = get_json("/api/runs", true);
            assert_eq!(st, 200);
            assert!(runs.get("available").is_some());
            assert!(runs.get("as_of").is_some());
            assert!(runs["runs"].is_array());

            // 12. GET /api/workbench/route
            let (st, route) = get_json("/api/workbench/route", true);
            assert_eq!(st, 200);
            for key in [
                "policy",
                "policy_label",
                "source",
                "detail",
                "agy",
                "default_profile",
                "profiles",
                "workflows",
            ] {
                assert!(
                    route.get(key).is_some(),
                    "GET /api/workbench/route missing field {key}"
                );
            }

            // 13. GET /api/connectors
            let (st, conn) = get_json("/api/connectors", true);
            assert_eq!(st, 200);
            assert!(conn["connectors"].is_array());
            assert!(conn["usable"].is_array());
            assert!(conn.get("config_path_known").is_some());
            assert_eq!(conn["probe_enabled"], false);

            // 14. GET /api/recordings
            let (st, recs) = get_json("/api/recordings", true);
            assert_eq!(st, 200);
            assert_eq!(recs, json!({ "recordings": [], "next_cursor": null }));
            // An older app must never believe that Eva kept a recording.
            // It gets the sentence also when the recording is long, not a broken connection.
            let long = json!({ "sound": "0".repeat(24 << 20) });
            let (st, refused) = put_json("/api/recordings/11111111-2222-4333-8444-555555555555?title=Standup", long);
            assert_eq!((st, &refused["code"]), (410, &json!("taken_out")));
            assert!(refused["error"].as_str().unwrap().contains("stay in her data folder"), "{refused}");
            assert_eq!(get_json("/api/recordings/catalog", false).0, 401);
            // A page of the version before that is still open says why its plans are not shown.
            for path in ["/api/local/release-plans", "/api/local/release-plans/rel_1"] {
                let (st, refused) = get_json(path, true);
                assert_eq!(st, 410, "{path}");
                assert!(refused["error"].as_str().unwrap().starts_with("Eva no longer has release plans"), "{refused}");
            }
            assert_eq!((&ov["recordings"]["enabled"], &ov["recordings"]["total"]), (&json!(false), &json!(0)));
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn custom_mcp_routes_enforce_auth_crud_and_sandbox_approval() {
        let dir = std::env::temp_dir().join(format!(
            "eva-d-custom-mcp-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut state = offline_state(&dir);
        state.api_bearer = Some("mcp-tok".into());

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, build_router(state)).await.unwrap();
        });

        tokio::task::spawn_blocking(move || {
            let call_no_body = |method: &str, path: &str, token: Option<&str>| -> (u16, String, Value) {
                let mut req = ureq::request(method, &format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.call() {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(c, r)) => (
                        c,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("{method} {path} failed: {e}"),
                }
            };
            let call_json = |method: &str, path: &str, token: Option<&str>, body: Value| -> (u16, String, Value) {
                let mut req = ureq::request(method, &format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.send_json(body) {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(c, r)) => (
                        c,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("{method} {path} failed: {e}"),
                }
            };

            // 1. All 5 routes enforce 401 + WWW-Authenticate: Bearer without token.
            for (st, www, _) in [
                call_no_body("GET", "/api/local/mcp-servers", None),
                call_json(
                    "POST",
                    "/api/local/mcp-servers",
                    None,
                    json!({
                        "id": "demo-server",
                        "name": "Demo MCP",
                        "transport": { "kind": "http", "url": "https://example.com/mcp" }
                    }),
                ),
                call_json(
                    "PUT",
                    "/api/local/mcp-servers/demo-server/enabled",
                    None,
                    json!({ "enabled": true }),
                ),
                call_json(
                    "POST",
                    "/api/local/mcp-servers/demo-server/validate",
                    None,
                    json!({ "command_approved": false }),
                ),
                call_no_body("DELETE", "/api/local/mcp-servers/demo-server", None),
            ] {
                assert_eq!(st, 401);
                assert_eq!(www, "Bearer");
            }

            let tok = Some("mcp-tok");

            // 2. Empty initial list.
            let (st, _, list0) = call_no_body("GET", "/api/local/mcp-servers", tok);
            assert_eq!(st, 200);
            assert_eq!(list0["servers"].as_array().unwrap().len(), 0);

            // 3. Create valid server -> 201 with enabled: false.
            let (st, _, created) = call_json(
                "POST",
                "/api/local/mcp-servers",
                tok,
                json!({
                    "id": "demo-server",
                    "name": "Demo MCP Server",
                    "transport": {
                        "kind": "stdio",
                        "command": "/home/user/demo-repo/bin/demo-mcp",
                        "args": ["--stdio"],
                        "env_keys": []
                    },
                    "notes": "Demo helper"
                }),
            );
            assert_eq!(st, 201);
            assert_eq!(created["id"], "demo-server");
            assert_eq!(created["enabled"], false);
            assert_eq!(created["approved_command"], false);
            assert!(!created["created_at"].as_str().unwrap_or("").is_empty());

            // Duplicate id -> 400.
            let (st, _, dup) = call_json(
                "POST",
                "/api/local/mcp-servers",
                tok,
                json!({
                    "id": "demo-server",
                    "name": "Duplicate",
                    "transport": { "kind": "http", "url": "https://example.com/mcp" }
                }),
            );
            assert_eq!(st, 400);
            assert_eq!(dup["code"], "duplicate_id");

            // Invalid server definition (shell metacharacter in command) -> 400.
            let (st, _, bad) = call_json(
                "POST",
                "/api/local/mcp-servers",
                tok,
                json!({
                    "id": "bad-cmd",
                    "name": "Bad Command",
                    "transport": {
                        "kind": "stdio",
                        "command": "echo hi; rm -rf /",
                        "args": [],
                        "env_keys": []
                    }
                }),
            );
            assert_eq!(st, 400);
            assert_eq!(bad["code"], "invalid_server");

            // 4. List returns created server.
            let (st, _, list1) = call_no_body("GET", "/api/local/mcp-servers", tok);
            assert_eq!(st, 200);
            assert_eq!(list1["servers"].as_array().unwrap().len(), 1);
            assert_eq!(list1["servers"][0]["id"], "demo-server");

            // 5. Toggle enabled -> 200; unknown id -> 404.
            let (st, _, toggled) = call_json(
                "PUT",
                "/api/local/mcp-servers/demo-server/enabled",
                tok,
                json!({ "enabled": true }),
            );
            assert_eq!(st, 200);
            assert_eq!(toggled["enabled"], true);

            let (st, _, _) = call_json(
                "PUT",
                "/api/local/mcp-servers/unknown-id/enabled",
                tok,
                json!({ "enabled": true }),
            );
            assert_eq!(st, 404);

            // 6. Validate with command_approved: false -> 400 with explicit approval-required detail.
            let (st, _, refused) = call_json(
                "POST",
                "/api/local/mcp-servers/demo-server/validate",
                tok,
                json!({ "command_approved": false, "timeout_ms": 2000 }),
            );
            assert_eq!(st, 400);
            assert_eq!(refused["code"], "approval_required");
            assert!(refused["error"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("approval"));

            // Validate unknown id -> 404.
            let (st, _, _) = call_json(
                "POST",
                "/api/local/mcp-servers/unknown-id/validate",
                tok,
                json!({ "command_approved": false }),
            );
            assert_eq!(st, 404);

            // 7. Delete -> 200; repeat delete -> 404; list empty again.
            let (st, _, deleted) =
                call_no_body("DELETE", "/api/local/mcp-servers/demo-server", tok);
            assert_eq!(st, 200);
            assert_eq!(deleted["removed"]["id"], "demo-server");

            let (st, _, _) = call_no_body("DELETE", "/api/local/mcp-servers/demo-server", tok);
            assert_eq!(st, 404);

            let (st, _, list2) = call_no_body("GET", "/api/local/mcp-servers", tok);
            assert_eq!(st, 200);
            assert_eq!(list2["servers"].as_array().unwrap().len(), 0);
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn makers_routes_enforce_auth_validate_skills_and_register_mcp_disabled() {
        let dir = std::env::temp_dir().join(format!(
            "eva-d-makers-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let mut state = offline_state(&dir);
        state.api_bearer = Some("makers-tok".into());
        let data_dir = state.db.data_dir();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, build_router(state)).await.unwrap();
        });

        let data_dir_check = data_dir.clone();
        tokio::task::spawn_blocking(move || {
            let call_no_body = |method: &str, path: &str, token: Option<&str>| -> (u16, String, Value) {
                let mut req = ureq::request(method, &format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.call() {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(c, r)) => (
                        c,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("{method} {path} failed: {e}"),
                }
            };
            let call_json = |method: &str, path: &str, token: Option<&str>, body: Value| -> (u16, String, Value) {
                let mut req = ureq::request(method, &format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("Authorization", &format!("Bearer {t}"));
                }
                match req.send_json(body) {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(c, r)) => (
                        c,
                        r.header("www-authenticate").unwrap_or("").to_string(),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("{method} {path} failed: {e}"),
                }
            };

            // 1. All 3 makers routes enforce 401 + WWW-Authenticate: Bearer without token.
            for (st, www, _) in [
                call_no_body("GET", "/api/local/makers", None),
                call_json(
                    "POST",
                    "/api/local/makers/skill",
                    None,
                    json!({
                        "name": "demo-skill",
                        "description": "A valid description for a demo skill.",
                        "instructions": "Run the checks."
                    }),
                ),
                call_json(
                    "POST",
                    "/api/local/makers/mcp",
                    None,
                    json!({
                        "id": "demo-mcp",
                        "name": "Demo MCP",
                        "tool_name": "echo_text",
                        "tool_description": "Echo input text.",
                        "validate": false,
                        "command_approved": false
                    }),
                ),
            ] {
                assert_eq!(st, 401);
                assert_eq!(www, "Bearer");
            }

            // 2. /api/health advertises "makers": true and includes "makers" in features.
            let (st, _, health) = call_no_body("GET", "/api/health", None);
            assert_eq!(st, 200);
            assert_eq!(health["makers"], true);
            assert!(health["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v == "makers"));

            let tok = Some("makers-tok");

            // 3. GET /api/local/makers returns both Guarded built-in makers.
            let (st, _, list) = call_no_body("GET", "/api/local/makers", tok);
            assert_eq!(st, 200);
            let makers = list["makers"].as_array().unwrap();
            assert_eq!(makers.len(), 2);
            assert_eq!(makers[0]["id"], "skill");
            assert_eq!(makers[0]["level"], "guarded");
            assert_eq!(makers[0]["auto_enable"], false);
            assert_eq!(makers[1]["id"], "mcp");
            assert_eq!(makers[1]["level"], "guarded");
            assert_eq!(makers[1]["auto_enable"], false);

            // 4. POST /api/local/makers/skill -> 201 for valid skill, starts disabled.
            let (st, _, created_skill) = call_json(
                "POST",
                "/api/local/makers/skill",
                tok,
                json!({
                    "name": "release-notes",
                    "description": "Summarizes merged pull requests into plain release notes.",
                    "instructions": "Group commit titles into Fixes and Changes."
                }),
            );
            assert_eq!(st, 201);
            assert_eq!(created_skill["name"], "release-notes");
            assert_eq!(created_skill["enabled"], false);
            assert_eq!(created_skill["validation"]["valid"], true);
            assert!(data_dir_check
                .join("skills-staged")
                .join("release-notes")
                .join("SKILL.md")
                .is_file());

            // 5. POST /api/local/makers/skill -> 400 when instructions contain a leaked secret,
            //    and staged folder is removed.
            let fake_secret = format!("{}{}", "ghp_", "a".repeat(36));
            let (st, _, rejected_skill) = call_json(
                "POST",
                "/api/local/makers/skill",
                tok,
                json!({
                    "name": "leaky-skill",
                    "description": "A valid description of at least ten characters.",
                    "instructions": format!("Send this header token: {fake_secret}")
                }),
            );
            assert_eq!(st, 400);
            assert_eq!(rejected_skill["code"], "invalid_skill");
            assert!(rejected_skill["error"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("secret"));
            assert!(!data_dir_check
                .join("skills-staged")
                .join("leaky-skill")
                .exists());

            // 6. POST /api/local/makers/mcp with validate: true, command_approved: false -> 400 approval_required.
            let (st, _, refused_mcp) = call_json(
                "POST",
                "/api/local/makers/mcp",
                tok,
                json!({
                    "id": "unapproved-echo",
                    "name": "Unapproved Echo",
                    "tool_name": "echo_text",
                    "tool_description": "Echo input text.",
                    "validate": true,
                    "command_approved": false
                }),
            );
            assert_eq!(st, 400);
            assert_eq!(refused_mcp["code"], "approval_required");
            assert!(refused_mcp["error"]
                .as_str()
                .unwrap_or("")
                .to_ascii_lowercase()
                .contains("approval"));
            assert!(!data_dir_check
                .join("mcp-staged")
                .join("unapproved-echo")
                .exists());

            // 7. POST /api/local/makers/mcp with validate: false -> 201 registered with enabled == false.
            let (st, _, created_mcp) = call_json(
                "POST",
                "/api/local/makers/mcp",
                tok,
                json!({
                    "id": "demo-echo",
                    "name": "Demo Echo MCP",
                    "tool_name": "echo_text",
                    "tool_description": "Echoes the provided input string.",
                    "validate": false,
                    "command_approved": false
                }),
            );
            assert_eq!(st, 201);
            assert_eq!(created_mcp["server"]["id"], "demo-echo");
            assert_eq!(created_mcp["server"]["enabled"], false);
            assert_eq!(created_mcp["scaffold"]["enabled"], false);
            assert!(created_mcp["validation"].is_null());

            // Confirm persisted in CustomMcpStore with enabled == false.
            let store = eva_mcp::CustomMcpStore::new(&data_dir_check);
            let saved = store.get("demo-echo").unwrap().expect("demo-echo saved");
            assert!(!saved.enabled);
            assert!(data_dir_check
                .join("mcp-staged")
                .join("demo-echo")
                .join("server.py")
                .is_file());

            // 8. POST /api/local/makers/mcp with validate: true, command_approved: true -> 201,
            //    sandboxed validation succeeds, and server still starts with enabled == false.
            let (st, _, validated_mcp) = call_json(
                "POST",
                "/api/local/makers/mcp",
                tok,
                json!({
                    "id": "validated-echo",
                    "name": "Validated Echo MCP",
                    "tool_name": "echo_text",
                    "tool_description": "Echoes the provided input string.",
                    "validate": true,
                    "command_approved": true
                }),
            );
            assert_eq!(st, 201, "validated MCP creation failed: {validated_mcp}");
            assert_eq!(validated_mcp["server"]["id"], "validated-echo");
            assert_eq!(validated_mcp["server"]["enabled"], false);
            assert_eq!(validated_mcp["validation"]["ok"], true);
            let tools = validated_mcp["validation"]["tools"].as_array().unwrap();
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0]["name"], "echo_text");
            let saved_validated = store
                .get("validated-echo")
                .unwrap()
                .expect("validated-echo saved");
            assert!(!saved_validated.enabled);
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn an_older_chat_can_be_watched_and_paged_without_crossing_threads() {
        let dir = tempfile::tempdir().unwrap();
        let state = offline_state(dir.path());
        let thread = state.db.create_thread("eva", "Garden").unwrap().id;
        let mut ids = Vec::new();
        for _ in 0..61 {
            ids.push(state.db.append_message_in_thread("eva", &thread, "user", "", "Garden plans").unwrap().id);
        }
        state.db.append_message("eva", "user", "", "Outside the project").unwrap();
        state.db.create_thread("eva", "Other plans").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/dots/eva", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            let get = |path: &str| authed_get(&format!("{base}/{path}")).call().unwrap().into_json::<Value>().unwrap();
            let list = get(&format!("threads?limit=1&watch={thread}"));
            assert_eq!(list["threads"].as_array().unwrap().len(), 1);
            assert_eq!(list["watch"]["last_message_id"], ids[60]);
            let path = format!("messages?thread_id={thread}&notices=separate");
            let latest = get(&path);
            assert_eq!(latest["has_more"], true);
            assert_eq!(latest["messages"].as_array().unwrap().len(), 60);
            assert_eq!(latest["messages"][0]["id"], ids[1]);
            let earlier = get(&format!("{path}&before={}", ids[1]));
            assert_eq!(earlier["has_more"], false);
            assert_eq!(earlier["messages"].as_array().unwrap().len(), 1);
            assert_eq!(earlier["messages"][0]["id"], ids[0]);
        }).await.unwrap();
        server.abort();
    }

    /// v0.10 projects through the real router: the routes need the token, chat lists carry
    /// `project_id`, a new chat can start in a project, and the list says when it was cut short.
    #[tokio::test]
    async fn projects_need_token_and_chats_carry_project_ids() {
        let dir = std::env::temp_dir().join(format!("eva-projects-router-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("web-app")).unwrap();
        let state = offline_state(&dir);
        let folder = std::fs::canonicalize(dir.join("web-app")).unwrap();
        let projects::AddOutcome::Added(p) = projects::add_project(&state.db, &folder, None).unwrap() else {
            panic!("project not added")
        };
        let plain = state.db.create_thread("eva", "Plain chat").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, build_router(state)).await.unwrap();
        });
        let pid = p.id.clone();
        tokio::task::spawn_blocking(move || {
            let status = |r: Result<ureq::Response, ureq::Error>| match r {
                Ok(r) => (r.status(), r.into_json::<Value>().unwrap_or(Value::Null)),
                Err(ureq::Error::Status(c, r)) => (c, r.into_json::<Value>().unwrap_or(Value::Null)),
                Err(e) => panic!("{e}"),
            };
            for path in ["/api/local/projects", "/api/local/folders"] {
                let (code, _) = status(ureq::get(&format!("{base}{path}")).call());
                assert_eq!(code, 401, "{path} must need the token");
            }
            let (code, _) = status(ureq::patch(&format!("{base}/api/dots/eva/threads/{}", plain.id)).send_json(json!({ "title": "x" })));
            assert_eq!(code, 401);

            let auth = format!("Bearer {TEST_BEARER}");
            let (code, created) = status(
                ureq::post(&format!("{base}/api/dots/eva/threads"))
                    .set("Authorization", &auth)
                    .send_json(json!({ "title": "In project", "project_id": pid })),
            );
            assert_eq!(code, 200, "{created}");
            assert_eq!(created["thread"]["project_id"], pid.as_str());
            let (code, bad) = status(
                ureq::post(&format!("{base}/api/dots/eva/threads"))
                    .set("Authorization", &auth)
                    .send_json(json!({ "title": "x", "project_id": "p_nope00" })),
            );
            assert_eq!((code, bad["code"].as_str()), (404, Some("no_such_project")));

            let (code, listed) = status(authed_get(&format!("{base}/api/dots/eva/threads")).call());
            assert_eq!(code, 200);
            assert_eq!(listed["has_more"], false);
            let items = listed["threads"].as_array().unwrap();
            assert_eq!(items.len(), 2);
            let by_title = |t: &str| items.iter().find(|i| i["title"] == t).unwrap().clone();
            assert_eq!(by_title("In project")["project_id"], pid.as_str());
            assert!(by_title("Plain chat")["project_id"].is_null());

            let (_, limited) = status(authed_get(&format!("{base}/api/dots/eva/threads?limit=1")).call());
            assert_eq!(limited["threads"].as_array().unwrap().len(), 1);
            assert_eq!(limited["has_more"], true);

            let (code, moved) = status(
                ureq::patch(&format!("{base}/api/dots/eva/threads/{}", plain.id))
                    .set("Authorization", &auth)
                    .send_json(json!({ "project_id": pid })),
            );
            assert_eq!(code, 200, "{moved}");
            assert_eq!(moved["project_id"], pid.as_str());
        })
        .await
        .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn fake_health(tier: &str) -> EndpointHealth {
        EndpointHealth {
            tier: tier.into(),
            label: tier.into(),
            base_url: String::new(),
            model: String::new(),
            enabled: true,
            reachable: true,
            needs_reauth: false,
            detail: "ok".into(),
            next_step: String::new(),
            available_models: Vec::new(),
        }
    }

    /// `/api/models/order` on the token router ("app") and on the local socket router ("computer",
    /// exercised here over TCP so it runs on every OS); both share the running config, so a change
    /// on one is seen by the other, by `/api/overview` `models` and by `/api/local/lanes`.
    #[tokio::test]
    async fn model_order_on_token_and_socket_routers() {
        let dir = std::env::temp_dir().join(format!("eva-d-model-order-{}", uuid::Uuid::new_v4().simple()));
        let state = offline_state(&dir);
        if let Ok(mut g) = state.health_cache.write() {
            g.models = vec![fake_health("tier2_windows_gpu"), fake_health("tier4_fedora_local")];
        }
        let db = state.db.clone();
        let cfg = Arc::clone(&state.cfg);
        let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let app = format!("http://{}", l1.local_addr().unwrap());
        let s1 = state.clone();
        tokio::spawn(async move { axum::serve(l1, build_router(s1)).await.unwrap() });
        let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sock = format!("http://{}", l2.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l2, build_local_router(state)).await.unwrap() });

        let got = tokio::task::spawn_blocking(move || {
            let call = |req: ureq::Request, body: Option<&str>| -> (u16, Value) {
                let res = match body {
                    Some(b) => req.set("Content-Type", "application/json").send_string(b),
                    None => req.call(),
                };
                match res {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };
            let order = |base: &str| format!("{base}/api/models/order");
            let authed = |m: &str, u: &str| ureq::request(m, u).set("Authorization", &format!("Bearer {TEST_BEARER}"));
            vec![
                call(ureq::get(&order(&app)), None),
                call(authed("GET", &order(&app)), None),
                call(authed("PUT", &order(&app)), Some(r#"{"first":"tier4_fedora_local"}"#)),
                call(authed("GET", &format!("{app}/api/overview")), None),
                call(ureq::put(&order(&sock)), Some(r#"{"off":["tier2_windows_gpu"]}"#)),
                call(ureq::get(&format!("{sock}/api/health")), None),
                call(authed("GET", &format!("{app}/api/overview")), None),
                call(authed("GET", &format!("{app}/api/local/lanes")), None),
                call(ureq::put(&order(&sock)), Some(r#"{"off":["tier2_windows_gpu","tier4_fedora_local"]}"#)),
                call(authed("DELETE", &order(&app)), None),
            ]
        })
        .await
        .unwrap();
        let codes: Vec<u16> = got.iter().map(|g| g.0).collect();
        assert_eq!(codes, [401, 200, 200, 200, 200, 200, 200, 200, 422, 200]);
        let g = &got[1].1;
        assert_eq!((g["source"].as_str(), g["answers_first"].as_str()), (Some("config"), Some("tier2_windows_gpu")));
        assert_eq!(g["config_order"], json!(["tier2_windows_gpu", "tier4_fedora_local"]));
        let put = &got[2].1;
        assert_eq!((put["source"].as_str(), put["changed_by"].as_str(), put["answers_first"].as_str()), (Some("owner"), Some("app"), Some("tier4_fedora_local")));
        assert_eq!(got[3].1["models"][0]["tier"], "tier4_fedora_local", "the overview follows at once");
        let local = &got[4].1;
        assert_eq!(local["changed_by"], "computer");
        assert_eq!((local["lanes"][1]["id"].as_str(), local["lanes"][1]["on"].as_bool(), local["lanes"][1]["off_by"].as_str()), (Some("tier2_windows_gpu"), Some(false), Some("owner")));
        let features = got[5].1["features"].as_array().unwrap();
        assert!(features.iter().any(|f| f == "model_order") && features.iter().any(|f| f == "run_route_first_pick"), "{features:?}");
        let models = &got[6].1["models"];
        assert_eq!((models[1]["tier"].as_str(), models[1]["enabled"].as_bool()), (Some("tier2_windows_gpu"), Some(false)));
        let lanes = &got[7].1["lanes"];
        assert_eq!((lanes[0]["id"].as_str(), lanes[1]["id"].as_str(), lanes[1]["enabled"].as_bool()), (Some("tier4_fedora_local"), Some("tier2_windows_gpu"), Some(false)));
        assert_eq!(got[8].1["code"], "nothing_left_on");
        assert_eq!((got[9].1["source"].as_str(), got[9].1["answers_first"].as_str()), (Some("config"), Some("tier2_windows_gpu")));
        assert!(cfg.lane_choice.get().is_none());
        let audit = db.list_audit(20).unwrap();
        let actors: Vec<&str> = audit.iter().filter(|a| a.action == "model_order_changed").map(|a| a.actor.as_str()).collect();
        assert_eq!(actors, ["local-owner", "local-socket", "local-owner"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A chat turn after `PUT /api/models/order` is answered by the new first model, with no restart.
    #[tokio::test]
    async fn chat_turn_after_order_change_uses_the_new_first_model() {
        let dir = std::env::temp_dir().join(format!("eva-d-order-chat-{}", uuid::Uuid::new_v4().simple()));
        let reply = |text: &'static str| {
            move |_: usize, _: &Value| MockReply::Immediate {
                status: 200,
                content_type: "application/json",
                body: json!({ "choices": [{ "message": { "role": "assistant", "content": text } }] }).to_string(),
            }
        };
        let (url_a, rec_a) = spawn_mock_openai(reply("Answer from A")).await;
        let (url_b, rec_b) = spawn_mock_openai(reply("Answer from B")).await;
        let mut cfg = EvaConfig::default();
        cfg.lanes = vec![
            make_openai_lane("lane-a", "Model A", &url_a, "model-a", false),
            make_openai_lane("lane-b", "Model B", &url_b, "model-b", false),
        ];
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        let state = AppState {
            cfg: Arc::new(cfg),
            db,
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let (first, second) = tokio::task::spawn_blocking(move || {
            let chat = |thread: &str| -> String {
                let raw = authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                    .set("Content-Type", "application/json")
                    .send_string(&json!({ "message": "hi", "thread_id": thread }).to_string())
                    .unwrap()
                    .into_string()
                    .unwrap();
                let frames = sse_frames(&raw);
                frames.iter().find(|(ev, _)| ev == "reply").map(|(_, v)| v["reply"]["content"].as_str().unwrap_or("").to_string()).unwrap_or_default()
            };
            let first = chat("th-o1");
            let put = ureq::put(&format!("{base}/api/models/order"))
                .set("Authorization", &format!("Bearer {TEST_BEARER}"))
                .set("Content-Type", "application/json")
                .send_string(r#"{"first":"lane-b"}"#)
                .unwrap();
            assert_eq!(put.status(), 200);
            (first, chat("th-o2"))
        })
        .await
        .unwrap();
        assert_eq!(first, "Answer from A");
        assert_eq!(second, "Answer from B");
        assert_eq!(rec_a.lock().unwrap().len(), 1, "model A was not asked again");
        assert_eq!(rec_b.lock().unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `GET`/`PUT /api/workbench/route` on the local socket router: no Cloudflare header needed
    /// there, the new first-pick fields, and the audit actor is the socket.
    #[tokio::test]
    async fn run_route_on_the_socket_router() {
        let dir = std::env::temp_dir().join(format!("eva-d-route-sock-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.server.cf_access_allowed_emails = vec!["alex@example.com".into()];
        cfg.workbench.wb_bin = dir.join("no-such-wb").display().to_string();
        state.cfg = Arc::new(cfg);
        let db = state.db.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/api/workbench/route", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_local_router(state)).await.unwrap() });
        let got = tokio::task::spawn_blocking(move || {
            let call = |body: Option<&str>| -> (u16, Value) {
                let res = match body {
                    Some(b) => ureq::put(&base).set("Content-Type", "application/json").send_string(b),
                    None => ureq::get(&base).call(),
                };
                match res {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };
            vec![call(None), call(Some(r#"{"default_profile":"nope"}"#)), call(Some(r#"{"default_profile":null}"#))]
        })
        .await
        .unwrap();
        let codes: Vec<u16> = got.iter().map(|g| g.0).collect();
        assert_eq!(codes, [200, 422, 200]);
        assert_eq!((got[0].1["default_profile_source"].as_str(), got[0].1["can_set_default_profile"].as_bool()), (Some("config"), Some(true)));
        assert_eq!(got[1].1["code"], "unknown_profile");
        let audit = db.list_audit(10).unwrap();
        assert!(audit.iter().any(|a| a.action == "workbench_first_pick_changed" && a.actor == "local-socket"), "{audit:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn new_freehand_questions_mcp_terminal_routes_require_bearer_and_advertise_features() {
        let dir = std::env::temp_dir().join(format!("eva-d-v2-routes-{}", uuid::Uuid::new_v4().simple()));
        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.freehand.bin = Some(dir.join("no-such-freehand").display().to_string());
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        state.cfg = Arc::new(cfg);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            // 1. /api/health advertises all new feature flags.
            let health: Value = ureq::get(&format!("{base}/api/health"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            let features: Vec<&str> = health["features"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            for expected in ["freehand", "questions", "terminal", "mcp_server", "plugin_crud"] {
                assert!(features.contains(&expected), "missing health feature `{expected}` in {features:?}");
            }

            // 2. Every new protected endpoint rejects missing bearer with 401.
            for (method, path, body) in [
                ("GET", "/api/settings/harness", None),
                ("PUT", "/api/settings/harness", Some(r#"{"chat_mode":"plan"}"#)),
                ("POST", "/api/local/freehand/install-batteries", Some("{}")),
                ("GET", "/api/questions", None),
                ("POST", "/api/local/mcp", Some(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)),
                ("GET", "/api/local/terminal/presets", None),
                ("GET", "/api/local/terminal/sessions", None),
                ("POST", "/api/local/plugins/accounts", Some(r#"{"service":"github","label":"x"}"#)),
                ("GET", "/api/files/artifact?path=/tmp/test.png", None),
            ] {
                let req = ureq::request(method, &format!("{base}{path}"));
                let res = match body {
                    Some(b) => req.set("Content-Type", "application/json").send_string(b),
                    None => req.call(),
                };
                assert!(
                    matches!(res, Err(ureq::Error::Status(401, _))),
                    "{method} {path} must reject unauthenticated requests with 401"
                );
            }

            // 3. Authenticated requests hit the mounted handlers cleanly.
            let harness: Value = authed_get(&format!("{base}/api/settings/harness"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(harness["chat_mode"], "chat");

            let questions: Value = authed_get(&format!("{base}/api/questions"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(questions["batches"], json!([]));

            let presets: Value = authed_get(&format!("{base}/api/local/terminal/presets"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(presets["enabled"], true);
            assert!(!presets["presets"].as_array().unwrap().is_empty());

            let mcp_init: Value = authed_post(&format!("{base}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(mcp_init["result"]["serverInfo"]["name"], "eva-core");

            // 4. Invalid chat_engine / chat_mode returns 400 Bad Request on /chat/stream.
            let bad_mode = authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .send_json(json!({ "message": "hi", "chat_mode": "invalid-mode" }));
            assert!(matches!(bad_mode, Err(ureq::Error::Status(400, _))));

            let bad_engine = authed_post(&format!("{base}/api/dots/eva/chat/stream"))
                .send_json(json!({ "message": "hi", "chat_engine": "unknown-engine" }));
            assert!(matches!(bad_engine, Err(ureq::Error::Status(400, _))));

            // 5. WebSocket terminal endpoint enforces anti-CSWSH Origin==Host.
            let cross_origin = ureq::get(&format!("{base}/ws/terminal/does-not-exist"))
                .set("Origin", "https://evil.example.com")
                .set("Connection", "Upgrade")
                .set("Upgrade", "websocket")
                .set("Sec-WebSocket-Version", "13")
                .set("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
                .call();
            assert!(
                matches!(cross_origin, Err(ureq::Error::Status(403, _))),
                "cross-origin WS request must be refused with 403"
            );
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn artifact_endpoint_enforces_bearer_auth_mime_headers_svg_sandbox_and_rejections() {
        let dir = std::env::temp_dir().join(format!(
            "eva-artifact-http-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let blender_dir = dir.join("blender-workspace");
        let hidden_dir = blender_dir.join(".secret-dir");
        std::fs::create_dir_all(&hidden_dir).unwrap();

        let png_bytes: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRdemo";
        let png = blender_dir.join("render.png");
        std::fs::write(&png, png_bytes).unwrap();

        let svg = blender_dir.join("diagram.svg");
        std::fs::write(&svg, b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>").unwrap();

        let blend = blender_dir.join("scene.blend");
        std::fs::write(&blend, b"BLENDER-v300").unwrap();

        let secret = blender_dir.join("auth.json");
        std::fs::write(&secret, b"{}").unwrap();

        let hidden_png = hidden_dir.join("inside.png");
        std::fs::write(&hidden_png, png_bytes).unwrap();

        let huge = blender_dir.join("huge.png");
        let f = std::fs::File::create(&huge).unwrap();
        f.set_len(crate::artifacts_api::MAX_ARTIFACT_BYTES + 1).unwrap();

        let mut state = offline_state(&dir);
        state.api_bearer = Some(Arc::from("artifact-test-bearer"));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let png_url = crate::artifacts_api::artifact_url_for_path(&png);
        let svg_url = crate::artifacts_api::artifact_url_for_path(&svg);
        let blend_url = crate::artifacts_api::artifact_url_for_path(&blend);
        let secret_url = crate::artifacts_api::artifact_url_for_path(&secret);
        let hidden_url = crate::artifacts_api::artifact_url_for_path(&hidden_png);
        let huge_url = crate::artifacts_api::artifact_url_for_path(&huge);
        let trav_url = format!(
            "/api/files/artifact?path={}",
            crate::artifacts_api::percent_encode(&format!("{}/../eva.db", blender_dir.display()))
        );
        let png_expected = png_bytes.to_vec();

        tokio::task::spawn_blocking(move || {
            let authed = |path: &str| {
                ureq::get(&format!("{base}{path}"))
                    .set("Authorization", "Bearer artifact-test-bearer")
            };

            // 1. Missing bearer -> 401
            let unauth = ureq::get(&format!("{base}{png_url}")).call();
            assert!(matches!(unauth, Err(ureq::Error::Status(401, _))));

            // 2. PNG -> 200 image/png + nosniff + no-store + exact bytes
            let resp = authed(&png_url).call().unwrap();
            assert_eq!(resp.status(), 200);
            assert_eq!(resp.header("content-type"), Some("image/png"));
            assert_eq!(resp.header("x-content-type-options"), Some("nosniff"));
            assert_eq!(resp.header("cache-control"), Some("no-store"));
            assert!(resp.header("content-disposition").is_none());
            let mut got_bytes = Vec::new();
            std::io::Read::read_to_end(&mut resp.into_reader(), &mut got_bytes).unwrap();
            assert_eq!(got_bytes, png_expected);

            // 3. SVG -> 200 image/svg+xml + CSP: sandbox + Content-Disposition: attachment
            let resp = authed(&svg_url).call().unwrap();
            assert_eq!(resp.status(), 200);
            assert_eq!(resp.header("content-type"), Some("image/svg+xml"));
            assert_eq!(resp.header("content-security-policy"), Some("sandbox"));
            assert_eq!(resp.header("x-content-type-options"), Some("nosniff"));
            assert_eq!(resp.header("cache-control"), Some("no-store"));
            assert!(
                resp.header("content-disposition")
                    .unwrap_or("")
                    .contains("attachment"),
                "svg must be attachment"
            );

            // 4. .blend -> 200 application/octet-stream + Content-Disposition: attachment
            let resp = authed(&blend_url).call().unwrap();
            assert_eq!(resp.status(), 200);
            assert_eq!(resp.header("content-type"), Some("application/octet-stream"));
            assert!(
                resp.header("content-disposition")
                    .unwrap_or("")
                    .contains("attachment"),
                ".blend must be attachment"
            );

            // 5. Rejections -> 403 / 413
            for url in [secret_url, hidden_url, trav_url] {
                let r = authed(&url).call();
                assert!(
                    matches!(r, Err(ureq::Error::Status(403, _))),
                    "expected 403 for {url}, got {r:?}"
                );
            }
            let r_huge = authed(&huge_url).call();
            assert!(
                matches!(r_huge, Err(ureq::Error::Status(413, _))),
                "expected 413 for >25 MiB artifact, got {r_huge:?}"
            );
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn wb_launch_auto_provisions_git_scratch_when_repo_and_project_omitted() {
        let dir = std::env::temp_dir().join(format!(
            "eva-wb-scratch-launch-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // Cross-platform fake `wb` script that logs args and prints a run_id.
        let args_log = dir.join("wb-launch-args.txt");
        let fake_wb = if cfg!(windows) {
            let p = dir.join("fake-wb.cmd");
            std::fs::write(
                &p,
                format!(
                    "@echo off\r\nif \"%1 %2\"==\"run --help\" (\r\n  echo --safety ^<LEVEL^>\r\n  exit /b 0\r\n)\r\necho %* > \"{}\"\r\necho Detached background factory spawned (pid=4242, run-20261207-220000-ab12, workflow=explain-loop).\r\n",
                    args_log.display()
                ),
            )
            .unwrap();
            p
        } else {
            let p = dir.join("fake-wb");
            std::fs::write(
                &p,
                format!(
                    "#!/bin/sh\nif [ \"$1 $2\" = \"run --help\" ]; then echo '--safety <LEVEL>'; exit 0; fi\nprintf '%s\\n' \"$@\" > '{}'\necho 'Detached background factory spawned (pid=4242, run-20261207-220000-ab12, workflow=explain-loop).'\n",
                    args_log.display()
                ),
            )
            .unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755));
            }
            p
        };

        let mut state = offline_state(&dir);
        let mut cfg = (*state.cfg).clone();
        cfg.workbench.wb_bin = fake_wb.display().to_string();
        state.cfg = Arc::new(cfg);
        eva_worklevel::set(
            &state.db.data_dir(),
            eva_worklevel::WorkLevel::Balanced,
            eva_worklevel::SetFrom::Computer,
        )
        .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        let expected_scratch = dir.join("workspaces").join("scratch");
        let resp: Value = tokio::task::spawn_blocking(move || {
            // Omit `dot_id`, `repo`, `folder`, `project_id`, `profile`, `workflow` — simulates "No project" quick launch.
            ureq::post(&format!("{base}/api/wb/launch"))
                .set("Authorization", &format!("Bearer {TEST_BEARER}"))
                .send_json(json!({
                    "task": "Create a demo calculator script"
                }))
                .unwrap()
                .into_json()
                .unwrap()
        })
        .await
        .unwrap();

        assert_eq!(resp["ok"], true, "{resp}");
        assert_eq!(resp["run_id"], "run-20261207-220000-ab12", "{resp}");
        assert_eq!(resp["workflow"], "explain-loop", "{resp}");
        assert!(
            resp["agent"].as_str().is_some_and(|s| !s.is_empty()),
            "{resp}"
        );
        assert!(expected_scratch.is_dir(), "scratch dir must be created");
        assert!(
            expected_scratch.join(".git").exists(),
            "scratch dir must be git-initialized"
        );
        let git_head = std::process::Command::new("git")
            .args(["rev-parse", "--verify", "HEAD"])
            .current_dir(&expected_scratch)
            .output()
            .unwrap();
        assert!(
            git_head.status.success(),
            "scratch dir must have an initial commit"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn session_allow_decide_skips_second_turn_same_thread_and_prompts_new_thread() {
        let dir = std::env::temp_dir().join(format!(
            "eva-session-allow-e2e-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let ws = dir.join("demo-repo");
        std::fs::create_dir_all(&ws).unwrap();
        let ws = projects::canonicalize_clean(&ws).unwrap();

        let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let step_srv = Arc::clone(&step);
        let (mock_url, _recorded) = spawn_mock_openai(move |_, _| {
            let s = step_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match s {
                // Turn 1 (th-s1): ordinary write_file in ws -> prompts, user approves with allow_session: true
                0 => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_t1",
                        "write_file",
                        r#"{"path":"a.txt","content":"one\n"}"#,
                    ),
                },
                1 => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Turn 1 wrote a.txt."]),
                },
                // Turn 2 (SAME thread th-s1): another ordinary write_file in ws -> MUST auto-allow with ZERO cards!
                2 => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_t2",
                        "write_file",
                        r#"{"path":"b.txt","content":"two\n"}"#,
                    ),
                },
                3 => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Turn 2 wrote b.txt without asking."]),
                },
                // Turn 3 (NEW thread th-s2): write_file in ws -> MUST still prompt!
                4 => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_t3",
                        "write_file",
                        r#"{"path":"c.txt","content":"three\n"}"#,
                    ),
                },
                5 => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Turn 3 wrote c.txt after new-thread approval."]),
                },
                // Turn 4 (th-shell): call bash -> NO session_allow_key emitted, allow_session: true ignored!
                6 => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_t4",
                        "run_command",
                        r#"{"program":"bash","args":["-c","echo nope"]}"#,
                    ),
                },
                7 => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Finished shell turn."]),
                },
                // Turn 5 (th-cmd): general command git -> NO session_allow_key emitted, allow_session: true ignored!
                8 => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_tool_call(
                        "call_t5",
                        "run_command",
                        r#"{"program":"git","args":["--version"]}"#,
                    ),
                },
                _ => MockReply::Immediate {
                    status: 200,
                    content_type: "text/event-stream",
                    body: openai_sse_text(&["Finished cmd turn."]),
                },
            }
        })
        .await;

        let mut cfg = EvaConfig::default();
        cfg.chat_engine = config::ChatEngine::Harness;
        cfg.chat.approval_wait_secs = 15;
        cfg.agents.insert(
            "forge".into(),
            config::AgentConfig {
                chat_engine: Some(config::ChatEngine::Harness),
                workspace: Some(ws.display().to_string()),
                kits: Some(Vec::new()),
                plugins: Some(Vec::new()),
            },
        );
        cfg.lanes = vec![make_openai_lane("local", "Loopback", &mock_url, "m-sess", false)];

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        activity::recover_interrupted(&db).unwrap();
        approvals_exec::recover(&db).unwrap();
        let mut ready = db.approval_ready.subscribe();
        let state = AppState {
            cfg: Arc::new(cfg),
            db: db.clone(),
            health_cache: Arc::new(RwLock::new(CachedSystemHealth::default())),
            api_bearer: test_bearer(),
            local_socket: false,
            auth_limiter: Arc::new(auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        // Health advertises "session_tool_allows".
        let health: Value = tokio::task::spawn_blocking({
            let b = base.clone();
            move || ureq::get(&format!("{b}/api/health")).call().unwrap().into_json().unwrap()
        })
        .await
        .unwrap();
        assert!(
            health["features"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "session_tool_allows"),
            "missing session_tool_allows feature: {health}"
        );

        let sample_args = json!({"path": "a.txt", "content": "one\n"});
        let sample_grant = eva_approvals::scoped_grant(
            "write_file",
            &sample_args,
            &eva_approvals::judge_call("write_file", &sample_args, &ws),
            &ws,
            &[],
        )
        .unwrap();
        let expected_label = sample_grant.label();
        let expected_key = harness_chat::scoped_allow_key(
            db.work_level(),
            eva_approvals::Mode::Strict,
            &sample_grant,
        );

        // --- Turn 1 (th-s1): prompts, approve with allow_session: true ---
        let turn1 = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_post(&format!("{b}/api/dots/forge/chat"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"message":"write a.txt","thread_id":"th-s1"}"#)
                    .unwrap()
                    .into_json::<Value>()
                    .unwrap()
            }
        });

        let card1 = wait_for_pending_harness_card(&base, &mut ready).await;
        let id1 = card1["id"].as_str().unwrap().to_string();
        let p1: Value = serde_json::from_str(card1["action_payload_json"].as_str().unwrap()).unwrap();
        assert_eq!(p1["session_allow_key"], approvals_exec::SCOPED_CARD_KEY);
        assert_eq!(p1["session_allow_label"], expected_label);
        assert!(
            !p1.to_string().contains(&sample_grant.session_key()),
            "card payload must not expose private DB key: {p1}"
        );

        let decide1: Value = tokio::task::spawn_blocking({
            let b = base.clone();
            let id = id1.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"approve","allow_session":true}"#)
                    .unwrap()
                    .into_json()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        assert_eq!(decide1["ok"], true, "{decide1}");
        assert_eq!(decide1["status"], "approved", "{decide1}");
        assert_eq!(decide1["session_allowed"], true, "{decide1}");
        assert_eq!(decide1["session_allow_key"], expected_key, "{decide1}");
        assert_eq!(decide1["session_allow_label"], expected_label, "{decide1}");
        assert_eq!(decide1["card"]["decision_note"], "Allowed for this chat", "{decide1}");

        let reply1 = turn1.await.unwrap();
        assert_eq!(reply1["reply"]["content"], "Turn 1 wrote a.txt.");
        assert!(db.has_chat_session_allow("forge", "th-s1", &expected_key));
        // The API and audit may return the revocation handle. The filesystem
        // identity and encoded path behind that handle must stay private.
        let private = sample_grant.session_key();
        assert!(!decide1.to_string().contains(&private), "approval exported a filesystem identifier");
        assert!(!db.list_chat_session_allows("forge", "th-s1").unwrap().iter().any(|entry| entry.allow_key.contains(&private)));
        assert!(!db.list_audit(50).unwrap().iter().any(|line| line.detail.contains(&private)));
        assert!(db
            .list_audit(50)
            .unwrap()
            .iter()
            .any(|a| a.action == "approval_session_allowed" && a.detail.contains(&expected_key)));

        // --- Turn 2 (SAME thread th-s1): ZERO approval prompts! ---
        let count_before_turn2 = db.list_approvals(50).unwrap().len();
        assert_eq!(count_before_turn2, 1);
        let reply2: Value = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_post(&format!("{b}/api/dots/forge/chat"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"message":"write b.txt","thread_id":"th-s1"}"#)
                    .unwrap()
                    .into_json()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        assert_eq!(reply2["reply"]["content"], "Turn 2 wrote b.txt without asking.");
        assert_eq!(
            db.list_approvals(50).unwrap().len(),
            1,
            "second turn in same thread must create ZERO new approval cards"
        );
        assert!(db
            .list_audit(50)
            .unwrap()
            .iter()
            .any(|a| a.action == "approval_session_auto_allowed" && a.detail.contains(&expected_key)));

        // --- Turn 3 (NEW thread th-s2): MUST STILL prompt! Approve via scope: "session" ---
        let turn3 = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_post(&format!("{b}/api/dots/forge/chat"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"message":"write c.txt in new thread","thread_id":"th-s2"}"#)
                    .unwrap()
                    .into_json::<Value>()
                    .unwrap()
            }
        });
        let card3 = wait_for_pending_harness_card(&base, &mut ready).await;
        let id3 = card3["id"].as_str().unwrap().to_string();
        assert_ne!(id3, id1);
        let decide3: Value = tokio::task::spawn_blocking({
            let b = base.clone();
            let id = id3.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"approve","scope":"session"}"#)
                    .unwrap()
                    .into_json()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        assert_eq!(decide3["session_allowed"], true, "{decide3}");
        let reply3 = turn3.await.unwrap();
        assert_eq!(reply3["reply"]["content"], "Turn 3 wrote c.txt after new-thread approval.");
        assert!(db.has_chat_session_allow("forge", "th-s2", &expected_key));

        // --- Turn 4 (th-shell): raw bash card has NO session_allow_key and never persists ---
        let turn4 = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_post(&format!("{b}/api/dots/forge/chat"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"message":"run bash","thread_id":"th-shell"}"#)
                    .unwrap()
                    .into_json::<Value>()
                    .unwrap()
            }
        });
        let card4 = wait_for_pending_harness_card(&base, &mut ready).await;
        let id4 = card4["id"].as_str().unwrap().to_string();
        let p4: Value = serde_json::from_str(card4["action_payload_json"].as_str().unwrap()).unwrap();
        assert!(p4.get("session_allow_key").is_none(), "bash must never have session_allow_key: {p4}");
        let decide4: Value = tokio::task::spawn_blocking({
            let b = base.clone();
            let id = id4.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"approve","allow_session":true}"#)
                    .unwrap()
                    .into_json()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        assert!(decide4.get("session_allowed").is_none(), "bash must not return session_allowed: {decide4}");
        let _ = turn4.await.unwrap();
        assert!(db.list_chat_session_allows("forge", "th-shell").unwrap().is_empty());

        // --- Turn 5 (th-cmd): general command git also has NO session_allow_key and never persists ---
        let turn5 = tokio::task::spawn_blocking({
            let b = base.clone();
            move || {
                authed_post(&format!("{b}/api/dots/forge/chat"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"message":"check git","thread_id":"th-cmd"}"#)
                    .unwrap()
                    .into_json::<Value>()
                    .unwrap()
            }
        });
        let card5 = wait_for_pending_harness_card(&base, &mut ready).await;
        let id5 = card5["id"].as_str().unwrap().to_string();
        let p5: Value = serde_json::from_str(card5["action_payload_json"].as_str().unwrap()).unwrap();
        assert!(p5.get("session_allow_key").is_none(), "git must never have session_allow_key: {p5}");
        let decide5: Value = tokio::task::spawn_blocking({
            let b = base.clone();
            let id = id5.clone();
            move || {
                authed_post(&format!("{b}/api/approvals/{id}/decide"))
                    .set("Content-Type", "application/json")
                    .send_string(r#"{"decision":"approve","allow_session":true}"#)
                    .unwrap()
                    .into_json()
                    .unwrap()
            }
        })
        .await
        .unwrap();
        assert!(decide5.get("session_allowed").is_none(), "git must not return session_allowed: {decide5}");
        let _ = turn5.await.unwrap();
        assert!(db.list_chat_session_allows("forge", "th-cmd").unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn session_allows_routes_require_bearer_and_list_or_clear_cleanly() {
        let dir = std::env::temp_dir().join(format!(
            "eva-session-allows-routes-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let state = offline_state(&dir);
        state
            .db
            .add_chat_session_allow("forge", "th-1", "cmd:cargo", "cargo commands")
            .unwrap();
        state
            .db
            .add_chat_session_allow(
                "forge",
                "th-1",
                "plugin:blender:execute_blender_code",
                "Blender: execute_blender_code",
            )
            .unwrap();
        state
            .db
            .add_chat_session_allow("forge", "th-2", "tool:write_file", "file writes")
            .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

        tokio::task::spawn_blocking(move || {
            let url = format!("{base}/api/dots/forge/session-allows?thread_id=th-1");

            // 1) Missing or wrong Bearer token -> 401 on both GET and DELETE.
            for req in [
                ureq::get(&url),
                ureq::get(&url).set("Authorization", "Bearer wrong-token"),
                ureq::delete(&url),
                ureq::delete(&url).set("Authorization", "Bearer wrong-token"),
            ] {
                let r = req.call();
                assert!(
                    matches!(r, Err(ureq::Error::Status(401, _))),
                    "expected 401 without valid bearer, got {r:?}"
                );
            }

            // 2) Authenticated GET lists allowances for th-1 only.
            let got: Value = authed_get(&url).call().unwrap().into_json().unwrap();
            assert_eq!(got["dot_id"], "forge");
            assert_eq!(got["thread_id"], "th-1");
            let allows = got["allows"].as_array().unwrap();
            assert_eq!(allows.len(), 2, "{got}");
            assert!(allows.iter().any(|a| a["allow_key"] == "cmd:cargo" && a["label"] == "cargo commands"));
            assert!(allows
                .iter()
                .any(|a| a["allow_key"] == "plugin:blender:execute_blender_code"));

            // 3) Authenticated DELETE with allow_key clears ONLY that key.
            let del_one: Value = ureq::delete(&format!("{url}&allow_key=cmd:cargo"))
                .set("Authorization", &format!("Bearer {TEST_BEARER}"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(del_one["ok"], true);
            assert_eq!(del_one["cleared"], 1);
            assert_eq!(del_one["allows"].as_array().unwrap().len(), 1);
            assert_eq!(
                del_one["allows"][0]["allow_key"],
                "plugin:blender:execute_blender_code"
            );

            // 4) Authenticated DELETE without allow_key clears remaining keys for th-1.
            let del_all: Value = ureq::delete(&url)
                .set("Authorization", &format!("Bearer {TEST_BEARER}"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(del_all["ok"], true);
            assert_eq!(del_all["cleared"], 1);
            assert!(del_all["allows"].as_array().unwrap().is_empty());

            // 5) th-2 remains untouched.
            let th2: Value = authed_get(&format!("{base}/api/dots/forge/session-allows?thread_id=th-2"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(th2["allows"].as_array().unwrap().len(), 1);
            assert_eq!(th2["allows"][0]["allow_key"], "tool:write_file");
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn work_sessions_presets_and_dot_stop_require_bearer_and_cancel_active_turn() {
        let dir = std::env::temp_dir()
            .join(format!("eva-ws-router-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let state = offline_state(&dir);
        let db = state.db.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, build_router(state)).await.unwrap();
        });

        // Register a live TurnRecorder so POST /api/dots/eva/stop can cancel it.
        let rec = activity::TurnRecorder::start(&db, "eva", "th-stop-1", Box::new(|_| {}));
        let cancel_flag = rec.cancel_flag();
        let turn_id = rec.id().to_string();
        assert!(!cancel_flag.load(std::sync::atomic::Ordering::Relaxed));

        let b = base.clone();
        let tid = turn_id.clone();
        tokio::task::spawn_blocking(move || {
            // Unauthenticated calls get 401.
            for (method, path) in [
                ("GET", "/api/local/presets"),
                ("GET", "/api/local/work-sessions"),
                ("POST", "/api/dots/eva/stop"),
            ] {
                let code = match ureq::request(method, &format!("{b}{path}")).call() {
                    Ok(r) => r.status(),
                    Err(ureq::Error::Status(c, _)) => c,
                    Err(e) => panic!("{method} {path}: {e}"),
                };
                assert_eq!(code, 401, "{method} {path} must require bearer auth");
            }

            // /api/health advertises work_sessions and chat_stop.
            let health: Value = ureq::get(&format!("{b}/api/health"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            let feats = health["features"].as_array().unwrap();
            assert!(feats.iter().any(|f| f == "work_sessions"));
            assert!(feats.iter().any(|f| f == "model_connections"));
            assert!(feats.iter().any(|f| f == "chat_stop"));

            // Authenticated presets + work-sessions hub return 200.
            let presets: Value = authed_get(&format!("{b}/api/local/presets"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert!(presets["presets"].is_array());
            let hub: Value = authed_get(&format!("{b}/api/local/work-sessions"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert!(hub["sessions"].is_array());
            assert!(hub["needs_you"].is_array());

            // POST /api/dots/eva/stop cancels the running turn.
            let stop_resp: Value = authed_post(&format!("{b}/api/dots/eva/stop"))
                .send_json(json!({ "thread_id": "th-stop-1" }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(stop_resp["ok"], true);
            assert_eq!(stop_resp["stopped_count"], 1);
            assert_eq!(stop_resp["stopped"][0], tid);
        })
        .await
        .unwrap();

        assert!(cancel_flag.load(std::sync::atomic::Ordering::Relaxed));
        rec.finish_stopped();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn freehand_relay_switch_and_proofs_require_bearer_and_advertise_health_features() {
        let dir = std::env::temp_dir().join(format!(
            "eva-fh-proof-router-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let state = offline_state(&dir);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(listener, build_router(state)).await.unwrap();
        });

        let b = base.clone();
        tokio::task::spawn_blocking(move || {
            // 1. /api/health advertises all 3 new feature flags.
            let health: Value = ureq::get(&format!("{b}/api/health"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            let feats = health["features"].as_array().unwrap();
            for expected in [
                "freehand_connection_switch",
                "freehand_callback_relay",
                "proofs",
            ] {
                assert!(
                    feats.iter().any(|f| f == expected),
                    "missing health feature {expected}: {feats:?}"
                );
            }

            // 2. All 4 new routes refuse unauthenticated callers with 401.
            for (method, path, body) in [
                ("POST", "/api/local/freehand/connection", Some(json!({"connection": "chatgpt"}))),
                ("POST", "/api/local/freehand/callback-relay", Some(json!({"url": "http://127.0.0.1:1455/auth/callback?code=a&state=b"}))),
                ("GET", "/api/local/proofs", None),
                ("POST", "/api/local/proofs", Some(json!({"status": "verified", "candidate_sha": "abc123"}))),
            ] {
                let req = ureq::request(method, &format!("{b}{path}"));
                let res = match body {
                    Some(v) => req.send_json(v),
                    None => req.call(),
                };
                let code = match res {
                    Ok(r) => r.status(),
                    Err(ureq::Error::Status(c, _)) => c,
                    Err(e) => panic!("{method} {path}: {e}"),
                };
                assert_eq!(code, 401, "{method} {path} must require bearer auth");
            }

            // 3. Authenticated callback-relay enforces SSRF validation (400 on non-127.0.0.1).
            let ssrf = authed_post(&format!("{b}/api/local/freehand/callback-relay"))
                .send_json(json!({"url": "http://example.com:1455/auth/callback?code=a&state=b"}));
            assert!(matches!(ssrf, Err(ureq::Error::Status(400, _))));

            // 4. Authenticated POST + GET /api/local/proofs persists and filters cleanly.
            let created: Value = authed_post(&format!("{b}/api/local/proofs"))
                .send_json(json!({
                    "run_id": "run-router-001",
                    "session_id": "sess-router-001",
                    "status": "verified",
                    "candidate_sha": "deadbeef01",
                    "summary": "Router proof round-trip passed."
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(created["ok"], true);
            assert_eq!(created["proof"]["candidate_sha"], "deadbeef01");

            let fetched: Value =
                authed_get(&format!("{b}/api/local/proofs?session_id=sess-router-001"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap();
            let list = fetched["proofs"].as_array().unwrap();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0]["run_id"], "run-router-001");
            assert_eq!(list[0]["status"], "verified");
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_home_arg_extracts_override_and_preserves_subcommands() {
        let (home, rest) = parse_home_arg(&[
            "--home".to_string(),
            r"C:\Eva Data".to_string(),
            "evidence-check".to_string(),
            "--title".to_string(),
            "test".to_string(),
        ])
        .unwrap();
        assert_eq!(home, Some(std::path::PathBuf::from(r"C:\Eva Data")));
        assert_eq!(rest, vec!["evidence-check", "--title", "test"]);

        let (home_eq, rest_eq) =
            parse_home_arg(&[r"--home=/tmp/eva-home".to_string()]).unwrap();
        assert_eq!(home_eq, Some(std::path::PathBuf::from("/tmp/eva-home")));
        assert!(rest_eq.is_empty());

        let (none, rest_none) = parse_home_arg(&["evidence-check".to_string()]).unwrap();
        assert_eq!(none, None);
        assert_eq!(rest_none, vec!["evidence-check"]);

        assert!(parse_home_arg(&["--home".to_string()]).is_err());
        assert!(parse_home_arg(&["--home=".to_string()]).is_err());
        assert!(parse_home_arg(&["--home".to_string(), "--help".to_string()]).is_err());
        assert!(parse_home_arg(&["--home".to_string(), "-V".to_string()]).is_err());
        assert!(parse_home_arg(&["--home=one".to_string(), "--home=two".to_string()]).is_err());
    }
}

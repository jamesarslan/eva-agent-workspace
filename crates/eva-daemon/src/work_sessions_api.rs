//! HTTP & SSE routes for Work Sessions and harness presets (`/api/local/presets`,
//! `/api/local/work-sessions*`).
//!
//! All routes sit behind `require_api_bearer` and enforce `check_owner` (Cloudflare Access email
//! allowlist when configured). Errors return `{"error": "<plain sentence>", "code": "<snake_case>"}`.

use std::convert::Infallible;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::config::{ChatEngine, EvaConfig};
use crate::db::now_iso;
use crate::projects;
use crate::work_sessions::{
    db_list_profiles, eva_work_lanes, inspect_git_status, status_is_live, CreateWorkSessionRequest, HandoffRequest,
    HarnessKind, With, native_chat_default_lanes, WorkSessionError, WorkSessionEvent, WorkSessionManager,
    NATIVE_CHAT_DEFAULT,
};

mod apps;
mod files;
mod omp;

const DEFAULT_SESSIONS_LIMIT: usize = 50;
const ARCHIVED_LIMIT: usize = 200;
const DEFAULT_EVENTS_LIMIT: usize = 500;
/// Events returned by a tail load (`?tail=N`, or no paging parameters at all).
const DEFAULT_TAIL_EVENTS: usize = 300;
const MAX_EVENTS_PAGE: usize = 2000;
/// SSE replay reads the log in pages of this size; there is no overall cap.
const SSE_REPLAY_PAGE: usize = 500;
/// Events buffered per SSE client before the sender waits for the client.
const SSE_CHANNEL_CAPACITY: usize = 256;
const SSE_PING_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone)]
pub struct WorkSessionsApiState {
    cfg: Arc<EvaConfig>,
    manager: Arc<WorkSessionManager>,
    /// Where the programs of this computer keep their own sessions.
    env: Arc<dyn eva_sessions::Env + Send + Sync>,
}

impl WorkSessionsApiState {
    pub fn new(cfg: Arc<EvaConfig>, manager: Arc<WorkSessionManager>) -> Self {
        Self { cfg, manager, env: Arc::new(eva_sessions::OsEnv) }
    }

    /// The agent needs its original question/options to match responses.
    /// Only expose protected copies in the hub and session snapshots.
    fn protected(&self, value: impl serde::Serialize) -> Value {
        let mut public = json!(value);
        self.manager.db().secrets_vault.scrub_event(&mut public);
        public
    }
}

/// Mount all Work Session and Preset endpoints for the bearer-protected router.
pub fn routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    manager: Arc<WorkSessionManager>,
) -> Router<S> {
    routes_with(WorkSessionsApiState::new(cfg, manager))
}

fn routes_with<S: Clone + Send + Sync + 'static>(state: WorkSessionsApiState) -> Router<S> {
    let connections = crate::model_connections::routes(Arc::clone(&state.manager.accounts));
    Router::new()
        .route("/api/local/presets", get(api_presets))
        .route(
            "/api/local/work-sessions",
            get(api_list_work_sessions).post(api_create_work_session),
        )
        .route("/api/local/work-sessions/omp-plugins", get(api_omp_plugins).post(save_omp_plugins))
        .route("/api/local/work-sessions/search", get(api_search_work_sessions))
        .route("/api/local/work-sessions/{id}", get(api_get_work_session))
        .route(
            "/api/local/work-sessions/{id}/history",
            get(api_work_session_history),
        )
        .route(
            "/api/local/work-sessions/{id}/events",
            get(api_work_session_events),
        )
        .route(
            "/api/local/work-sessions/{id}/resume",
            post(api_work_session_resume),
        )
        .route(
            "/api/local/work-sessions/{id}/handoff",
            post(api_work_session_handoff),
        )
        .route(
            "/api/local/work-sessions/{id}/model",
            get(api_work_models).post(api_work_model_change),
        )
        .route("/api/local/work-sessions/{id}/choice", post(api_work_session_choice))
        .route(
            "/api/local/work-sessions/{id}/access",
            get(api_work_access).post(api_work_access_change),
        )
        .route("/api/local/work-sessions/{id}/decisions", get(api_work_decisions))
        .route("/api/local/work-sessions/{id}/goal", post(api_work_goal_change))
        .route(
            "/api/local/work-sessions/{id}/input",
            post(api_work_session_input),
        )
        .route(
            "/api/local/work-sessions/{id}/queue/{item}",
            delete(api_work_session_remove_queue),
        )
        .route(
            "/api/local/work-sessions/{id}/queue/{item}/send",
            post(api_work_session_send_held::<false>),
        )
        .route(
            "/api/local/work-sessions/{id}/queue/{item}/guide",
            post(api_work_session_send_held::<true>),
        )
        .route(
            "/api/local/work-sessions/{id}/queue/{item}/remove",
            post(api_work_session_remove_queue),
        )
        .route(
            "/api/local/work-sessions/{id}/interrupt",
            post(api_work_session_interrupt),
        )
        .route(
            "/api/local/work-sessions/{id}/answer",
            post(api_work_session_answer),
        )
        .route(
            "/api/local/work-sessions/{id}/decide",
            post(api_work_session_decide),
        )
        .route(
            "/api/local/work-sessions/{id}/end",
            post(api_work_session_end),
        )
        .route(
            "/api/local/work-sessions/{id}/rename",
            post(api_work_session_rename),
        )
        .route(
            "/api/local/work-sessions/{id}/archive",
            post(api_work_session_archive),
        )
        .route(
            "/api/local/work-sessions/{id}/delete",
            post(api_work_session_delete),
        )
        .merge(omp::routes())
        .merge(apps::routes())
        .merge(files::routes())
        .with_state(state)
        .merge(connections)
}

pub(crate) fn check_owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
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

pub(crate) fn map_err(err: WorkSessionError) -> Response {
    match err {
        WorkSessionError::BadRequest { code, message } => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": message, "code": code })),
        )
            .into_response(),
        WorkSessionError::NotFound { code, message } => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": message, "code": code })),
        )
            .into_response(),
        WorkSessionError::Forbidden(refusal) => {
            (StatusCode::FORBIDDEN, Json(refusal.to_json())).into_response()
        }
        WorkSessionError::Conflict { code, message } => (
            StatusCode::CONFLICT,
            Json(json!({ "error": message, "code": code })),
        )
            .into_response(),
        WorkSessionError::Internal(message) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": message, "code": "internal" })),
        )
            .into_response(),
    }
}

// Only send display metadata to the browser. A Lane also contains its resolved
// credentials and provider address, neither of which belongs in a Work preset.
fn eva_model_presets(cfg: &EvaConfig, extra: Vec<eva_router::Lane>) -> Vec<eva_local::presets::HarnessPreset> {
    use crate::router::LaneKind;
    let mut automatic = eva_work_lanes(cfg).peekable();
    let has_default = automatic.peek().is_some();
    automatic.chain(extra)
        .enumerate()
        .filter_map(|(index, lane)| {
            let model = match &lane.kind {
                LaneKind::OpenAi { model, .. }
                | LaneKind::Vertex { model, .. }
                | LaneKind::Codex { model, .. }
                | LaneKind::ChatGpt { model, .. } => model,
                LaneKind::Cli { .. } => return None,
            };
            // A lane without a name of its own is called as its model.
            let own = lane.display_label(&lane.id);
            let label = if own == lane.id { crate::local::menu::called::lane_name(&lane) } else { own.to_string() };
            // Sign-ins and generated labels such as "Google Vertex AI (model)" already name the model.
            let named = model.is_empty() || label == model.as_str() || label.ends_with(&format!(" ({model})"))
                || label.ends_with(&format!(" · {model}")) || matches!(lane.kind, LaneKind::Codex { .. } | LaneKind::ChatGpt { .. });
            let uses = if model.is_empty() { "the usual model of this sign-in" } else { model.as_str() };
            Some(eva_local::presets::HarnessPreset {
                id: format!("eva:lane:{}", lane.id),
                name: format!("lane:{}", lane.id),
                label: if named {
                    label
                } else {
                    format!("{label} ({model})")
                },
                harness: "eva".into(),
                source: "eva_lane".into(),
                provider: Some("eva".into()),
                model: Some(model.clone()),
                thinking_level: Some(crate::model_catalog::lane_default_thinking(&lane)).filter(|level| !level.is_empty()),
                thinking_levels: crate::model_catalog::lane_thinking_levels(&lane),
                auth_kind: None,
                ready: true,
                active: index == 0 && has_default,
                detail: format!("Uses {uses} for this session. Eva will only use this connection."),
            })
        })
        .collect()
}

fn launch_access(manager: &WorkSessionManager) -> Value {
    let level = manager.current_work_level();
    let of = |harness| crate::work_policy::access_options(harness, level);
    json!({
        "trust_modes": crate::work_policy::trust_mode_options(level),
        "agent_access": {
            "eva": of(HarnessKind::Eva),
            "codex": of(HarnessKind::Codex),
            "claude": of(HarnessKind::Claude),
            "freehand": of(HarnessKind::Freehand),
        },
        "omp_session_trust": crate::work_sessions::OMP_SESSION_TRUST,
        "omp_primary": true,
        "session_choice": true,
        "agent_model": true,
        "session_only_launch": true,
        "session_turbo": true,
        "omp_preset_tools": true,
        "omp_full_tools": true,
        "omp_skills": true,
        "native_work_tools": true,
        "device_readiness": true,
        "work_assignments": true,
        "omp_assignments": true,
        "allow_everything": true,
    })
}

/// `GET /api/local/presets`
///
/// The harness report plus `trust_modes`: each trust mode with its label, a one-line
/// description and whether this computer's work level allows it. `agent_access` replaces them
/// for the agents that cannot ask Eva before a step.
async fn api_presets(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    Query(q): Query<crate::local::FreshQuery>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    // A cached model list never authorizes a launch. Let the client recheck
    // permissions and supported options without probing every installed CLI.
    if headers.get("x-eva-model-view").is_some_and(|v| v == "launch-access") {
        return work_list_response(json!({ "launch_access": launch_access(&st.manager) }));
    }
    let fresh = q.is_fresh();
    let cfg = Arc::clone(&st.cfg);
    match tokio::task::spawn_blocking(move || {
        let env = crate::route::BinEnv::from_process();
        eva_local::presets::discover_presets_with_resolver(fresh, |name| match name {
            "freehand" => crate::freehand_chat::resolve_freehand_bin_with_env(&cfg.freehand, &env),
            other => crate::freehand_chat::resolve_cli_bin(&env, other),
        })
    }).await {
        Ok(mut report) => {
            let providers = crate::local::shareable_providers(&st.manager.db);
            let default = crate::local::provider_default(&st.manager.db, "eva");
            // This also asks the servers on this computer which effort levels they take.
            let connections = st.manager.accounts.describe().await.ok();
            let mut extra = crate::vertex_accounts::choices(&st.cfg, &st.manager.db);
            extra.extend(crate::agent_profiles::lent::pickable(&st.cfg, &st.manager.db));
            let mut native = eva_model_presets(&st.cfg, extra);
            native.retain(|p| !providers.iter().any(|sp| p.name == format!("lane:{}", sp.id)));
            // Prefer OMP over Eva Native for Work sessions, but only when it has a model to work
            // with or the owner chose it.
            let omp_chosen = crate::local::omp_work::saved(&st.manager.db).is_ok_and(|p| !p.trim().is_empty())
                || crate::local::provider_default(&st.manager.db, "omp").is_some();
            let prefer_eva = !(report.omp.installed && (omp_chosen || crate::model_catalog::omp_usable(&report.omp)))
                && (!native.is_empty() || default.is_some())
                && st.cfg.effective_chat_engine() == ChatEngine::Harness;
            let lineup = eva_helpers::presets::selected(&st.manager.db.data_dir(), None).ok().flatten()
                .filter(|_| crate::local::native_lane_default(&st.manager.db).is_none());
            let native_local_uses_preset = lineup.is_some()
                && matches!(crate::local::checked_provider_default(&st.manager.db, "eva"), Ok(None));
            let mut native_default_tools = false;
            if let Some(auto) = report.presets.iter_mut().find(|p| p.id == "eva:local") {
                let choices = native_chat_default_lanes(&st.cfg, &st.manager.db);
                let has_backup = default.is_none() && choices.as_ref().is_ok_and(|lanes| {
                    lanes.iter().filter(|l| l.enabled && l.matches_purpose(eva_router::ModelPurpose::Reasoning)).nth(1).is_some()
                });
                auto.label = if has_backup { "Default model, then the next one" } else { "Default model" }.into();
                auto.ready = !connections.as_ref().is_some_and(|c| c["native_work_configured"] == false);
                auto.detail = if !auto.ready {
                    "Choose a model preset or connect a model before starting.".into()
                } else if let Some(rec) = &default {
                    format!("Uses the default account, {}.", rec.label_with_model())
                } else if has_backup {
                    "Eva’s default model answers. If it cannot, the next one takes over.".into()
                } else {
                    "Only Eva’s default model answers.".into()
                };
                let mut agent = auto.clone();
                agent.name = NATIVE_CHAT_DEFAULT.into();
                agent.id = format!("eva:{NATIVE_CHAT_DEFAULT}");
                agent.label = "Agent default from Chat".into();
                agent.active = false;
                agent.ready = choices.is_ok();
                native_default_tools = !connections.as_ref().is_some_and(|c| c["native_default_configured"] == false)
                    && choices.as_ref().is_ok_and(|lanes| lanes.iter().any(crate::work_sessions::native_tool_lane));
                agent.detail = "Uses Eva Native’s configured models without a shared API account.".into();
                if let Some(p) = &lineup {
                    agent.label = format!("Native preset · {}", p.name);
                    agent.detail = format!("Main {} · Worker {}", p.primary, p.worker.as_ref().unwrap_or(&p.primary));
                    for (key, id) in &p.routes {
                        agent.detail.push_str(&format!(" · {key} → {id}"));
                    }
                    if native_local_uses_preset {
                        auto.label = agent.label.clone();
                        auto.detail = format!("Uses {} for text only.", p.primary);
                        auto.ready = agent.ready;
                    }
                }
                report.presets.push(agent);
            }
            report.presets.extend(native);
            if default.is_some() {
                for preset in report.presets.iter_mut().filter(|p| p.harness == "eva") {
                    preset.active = false;
                }
            }
            // OMP and FreeHand bind these by account id in the connection
            // picker. Only Eva Native addresses a provider as a lane preset.
            for sp in providers {
                report.presets.push(eva_local::presets::HarnessPreset {
                    id: format!("eva:lane:{}", sp.id),
                    name: format!("lane:{}", sp.id),
                    label: sp.label_with_model(),
                    harness: "eva".into(),
                    source: "shared_provider".into(),
                    provider: Some(sp.provider.clone()),
                    model: Some(sp.model.clone()),
                    thinking_level: Some(crate::model_catalog::shared_provider_default_thinking(&sp)).filter(|level| !level.is_empty()),
                    thinking_levels: crate::model_catalog::shared_provider_thinking_levels(&sp),
                    auth_kind: (!sp.keyless).then(|| "api_key".into()),
                    ready: sp.supported(),
                    active: default.as_ref().is_some_and(|d| d.id == sp.id),
                    detail: format!("Uses {} for this session. Eva will only use this connection.", sp.model),
                });
            }
            let mut body = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
            if let Some(obj) = body.as_object_mut() {
                if let Ok(preset) = crate::local::omp_work::saved(&st.manager.db) {
                    obj.insert("omp_work_preset".into(), json!(preset));
                }
                if let Some(pick) = crate::local::menu::work_default(&st.manager.db) {
                    let (preset, agent_model) = pick.work_fields();
                    let work = pick.route.work;
                    obj.insert("work_default".into(), json!({"harness": work.harness, "preset": preset,
                        "model_connection": work.model_connection, "agent_model": agent_model}));
                }
                if let Some(Value::Object(connections)) = connections {
                    obj.extend(connections);
                }
                obj.insert("native_local_uses_preset".into(), json!(native_local_uses_preset));
                obj.insert("native_default_tools".into(), json!(native_default_tools));
                if prefer_eva {
                    obj.insert("preferred_harness".to_string(), json!("eva"));
                }
                if let Value::Object(access) = launch_access(&st.manager) {
                    obj.extend(access);
                }
            }
            work_list_response(body)
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": format!("Preset discovery failed: {e}"), "code": "internal" })),
        )
            .into_response(),
    }
}

#[derive(Debug, Default, Deserialize)]
struct ListQuery {
    #[serde(default)]
    activity: bool,
    #[serde(default)]
    archived: bool,
}

fn work_list_response(value: Value) -> Response {
    ([(axum::http::header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

/// `GET /api/local/work-sessions` or `?activity=true` to skip project and Git inspection.
/// `?archived=true` lists only the archived sessions.
///
/// Returns `{ checked_at, needs_you, projects, sessions, progress, left, sandbox, work_level }`.
async fn api_list_work_sessions(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    if query.archived {
        return match st.manager.list_archived(ARCHIVED_LIMIT) {
            Ok(sessions) => work_list_response(json!({ "checked_at": now_iso(), "sessions": sessions })),
            Err(e) => map_err(e),
        };
    }
    let mut sessions = match st.manager.list_sessions(DEFAULT_SESSIONS_LIMIT + 1) {
        Ok(s) => s,
        Err(e) => return map_err(e),
    };
    let has_more = sessions.len() > DEFAULT_SESSIONS_LIMIT;
    sessions.truncate(DEFAULT_SESSIONS_LIMIT);
    let needs_you = st.manager.list_needs_you();
    let mut progress = serde_json::Map::new();
    for session in sessions.iter().filter(|s| s.live) {
        if let Some(summary) = st
            .manager
            .get_live(&session.id)
            .and_then(|live| live.task_progress())
        {
            progress.insert(session.id.clone(), summary);
        }
    }
    let left: serde_json::Map<String, Value> =
        st.manager.left_in(&sessions, &needs_you).into_iter().map(|(id, left)| (id, json!(left))).collect();
    if query.activity {
        return work_list_response(json!({
            "checked_at": now_iso(),
            "needs_you": st.protected(needs_you),
            "sessions": sessions,
            "has_more": has_more,
            "progress": st.protected(progress),
            "left": st.protected(left),
        }));
    }
    let sandbox = st.manager.sandbox_status();
    let wl = st.manager.current_work_level();
    let db = st.manager.db().clone();
    let sessions_for_proj = sessions.clone();
    let needs_for_proj = needs_you.clone();

    let enriched_projects = tokio::task::spawn_blocking(move || {
        let project_list = projects::list_projects(&db).unwrap_or_default();
        let profiles = db_list_profiles(&db).unwrap_or_default();
        project_list
            .into_iter()
            .map(|p| {
                let active_sessions = sessions_for_proj
                    .iter()
                    .filter(|s| s.project_id.as_deref() == Some(p.id.as_str()) && s.live)
                    .count();
                let needs_you_count = needs_for_proj
                    .iter()
                    .filter(|n| n.project_id.as_deref() == Some(p.id.as_str()))
                    .count();
                let (git_branch, git_dirty) = if p.folder_exists {
                    inspect_git_status(Path::new(&p.folder))
                } else {
                    (None, None)
                };
                let last_profile = profiles.get(&p.id);
                json!({
                    "id": p.id,
                    "name": p.name,
                    "folder": p.folder,
                    "shown": p.shown,
                    "sandbox_enabled": p.sandbox_enabled,
                    "folder_sandbox": true,
                    "folder_exists": p.folder_exists,
                    "chats": p.chats,
                    "last_chat_at": p.last_chat_at,
                    "created_at": p.created_at,
                    "active_sessions": active_sessions,
                    "needs_you_count": needs_you_count,
                    "last_profile": last_profile,
                    "git_branch": git_branch,
                    "git_dirty": git_dirty,
                })
            })
            .collect::<Vec<Value>>()
    })
    .await
    .unwrap_or_default();

    work_list_response(json!({
        "checked_at": now_iso(),
        "needs_you": st.protected(needs_you),
        "projects": enriched_projects,
        "sessions": sessions,
        "has_more": has_more,
        "progress": st.protected(progress),
        "left": st.protected(left),
        "sandbox": sandbox,
        "work_level": {
            "level": wl.as_str(),
            "title": wl.title(),
            "tagline": wl.tagline(),
            "raise_commands": eva_worklevel::raise_commands(wl),
        },
    }))
}

#[derive(Deserialize)]
struct OmpPluginQuery {
    project_id: String,
}

/// Read saved sharing choices only. Never open the vault or start a plugin here.
async fn api_omp_plugins(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    Query(q): Query<OmpPluginQuery>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    Json(st.protected(st.manager.omp_plugin_choices(&q.project_id))).into_response()
}

async fn save_omp_plugins(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    Json(body): Json<crate::work_sessions::omp_plugins::FolderChoice>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match tokio::task::spawn_blocking(move || st.manager.save_omp_choices(&actor, body)).await {
        Ok(Ok(response)) => Json(response).into_response(),
        Ok(Err(message)) => (StatusCode::CONFLICT, Json(json!({"error":message}))).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error":"Could not save this folder’s tool list."}))).into_response(),
    }
}

/// `POST /api/local/work-sessions`
async fn api_create_work_session(
    State(st): State<WorkSessionsApiState>,
    peer: Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    headers: HeaderMap,
    Json(mut body): Json<CreateWorkSessionRequest>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    body.reviewed_native_preset = match crate::agent_spaces::routes::reviewed_preset(&headers) {
        Ok(preset) => preset,
        Err(msg) => return map_err(WorkSessionError::bad_request("native_preset", msg)),
    };
    if let Some(assignment) = &body.assignment {
        if !crate::agent_spaces::same_desktop(peer.clone(),&headers) || !crate::memory::memory_owner(&st.cfg,&actor){
            return (StatusCode::FORBIDDEN,Json(json!({"error":"Review this plan on the computer running Eva."}))).into_response();
        }
        match assignment.previous(&st.manager){
            Ok(Some(session)) => return Json(json!({"session":session,"already_started":true})).into_response(),
            Err(e) => return map_err(e),
            _=>{}
        }
    }
    if let Some(session) = body.resume_session_id.clone().filter(|id| !id.trim().is_empty()) {
        let env = Arc::clone(&st.env);
        let before = tokio::task::spawn_blocking(move || crate::sessions_api::before_going_on(&*env, session.trim())).await;
        match before {
            Ok(Ok(before)) => body.before = before,
            Ok(Err(why)) => return map_err(WorkSessionError::conflict("still_open", why)),
            Err(_) => return map_err(WorkSessionError::Internal("Eva could not find out whether this session is still open. Try again.".into())),
        }
    }
    let level = st.manager.current_work_level();
    let hub = body.harness.as_deref() == Some("eva") && body.native_tools
        && body.assignment.is_none() && body.machine.is_none()
        && headers.get("x-eva-agent").is_some_and(|v| v == "active")
        && crate::work_access::verified(&st.cfg, level, peer.clone(), &headers, true).await;
    body.written_elsewhere = !hub && written_elsewhere(peer.clone(), &headers);
    let turbo = body.trust_mode.as_deref().and_then(|mode| crate::work_sessions::TrustMode::parse(mode).ok())
        == Some(crate::work_sessions::TrustMode::Turbo);
    if (body.allow_everything.0.is_some() || turbo) && !hub {
        if let Some(why) = crate::asking_off::why_not(&st.cfg, level, peer, &headers, &actor) {
            return crate::asking_off::refuse(StatusCode::FORBIDDEN, "cannot_stop_asking", why);
        }
    }
    match st.manager.create_session(&actor, body).await {
        Ok(session) => {
            let (events, has_more_before) = st
                .manager
                .list_events_before(&session.id, None, DEFAULT_TAIL_EVENTS)
                .unwrap_or_default();
            let web_url = format!("/app/#/work/s/{}", session.id);
            (
                StatusCode::CREATED,
                Json(json!({
                    "session": session,
                    "events_has_more_before": has_more_before,
                    "events_first_seq": events.first().map(|e| e.seq).unwrap_or(0),
                    "events_last_seq": events.last().map(|e| e.seq).unwrap_or(0),
                    "events": events,
                    "web_url": web_url,
                })),
            )
                .into_response()
        }
        Err(e) => map_err(e),
    }
}

#[derive(Debug, Default, Deserialize)]
struct EventsQuery {
    /// Events after this seq, oldest first (the pre-0.15.1 paging).
    #[serde(default)]
    after: Option<i64>,
    /// The newest N events (default when no paging parameter is given).
    #[serde(default)]
    tail: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
struct HistoryQuery {
    #[serde(default)]
    before: Option<i64>,
    #[serde(default)]
    limit: Option<usize>,
}

// OMP registers host tools before the driver connects or accepts a prompt.
// The launch record is historical, even if a later resume has no plugins.
fn omp_plugin_launch(
    st: &WorkSessionsApiState,
    session: &crate::work_sessions::WorkSession,
    page: &[WorkSessionEvent],
) -> Option<Value> {
    if session.harness != "omp" || crate::agent_profiles::is_vendor(&session.model_connection) {
        return None;
    }
    // A tail or reconnect can omit startup. Only read the indexed prefix:
    // session status, starting, optional plugin registration, connected.
    const STARTUP: usize = 4;
    let prefix;
    let start = if page.first().is_some_and(|e| e.seq == 1) && page.len() >= STARTUP {
        page
    } else {
        prefix = crate::work_sessions::db_list_events(st.manager.db(), &session.id, 0, STARTUP).ok()?;
        &prefix
    };
    for event in start.iter().take(STARTUP) {
        match (event.kind.as_str(), event.payload["state"].as_str()) {
            ("session_status", _) | ("status", Some("starting")) => continue,
            ("status", Some("omp_plugins")) => {
                return Some(st.protected(json!({
                    "tools": event.payload["tools"],
                    "labels": event.payload["labels"],
                    "full": event.payload["full"] == true,
                })));
            }
            _ => break,
        }
    }
    None
}

/// `GET /api/local/work-sessions/{id}`
async fn api_get_work_session(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<EventsQuery>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    let session = match st.manager.get_session(&id) {
        Ok(s) => s,
        Err(e) => return map_err(e),
    };
    let (events, has_more_before, floor) = match q.after {
        Some(after) => {
            let limit = q.limit.unwrap_or(DEFAULT_EVENTS_LIMIT).clamp(1, MAX_EVENTS_PAGE);
            let events = match st.manager.list_events(&id, after, limit) {
                Ok(ev) => ev,
                Err(e) => return map_err(e),
            };
            let probe = events.first().map(|e| e.seq).unwrap_or(after + 1);
            let more = st.manager.has_events_before(&id, probe);
            (events, more, after.max(0))
        }
        None => {
            let n = q
                .tail
                .or(q.limit)
                .unwrap_or(DEFAULT_TAIL_EVENTS)
                .clamp(1, MAX_EVENTS_PAGE);
            match st.manager.list_events_before(&id, None, n) {
                Ok((events, more)) => (events, more, 0),
                Err(e) => return map_err(e),
            }
        }
    };
    let (pending_approvals, pending_questions, _, mut todos) = st
        .manager
        .get_live(&id)
        .map(|live| live.snapshot_details())
        .unwrap_or_default();
    let queue = st.manager.waiting_messages(&id);
    if todos.is_empty() {
        // The last reported list stays readable after a turn, an end or a restart.
        todos = st.manager.saved_tasks(&id).items;
    }

    let mut detail = json!({
        "session": session,
        "events_has_more_before": has_more_before,
        "events_first_seq": events.first().map(|e| e.seq).unwrap_or(0),
        "events_last_seq": events.last().map(|e| e.seq).unwrap_or(floor),
        "events": events,
        "pending_approvals": st.protected(pending_approvals.iter().map(|one| one.shown()).collect::<Vec<_>>()),
        "pending_questions": st.protected(pending_questions),
        "queue": st.protected(queue),
        "todos": st.protected(todos),
        "goal": st.protected(st.manager.goal_shown(&id)),
    });
    if let Some(record) = omp_plugin_launch(&st, &session, &events) {
        detail["session"]["omp_plugin_launch"] = record;
    }
    if let Some((agent, thread)) = crate::open_folder::origin(&st.manager.db, &id) {
        detail["session"]["chat"] = json!({"agent": agent, "thread": thread});
    }
    if let Some(now) = st.manager.omp_now(&id) {
        detail["session"]["omp"] = now;
    }
    let skills = st.manager.omp_session_skills(&id);
    if !skills.is_empty() {
        detail["session"]["omp_skills"] = json!(skills);
    }
    crate::work_sessions::annotate_work_stop(&mut detail["session"]);
    Json(detail).into_response()
}

fn to_sse_event(ev: &WorkSessionEvent) -> Event {
    let data = serde_json::to_string(ev).unwrap_or_else(|_| "{}".to_string());
    Event::default()
        .id(ev.seq.to_string())
        .event(ev.kind.clone())
        .data(data)
}

/// `GET /api/local/work-sessions/{id}/history?before=<seq>&limit=N`
///
/// The `limit` events just before `before` (the newest ones without it), oldest first, for
/// "Show earlier".
async fn api_work_session_history(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<HistoryQuery>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    let limit = q.limit.unwrap_or(DEFAULT_TAIL_EVENTS).clamp(1, MAX_EVENTS_PAGE);
    match st.manager.list_events_before(&id, q.before, limit) {
        Ok((events, has_more_before)) => Json(json!({
            "events": events,
            "has_more_before": has_more_before,
        }))
        .into_response(),
        Err(e) => map_err(e),
    }
}

/// True for an event that moves the session out of the live statuses (or the legacy
/// `status: ended` note), after which the SSE stream closes.
fn closes_stream(ev: &WorkSessionEvent) -> bool {
    match ev.kind.as_str() {
        "session_status" => ev
            .payload
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| !status_is_live(s)),
        "status" => ev.payload.get("state").and_then(Value::as_str) == Some("ended"),
        _ => false,
    }
}

/// Send every persisted event after `*last_seq`, page by page. Returns false when the client
/// went away, or when a replayed event already moved the session out of the live statuses
/// (`*closed` is set then).
async fn replay_from_db(
    manager: &WorkSessionManager,
    id: &str,
    last_seq: &mut i64,
    tx: &mpsc::Sender<Event>,
    closed: &mut bool,
) -> bool {
    loop {
        let page = manager
            .list_events(id, *last_seq, SSE_REPLAY_PAGE)
            .unwrap_or_default();
        let n = page.len();
        for ev in page {
            if ev.seq <= *last_seq {
                continue;
            }
            *last_seq = ev.seq;
            if tx.send(to_sse_event(&ev)).await.is_err() {
                return false;
            }
            if closes_stream(&ev) {
                *closed = true;
            }
        }
        if n < SSE_REPLAY_PAGE {
            return true;
        }
    }
}

/// `GET /api/local/work-sessions/{id}/events?after=<seq>`
///
/// Replays every persisted event with `seq > after` (no cap), then streams live events with
/// monotonic `seq` deduplication. For a session that is not live it closes after the replay;
/// a live stream closes once the session leaves the live statuses. A client that falls behind
/// the live channel is caught up from the database. Sends `: ping` keepalives every 10s.
async fn api_work_session_events(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<EventsQuery>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    if let Err(e) = st.manager.get_session(&id) {
        return map_err(e);
    }

    // Respect Last-Event-ID header if `after` query param was absent or 0.
    let after = match q.after.filter(|a| *a > 0) {
        Some(a) => a,
        None => headers
            .get("last-event-id")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<i64>().ok())
            .unwrap_or(0),
    };

    // Subscribe BEFORE reading SQLite so no live event is missed between replay and stream.
    let live = st.manager.get_live(&id);
    let live_rx = live.as_ref().map(|l| l.subscribe());
    drop(live);
    let manager = Arc::clone(&st.manager);
    let (tx, rx) = mpsc::channel::<Event>(SSE_CHANNEL_CAPACITY);

    tokio::spawn(async move {
        let mut last_seq = after;
        let mut closed = false;
        if !replay_from_db(&manager, &id, &mut last_seq, &tx, &mut closed).await || closed {
            return;
        }
        let Some(mut brx) = live_rx else {
            return; // Not live: replay only.
        };
        // The session may have stopped while the replay ran.
        if !manager.get_live(&id).is_some_and(|l| l.is_live()) {
            let _ = replay_from_db(&manager, &id, &mut last_seq, &tx, &mut closed).await;
            return;
        }
        loop {
            match brx.recv().await {
                Ok(ev) => {
                    if ev.seq <= last_seq {
                        continue;
                    }
                    last_seq = ev.seq;
                    if tx.send(to_sse_event(&ev)).await.is_err() {
                        break;
                    }
                    if closes_stream(&ev) {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    // Catch up from the log; later broadcast events at or below `last_seq`
                    // are skipped above.
                    if !replay_from_db(&manager, &id, &mut last_seq, &tx, &mut closed).await
                        || closed
                    {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|ev| (Ok::<Event, Infallible>(ev), rx))
    });
    (
        [("x-accel-buffering", "no")],
        Sse::new(stream).keep_alive(KeepAlive::new().interval(SSE_PING_INTERVAL).text("ping")),
    )
        .into_response()
}

/// `POST /api/local/work-sessions/{id}/resume`
async fn api_work_session_resume(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Body,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    // Consume the bytes before replying (including a live no-op). Only the model choice is used.
    let body = axum::body::to_bytes(body, 64 * 1024).await.unwrap_or_default();
    let choice = match serde_json::from_slice::<Value>(&body).ok().and_then(|mut v| v.get_mut("omp_primary").map(Value::take)) {
        None | Some(Value::Null) => None,
        Some(choice) => match serde_json::from_value(choice) {
            Ok(primary) => Some(primary),
            Err(_) => return map_err(WorkSessionError::bad_request("model_incompatible", "Choose a model listed in OMP.")),
        },
    };
    match st.manager.resume_with_model(&actor, &id, choice.as_ref()).await {
        Ok(session) => Json(json!({ "ok": true, "session": session })).into_response(),
        Err(e) => map_err(e),
    }
}

/// Maximum request body accepted by `POST /api/local/work-sessions/{id}/handoff`.
const MAX_HANDOFF_BODY: usize = 256 * 1024;

/// `POST /api/local/work-sessions/{id}/handoff`
/// Take over a terminal conversation (`work-native/<id>.jsonl`) so it goes on in the background.
async fn api_work_session_handoff(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Body,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let bytes = match axum::body::to_bytes(body, MAX_HANDOFF_BODY).await {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(json!({
                    "error": "Handoff request body is too large.",
                    "code": "body_too_large",
                })),
            )
                .into_response();
        }
    };
    let parsed: HandoffRequest = if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        HandoffRequest::default()
    } else {
        match serde_json::from_slice(&bytes) {
            Ok(req) => req,
            Err(_) => {
                return map_err(WorkSessionError::bad_request(
                    "invalid_body",
                    "Invalid JSON in handoff request.",
                ));
            }
        }
    };
    match st.manager.handoff_terminal(&actor, &id, &parsed).await {
        Ok(session) => Json(json!({ "ok": true, "session": session })).into_response(),
        Err(e) => map_err(e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelChange {
    expected: String,
    selector: String,
    #[serde(default)]
    expected_effort: Option<String>,
    #[serde(default)]
    effort: Option<String>,
}

#[derive(Deserialize)]
struct ModelView {
    #[serde(default)]
    details: bool,
}

async fn api_work_models(
    State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>,
    Query(view): Query<ModelView>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let result = if view.details {
        st.manager.session_primary(&actor, &id, None, None).await
    } else {
        st.manager.session_model(&actor, &id, None).await
    };
    match result {
        Ok(data) => Json(data).into_response(),
        Err(e) => map_err(e),
    }
}

async fn api_work_access(State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>) -> Response {
    match check_owner(&st.cfg, &headers) {
        Ok(_) => st.manager.session_access(&id).map_or_else(map_err, |data| Json(data).into_response()),
        Err(r) => r,
    }
}

async fn api_work_decisions(State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>) -> Response {
    match check_owner(&st.cfg, &headers) {
        Ok(_) => st.manager.decisions(&id).map_or_else(map_err, |data| Json(data).into_response()),
        Err(r) => r,
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessChange {
    trust_mode: String,
}

async fn api_work_access_change(
    State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>,
    Json(change): Json<AccessChange>,
) -> Response {
    match check_owner(&st.cfg, &headers) {
        Ok(actor) => match st.manager.change_access(&actor, &id, &change.trust_mode) {
            Ok(data) => {
                // A mode that asks less answers what already waits.
                st.manager.answer_waiting(&id).await;
                Json(data).into_response()
            }
            Err(e) => map_err(e),
        },
        Err(r) => r,
    }
}

/// The model menu of a running Eva Native, Codex or Claude Code session.
async fn api_work_session_choice(
    State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>,
    Json(change): Json<crate::work_sessions::session_choice::Change>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match tokio::task::spawn_blocking(move || st.manager.change_model(&actor, &id, &change)).await {
        Ok(Ok(session)) => Json(json!({ "ok": true, "session": session })).into_response(),
        Ok(Err(e)) => map_err(e),
        Err(_) => map_err(WorkSessionError::Internal("Could not change the model.".into())),
    }
}

async fn api_work_model_change(
    State(st): State<WorkSessionsApiState>, headers: HeaderMap, AxumPath(id): AxumPath<String>,
    Json(change): Json<ModelChange>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    // Finish verification even if the caller closes the tab during the RPC.
    match tokio::spawn(async move {
        let target = Some((change.expected.as_str(), change.selector.as_str()));
        match (change.expected_effort.as_deref(), change.effort.as_deref()) {
            (None, None) => st.manager.session_model(&actor, &id, target).await,
            (Some(before), Some(next)) => st.manager.session_primary(&actor, &id, target, Some((before, next))).await,
            _ => Err(WorkSessionError::conflict("model_unavailable", "Check the current thinking level before changing it.")),
        }
    }).await {
        Ok(Ok(data)) => Json(data).into_response(),
        Ok(Err(e)) => map_err(e),
        Err(_) => map_err(WorkSessionError::Internal("Could not change the model.".into())),
    }
}

#[derive(Debug, Deserialize)]
struct InputBody {
    #[serde(default = "default_send_mode")]
    mode: String,
    message: String,
    #[serde(default)]
    submission_id: Option<String>,
    #[serde(default)]
    images: Vec<crate::work_sessions::omp_images::Image>,
    /// Files that were uploaded to this session before.
    #[serde(default)]
    files: Vec<String>,
    /// The message is a goal, and Eva Native works on until it is reached.
    #[serde(default)]
    persistent: Option<crate::work_sessions::goal::Limits>,
}

fn default_send_mode() -> String {
    "send".to_string()
}

type Peer = Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>;

/// Whether these words come from a phone, a messaging app or another computer.
fn written_elsewhere(peer: Peer, headers: &HeaderMap) -> bool {
    crate::local::plugin_desktop::from_elsewhere(peer.map(|p| p.0 .0), headers)
        || matches!(crate::approvals_exec::client_via(headers).as_str(), "ios" | "telegram")
}

// A forwarded message normally revokes automatic answers. Recheck the
// signed identity on every write, including a queued message and a goal.
async fn outside_work(st: &WorkSessionsApiState, id: &str, peer: Peer, headers: &HeaderMap) -> bool {
    written_elsewhere(peer.clone(), headers)
        && !(st.manager.native_owner_session(id)
            && crate::work_access::verified(&st.cfg, st.manager.current_work_level(), peer, headers, true).await)
}

/// `POST /api/local/work-sessions/{id}/input`
async fn api_work_session_input(
    State(st): State<WorkSessionsApiState>,
    peer: Peer,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<InputBody>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    if outside_work(&st, &id, peer, &headers).await {
        st.manager.written_elsewhere(&actor, &id);
    }
    match st
        .manager
        .send_input_with(
            &actor,
            &id,
            &body.mode,
            &body.message,
            body.submission_id.as_deref(),
            With { images: &body.images, files: &body.files, persistent: body.persistent, ..With::default() },
        )
        .await
    {
        Ok((session, deduplicated, queue)) => Json(json!({
            "ok": true,
            "session": session,
            "deduplicated": deduplicated,
            "queue": st.protected(queue),
        }))
        .into_response(),
        Err(e) => map_err(e),
    }
}

/// `POST /api/local/work-sessions/{id}/goal`: pause a goal, let it go on, switch it off, or change
/// its limits.
async fn api_work_goal_change(
    State(st): State<WorkSessionsApiState>,
    peer: Peer,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<crate::work_sessions::goal::GoalChange>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    if outside_work(&st, &id, peer, &headers).await {
        st.manager.written_elsewhere(&actor, &id);
    }
    match st.manager.change_goal(&actor, &id, body).await {
        Ok(goal) => Json(json!({"goal": st.protected(goal)})).into_response(),
        Err(e) => map_err(e),
    }
}

/// Promote a waiting message. Only /send can resume a message that Stop held back.
async fn api_work_session_send_held<const GUIDE: bool>(
    State(st): State<WorkSessionsApiState>,
    peer: Peer,
    headers: HeaderMap,
    AxumPath((id, item)): AxumPath<(String, String)>,
    body: axum::body::Body,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    crate::phone_pair::drain_body(body).await;
    if outside_work(&st, &id, peer, &headers).await {
        st.manager.written_elsewhere(&actor, &id);
    }
    let result = if GUIDE {
        st.manager.send_waiting(&actor, &id, &item, true).await
    } else {
        st.manager.send_held(&actor, &id, &item).await
    };
    match result {
        Ok((session, queue)) => Json(json!({
            "ok": true,
            "session": session,
            "queue": st.protected(queue),
        }))
        .into_response(),
        Err(e) => map_err(e),
    }
}

/// `DELETE /api/local/work-sessions/{id}/queue/{item}` or `POST …/{item}/remove`: by message id
/// or 0-based place.
async fn api_work_session_remove_queue(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath((id, item)): AxumPath<(String, String)>,
    body: axum::body::Body,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    crate::phone_pair::drain_body(body).await;
    match st.manager.remove_queued(&id, &item).await {
        Ok((removed, queue)) => Json(json!({
            "ok": true,
            "removed": st.protected(removed),
            "queue": st.protected(queue),
        }))
        .into_response(),
        Err(e) => map_err(e),
    }
}

/// `POST /api/local/work-sessions/{id}/interrupt`
async fn api_work_session_interrupt(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Body,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    crate::phone_pair::drain_body(body).await;
    match st.manager.interrupt(&actor, &id).await {
        Ok(session) => Json(json!({ "ok": true, "session": session })).into_response(),
        Err(e) => map_err(e),
    }
}

#[derive(Debug, Deserialize)]
struct WorkSearchQuery {
    #[serde(default)]
    q: String,
}

/// `GET /api/local/work-sessions/search?q=...`
async fn api_search_work_sessions(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    Query(query): Query<WorkSearchQuery>,
) -> Response {
    if let Err(r) = check_owner(&st.cfg, &headers) {
        return r;
    }
    let manager = Arc::clone(&st.manager);
    let q = query.q;
    match tokio::task::spawn_blocking(move || manager.search_sessions(&q)).await {
        Ok(Ok(found)) => Json(json!({ "found": st.protected(&found) })).into_response(),
        _ => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Could not search Work sessions. Try again." })),
        )
            .into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct RenameBody {
    title: String,
}

/// `POST /api/local/work-sessions/{id}/rename` with `{ "title": "…" }`
async fn api_work_session_rename(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<RenameBody>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match st.manager.rename_session(&actor, &id, &body.title) {
        Ok(session) => Json(json!({ "ok": true, "session": session })).into_response(),
        Err(e) => map_err(e),
    }
}

#[derive(Debug, Deserialize)]
struct ArchiveBody {
    archived: bool,
}

/// `POST /api/local/work-sessions/{id}/archive` with `{ "archived": true }` or `false`
async fn api_work_session_archive(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<ArchiveBody>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    match st.manager.archive_session(&actor, &id, body.archived) {
        Ok(session) => Json(json!({ "ok": true, "session": session })).into_response(),
        Err(e) => map_err(e),
    }
}

/// `POST /api/local/work-sessions/{id}/delete`: only a closed session, and only what Eva saved.
async fn api_work_session_delete(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Body,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    crate::phone_pair::drain_body(body).await;
    match st.manager.delete_session(&actor, &id).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => map_err(e),
    }
}

/// `POST /api/local/work-sessions/{id}/answer`
async fn api_work_session_answer(
    State(st): State<WorkSessionsApiState>,
    peer: Peer,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<Value>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let request_id = body
        .get("request_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if request_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "request_id is required.", "code": "bad_request" })),
        )
            .into_response();
    }
    if outside_work(&st, &id, peer, &headers).await {
        st.manager.written_elsewhere(&actor, &id);
    }
    match st
        .manager
        .answer_question(&actor, &id, request_id, &body)
        .await
    {
        Ok(session) => Json(json!({ "ok": true, "session": session })).into_response(),
        Err(e) => map_err(e),
    }
}

#[derive(Debug, Deserialize)]
struct DecideBody {
    request_id: String,
    decision: String,
}

/// `POST /api/local/work-sessions/{id}/decide`
async fn api_work_session_decide(
    State(st): State<WorkSessionsApiState>,
    peer: Peer,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<DecideBody>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    if body.request_id.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "request_id is required.", "code": "bad_request" })),
        )
            .into_response();
    }
    st.manager.decided_here(&id, !outside_work(&st, &id, peer, &headers).await);
    match st
        .manager
        .decide_approval(&actor, &id, body.request_id.trim(), &body.decision)
        .await
    {
        Ok(session) => Json(json!({
            "ok": true,
            "session": session,
            "decision": body.decision,
        }))
        .into_response(),
        Err(e) => map_err(e),
    }
}

/// `POST /api/local/work-sessions/{id}/end`
async fn api_work_session_end(
    State(st): State<WorkSessionsApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: axum::body::Body,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    crate::phone_pair::drain_body(body).await;
    match st.manager.end_session(&actor, &id).await {
        Ok(session) => Json(json!({ "ok": true, "session": session })).into_response(),
        Err(e) => map_err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::EvaDb;
    use crate::work_sessions::{PendingApproval, PendingQuestion};
    use std::path::PathBuf;
    use uuid::Uuid;

    #[test]
    fn eva_work_presets_use_ready_models_in_the_owners_order_without_connection_details() {
        let mut cfg: EvaConfig = toml::from_str(r#"
            [[lanes]]
            id = "tool"
            kind = "openai"
            purposes = ["fast_tool"]
            [[lanes]]
            id = "unavailable"
            kind = "openai"
            api_key_env = "EXAMPLE_UNSET"
            [[lanes]]
            id = "vendor"
            kind = "cli"
            bin = "example"
            [[lanes]]
            id = "local"
            kind = "openai"
            model = "local-model"
            base_url = "http://127.0.0.1:8080/v1"
            [[lanes]]
            id = "free"
            label = "OpenRouter Free"
            kind = "openai"
            model = "openrouter/free"
            base_url = "https://example.com/v1"
            api_key_env = "EXAMPLE_KEY"
        "#).unwrap();
        cfg.resolve_lane_keys_with(
            |name| (name == "EXAMPLE_KEY").then(|| "example-test-value".into()),
            &eva_plugins::MemoryVault::new(),
        );
        cfg.lane_choice.set(Some(crate::config::LaneChoice {
            order: vec!["free".into()],
            ..Default::default()
        }));
        let entries = eva_model_presets(&cfg, Vec::new());
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "lane:free");
        assert_eq!(entries[0].model.as_deref(), Some("openrouter/free"));
        assert!(entries[0].active && entries[0].ready);
        assert_eq!(entries[1].name, "lane:local");
        assert!(!entries[1].active);
        let report = serde_json::to_string(&entries).unwrap();
        for private in ["example-test-value", "EXAMPLE_KEY", "example.com", "127.0.0.1"] {
            assert!(!report.contains(private));
        }
    }

    #[test]
    fn native_work_presets_name_the_model_only_once() {
        let cfg: EvaConfig = toml::from_str(r#"
            [[lanes]]
            id = "cloud"
            label = "Google Vertex AI (gemini-4-neon)"
            kind = "vertex"
            project_id = "example-project"
            location = "global"
            model = "gemini-4-neon"
        "#).unwrap();
        let presets = eva_model_presets(&cfg, Vec::new());
        assert_eq!(presets[0].label, "Google Vertex AI (gemini-4-neon)");
    }

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir()
                .join(format!("eva-ws-api-{tag}-{}", Uuid::new_v4().simple()));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    async fn spawn_api(cfg: Arc<EvaConfig>, mgr: Arc<WorkSessionManager>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app: Router = routes(cfg, mgr);
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        base
    }

    async fn req_json(method: &'static str, url: String, body: Option<Value>) -> (u16, Value) {
        tokio::task::spawn_blocking(move || {
            let req = ureq::request(method, &url);
            let res = match body {
                Some(v) => req.send_json(v),
                None => req.call(),
            };
            let response = match res {
                Ok(r) | Err(ureq::Error::Status(_, r)) => r,
                Err(e) => panic!("{method} {url} failed: {e}"),
            };
            let status = response.status();
            let body = response
                .into_json()
                .unwrap_or_else(|e| panic!("{method} {url} returned {status}, failed to read JSON: {e}"));
            (status, body)
        })
        .await
        .unwrap()
    }

    /// A home folder where Claude Code runs and has the conversation `sess-1` open.
    struct ClaudeRuns(PathBuf);
    impl eva_sessions::Env for ClaudeRuns {
        fn home_dir(&self) -> Option<PathBuf> {
            Some(self.0.clone())
        }
        fn data_dir(&self) -> Option<PathBuf> {
            Some(self.0.join("data"))
        }
        fn var(&self, _: &str) -> Option<String> {
            None
        }
        fn programs(&self) -> Vec<eva_sessions::Program> {
            vec![eva_sessions::Program { pid: 7, name: "claude".into(), ..Default::default() }]
        }
    }

    /// An Eva at `url` on a computer where Claude Code has `sess-1` open, and `sess-2` has ended.
    async fn beside_claude(name: &str) -> (TempDir, EvaDb, Arc<WorkSessionManager>, String) {
        let tmp = TempDir::new(name);
        let kept = tmp.0.join(".claude/projects/-demo-repo");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::create_dir_all(tmp.0.join(".claude/sessions")).unwrap();
        for id in ["sess-1", "sess-2"] {
            let said = json!({"type": "user", "sessionId": id, "cwd": "/demo-repo", "timestamp": "2026-12-04T10:00:00Z", "message": {"role": "user", "content": "Hello"}});
            std::fs::write(kept.join(format!("{id}.jsonl")), format!("{said}\n")).unwrap();
        }
        std::fs::write(tmp.0.join(".claude/sessions/7.json"), r#"{"pid":7,"sessionId":"sess-1"}"#).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let db = EvaDb::open(tmp.0.join("eva.db")).unwrap();
        let mgr = Arc::new(WorkSessionManager::new(Arc::clone(&cfg), db.clone()));
        let state = WorkSessionsApiState { env: Arc::new(ClaudeRuns(tmp.0.clone())), ..WorkSessionsApiState::new(cfg, Arc::clone(&mgr)) };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/local/work-sessions", listener.local_addr().unwrap());
        let app: Router = routes_with(state);
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (tmp, db, mgr, url)
    }

    #[tokio::test]
    async fn a_conversation_that_its_program_has_open_is_not_started_a_second_time() {
        let (_tmp, db, _, url) = beside_claude("open-elsewhere").await;
        // Neither starts anything, because there is no such project. The open one is refused before.
        let ask = |id: &str| json!({"harness": "claude", "project_id": "no-such-project", "resume_session_id": id});
        let (status, open) = req_json("POST", url.clone(), Some(ask(" sess-1 "))).await;
        assert_eq!((status, &open["code"]), (409, &json!("still_open")), "{open}");
        assert!(open["error"].as_str().unwrap().starts_with("This session is still open in Claude Code."), "{open}");
        let (_, free) = req_json("POST", url.clone(), Some(ask("sess-2"))).await;
        assert_eq!(free["code"], "no_such_project", "{free}");

        // Eva has it herself, in a session that has not ended.
        let status = |status: &str| {
            let sql = "INSERT INTO work_sessions(id,cwd,harness,status,harness_session_id,title,created_at,updated_at)
                       VALUES('ws_own','/demo-repo','claude',?1,'sess-2','','2026-12-04','2026-12-04')
                       ON CONFLICT(id) DO UPDATE SET status=excluded.status";
            db.open_conn().unwrap().execute(sql, [status]).unwrap();
        };
        status("interrupted");
        let (code, own) = req_json("POST", url.clone(), Some(ask("sess-2"))).await;
        assert_eq!((code, &own["code"]), (409, &json!("already_in_work")), "{own}");
        assert_eq!(own["error"], "This session is already on the Work page. Go on there.");
        status("ended");
        assert_eq!(req_json("POST", url, Some(ask("sess-2"))).await.1["code"], "no_such_project");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_continued_conversation_remembers_what_was_there_before() {
        use std::os::unix::fs::PermissionsExt;
        let (tmp, _, mgr, url) = beside_claude("before-work").await;
        let (folder, program) = (tmp.0.join("demo-repo"), tmp.0.join("fake-claude"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(&program, "#!/bin/sh\ncat >/dev/null\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        mgr.set_test_bin("claude", program);
        // The request comes twice at the same time. One conversation gets one session.
        let ask = || json!({"harness": "claude", "cwd": folder, "resume_session_id": "sess-2", "trust_mode": "strict"});
        let (one, two) = tokio::join!(req_json("POST", url.clone(), Some(ask())), req_json("POST", url.clone(), Some(ask())));
        let (made, refused) = if one.0 == 201 { (one, two) } else { (two, one) };
        assert_eq!((made.0, refused.0, &refused.1["code"]), (201, 409, &json!("already_in_work")), "{made:?} {refused:?}");
        let events = made.1["events"].as_array().unwrap();
        let before: Vec<_> = events.iter().map(|event| &event["payload"]["before"]).filter(|before| !before.is_null()).collect();
        assert_eq!(before.len(), 1);
        assert_eq!((before[0]["turns"].as_u64(), before[0]["id"].as_str().unwrap().len()), (Some(1), 64));
        let id = made.1["session"]["id"].as_str().unwrap();
        mgr.end_session("owner", id).await.unwrap();

        let fresh = req_json("POST", url, Some(json!({"harness": "claude", "cwd": folder, "trust_mode": "strict"}))).await.1;
        assert!(fresh["events"].as_array().unwrap().iter().all(|event| event["payload"]["before"].is_null()));
        mgr.end_session("owner", fresh["session"]["id"].as_str().unwrap()).await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn words_from_a_phone_or_another_computer_turn_the_questions_on_again() {
        use crate::asking_off::Scope;
        let tmp = TempDir::new("elsewhere");
        let folder = tmp.0.join("demo-repo");
        std::fs::create_dir_all(&folder).unwrap();
        let db = EvaDb::open(tmp.0.join("eva-data").join("eva.db")).unwrap();
        eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let mgr = Arc::new(WorkSessionManager::new(Arc::clone(&cfg), db.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = routes(cfg, mgr).into_make_service_with_connect_info::<std::net::SocketAddr>();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let projects::AddOutcome::Added(project) =
            projects::add_project_with_sandbox(&db, &folder, Some("demo-repo"), false).unwrap()
        else {
            panic!("project not added");
        };
        let new = json!({"project_id": project.id, "harness": "eva", "trust_mode": "strict", "prompt": "Hello"});
        let (_, made) = req_json("POST", format!("{base}/api/local/work-sessions"), Some(new)).await;
        let sid = made["session"]["id"].as_str().unwrap().to_string();
        let scope = Scope::Work(sid.clone());
        let write = |path: &'static str, header: Option<(&'static str, &'static str)>| {
            let url = format!("{base}/api/local/work-sessions/{sid}/{path}");
            tokio::task::spawn_blocking(move || {
                let request = ureq::post(&url);
                let request = header.map_or(request.clone(), |(name, value)| request.set(name, value));
                // Only where the words come from counts here, not what the session does with them.
                let _ = request.send_json(json!({"mode": "send", "message": "Go on", "request_id": "q1", "answer": "Yes"}));
            })
        };
        // The browser and `eva work` on this computer.
        for path in ["input", "queue/0/send", "answer"] {
            db.stop_asking(&scope, "local-owner", Default::default()).unwrap();
            write(path, None).await.unwrap();
            assert!(db.asking_is_off(&scope), "{path} from this computer");
            for header in [
                ("User-Agent", "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X)"),
                ("X-Eva-Client", "ios"), ("X-Eva-Client", "telegram"), ("X-Forwarded-For", "192.0.2.10"),
            ] {
                db.stop_asking(&scope, "local-owner", Default::default()).unwrap();
                write(path, Some(header)).await.unwrap();
                assert!(!db.asking_is_off(&scope), "{path} {header:?}");
            }
        }
        assert!(db.list_audit(50).unwrap().iter().any(|entry| entry.action == "asking_on"));
        assert!(db.wrote_elsewhere(&sid));

        // A session that starts on a phone has that mark from its first step on.
        for (agent, elsewhere) in [("Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X)", true), ("Mozilla/5.0 (Macintosh)", false)] {
            let (url, new) = (format!("{base}/api/local/work-sessions"), json!({"project_id": project.id, "harness": "eva", "trust_mode": "strict"}));
            let made: Value = tokio::task::spawn_blocking(move || {
                ureq::post(&url).set("User-Agent", agent).send_json(new).unwrap().into_json().unwrap()
            })
            .await
            .unwrap();
            assert_eq!(db.wrote_elsewhere(made["session"]["id"].as_str().unwrap()), elsewhere, "{agent}");
        }
    }

    #[tokio::test]
    async fn work_sessions_lifecycle_policy_ceiling_approvals_questions_and_sse_replay() {
        let tmp = TempDir::new("lifecycle");
        let proj_dir = tmp.0.join("demo-repo");
        std::fs::create_dir_all(&proj_dir).unwrap();
        let db = EvaDb::open(tmp.0.join("eva-data").join("eva.db")).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let mgr = Arc::new(WorkSessionManager::new(Arc::clone(&cfg), db.clone()));
        let base = spawn_api(cfg, Arc::clone(&mgr)).await;

        let projects::AddOutcome::Added(proj) =
            projects::add_project_with_sandbox(&db, &proj_dir, Some("demo-repo"), false).unwrap()
        else {
            panic!("project not added");
        };

        // 1. Computer is at Safe by default -> requesting experienced_engineer returns 403 Forbidden!
        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions"),
            Some(json!({
                "project_id": proj.id,
                "harness": "eva",
                "trust_mode": "experienced_engineer"
            })),
        )
        .await;
        assert_eq!(code, 403, "{body}");
        assert_eq!(body["code"], "above_work_level");
        assert_eq!(body["needs"], "balanced");
        assert_eq!(body["command"], "eva level balanced");

        // 2. Creating an `eva` session at strict trust mode succeeds and persists profile + events.
        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions"),
            Some(json!({
                "project_id": proj.id,
                "harness": "eva",
                "trust_mode": "strict",
                "prompt": "Hello work session"
            })),
        )
        .await;
        assert_eq!(code, 201, "{body}");
        let sid = body["session"]["id"].as_str().unwrap().to_string();
        assert_eq!(body["web_url"], format!("/app/#/work/s/{sid}"));
        assert_eq!(body["session"]["harness"], "eva");
        assert_eq!(body["session"]["trust_mode"], "strict");

        // Wait briefly for offline Eva turn to emit its text_delta + turn_end.
        tokio::time::sleep(Duration::from_millis(120)).await;

        // 3. Idempotent submission_id deduplication.
        let (code, b1) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/input"),
            Some(json!({ "mode": "send", "message": "Second message", "submission_id": "sub-1" })),
        )
        .await;
        assert_eq!(code, 200, "{b1}");
        assert_eq!(b1["deduplicated"], false);

        let (code, b2) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/input"),
            Some(json!({ "mode": "send", "message": "Second message", "submission_id": "sub-1" })),
        )
        .await;
        assert_eq!(code, 200, "{b2}");
        assert_eq!(b2["deduplicated"], true);

        // Interrupt endpoint works cleanly on a live session.
        let (code, intr) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/interrupt"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 200, "{intr}");
        assert_eq!(intr["ok"], true);

        // Removing an out-of-range queue index returns 400 with clear code.
        let (code, qerr) = req_json(
            "DELETE",
            format!("{base}/api/local/work-sessions/{sid}/queue/99"),
            None,
        )
        .await;
        assert_eq!(code, 400, "{qerr}");
        assert_eq!(qerr["code"], "invalid_queue_index");

        // 4. Inject pending approval + question, verify GET /api/local/work-sessions surfaces them in needs_you, then decide & answer.
        let sensitive = ["sk", "or", "v1", &"fixture".repeat(4)].join("-");
        mgr.inject_test_pending_approval(
            &sid,
            PendingApproval {
                trust: None,
                whole_change: None,
                request_id: "req-appr-1".into(),
                tool_name: "bash".into(),
                title: "Allow tool: bash\ngit push --force origin main".into(),
                detail: format!("git push --force origin main\n{sensitive}"),
                command: Some("git push --force origin main".into()),
                path: None,
                summary: "Run `git push --force origin main`".into(),
                options: vec!["Approve Once".into(), "Deny".into()],
                irreversible: true,
                reason: "Force-pushing git history requires human approval.".into(),
                outside_folder: false,
                session_allow_key: None,
                grant: None,
                covered: false,
                step: Default::default(),
                app: None,
                cut: false,
                folder: String::new(),
                also: "Its name: a\u{202e}b\u{200b}".into(),
                created_at: now_iso(),
            },
        );
        mgr.inject_test_pending_question(
            &sid,
            PendingQuestion {
                request_id: "req-q-1".into(),
                method: "select".into(),
                title: Some("Pick target".into()),
                message: Some("Choose environment".into()),
                questions: None,
                options: Some(vec!["staging".into(), "local".into()]),
                html: None,
                placeholder: None,
                secret: false,
                plan: None,
                created_at: now_iso(),
                text: "Choose environment".into(),
                fields: None,
            },
        );

        let (code, hub) = req_json("GET", format!("{base}/api/local/work-sessions"), None).await;
        assert_eq!(code, 200, "{hub}");
        assert_eq!(hub["needs_you"].as_array().unwrap().len(), 2);
        assert!(!hub.to_string().contains(&sensitive));
        let (code, snapshot) = req_json("GET", format!("{base}/api/local/work-sessions/{sid}"), None).await;
        assert_eq!(code, 200);
        assert!(!snapshot.to_string().contains(&sensitive));
        assert!(snapshot["pending_approvals"][0]["detail"].as_str().unwrap().contains("[REDACTED]"));
        assert_eq!(snapshot["pending_approvals"][0]["also"], "Its name: a<U+202E>b<U+200B>");
        let items = hub["needs_you"].as_array().unwrap();
        let appr = items.iter().find(|i| i["kind"] == "approval").unwrap();
        assert_eq!(appr["summary"], "Run `git push --force origin main`");
        assert_eq!(appr["command"], "git push --force origin main");
        assert_eq!(appr["reason"], "Force-pushing git history requires human approval.");
        let q = items.iter().find(|i| i["kind"] == "question").unwrap();
        assert_eq!(q["summary"], "Choose environment");
        assert_eq!(q["method"], "select");
        assert_eq!(hub["projects"].as_array().unwrap().len(), 1);
        assert_eq!(hub["projects"][0]["last_profile"]["harness"], "eva");
        assert_eq!(hub["work_level"]["level"], "safe");
        let activity_url = format!("{base}/api/local/work-sessions?activity=true");
        let (code, activity) = req_json("GET", activity_url, None).await;
        assert_eq!(code, 200);
        for field in ["sessions", "progress", "left", "needs_you", "has_more"] {
            assert_eq!(activity[field], hub[field], "{field}");
        }
        assert_eq!(activity["has_more"], false);
        assert_eq!(activity["left"][&sid]["waiting"].as_array().unwrap().len(), 2);
        assert!(!activity.to_string().contains(&sensitive));
        assert_eq!(activity.as_object().unwrap().len(), 6);
        assert!(activity.get("projects").is_none());

        let (code, dec) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/decide"),
            Some(json!({ "request_id": "req-appr-1", "decision": "deny" })),
        )
        .await;
        assert_eq!(code, 200, "{dec}");
        assert_eq!(dec["ok"], true);

        let (code, ans) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/answer"),
            Some(json!({ "request_id": "req-q-1", "answer": "staging" })),
        )
        .await;
        assert_eq!(code, 200, "{ans}");
        assert_eq!(ans["ok"], true);

        // 5. End session and verify SSE replay with `?after=<seq>` returns only subsequent events.
        let (code, detail) = req_json("GET", format!("{base}/api/local/work-sessions/{sid}"), None).await;
        assert_eq!(code, 200, "{detail}");
        let all_events = detail["events"].as_array().unwrap();
        assert!(all_events.len() >= 4, "expected persisted events: {detail}");
        let mid_seq = all_events[1]["seq"].as_i64().unwrap();

        let (code, ended) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/end"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 200, "{ended}");
        assert_eq!(ended["session"]["status"], "ended");

        // SSE replay on ended session terminates cleanly after replaying events with seq > mid_seq.
        let sse_url = format!("{base}/api/local/work-sessions/{sid}/events?after={mid_seq}");
        let sse_text = tokio::task::spawn_blocking(move || {
            let r = ureq::get(&sse_url).call().unwrap();
            assert_eq!(r.status(), 200);
            r.into_string().unwrap()
        })
        .await
        .unwrap();
        assert!(sse_text.contains("event: "), "{sse_text}");
        assert!(!sse_text.contains(&format!("id: {mid_seq}\n")), "should only replay after {mid_seq}");

        // 6. GET /api/local/presets returns sandbox + presets list.
        let (code, presets_body) = req_json("GET", format!("{base}/api/local/presets"), None).await;
        assert_eq!(code, 200, "{presets_body}");
        assert!(presets_body["presets"].is_array());
        assert!(presets_body["sandbox"]["backend"].is_string());
        let access = tokio::task::spawn_blocking({
            let url = format!("{base}/api/local/presets");
            move || {
                let response = ureq::get(&url).set("X-Eva-Model-View", "launch-access").call().unwrap();
                assert_eq!(response.header("Cache-Control"), Some("no-store"));
                response.into_json::<Value>().unwrap()
            }
        }).await.unwrap();
        assert_eq!(access.as_object().unwrap().len(), 1);
        for key in ["trust_modes", "agent_access", "omp_session_trust", "omp_primary", "session_choice", "session_only_launch", "omp_preset_tools", "native_work_tools", "device_readiness"] {
            assert!(!presets_body[key].is_null());
            assert_eq!(access["launch_access"][key], presets_body[key], "{key}");
        }
        // The Work default of the owner comes with its model or level, so that a browser starts with it.
        assert!(presets_body["work_default"].is_null());
        db.open_conn().unwrap().execute(
            "INSERT INTO settings(key, value, updated_at) VALUES ('model_menu.defaults', ?1, 'now')",
            [json!({"work": {"effort": "high", "route": {"engine": "claude",
                "work": {"harness": "claude", "preset": "default", "model": "opus"}}}}).to_string()],
        ).unwrap();
        let (_, chosen) = req_json("GET", format!("{base}/api/local/presets"), None).await;
        assert_eq!(chosen["work_default"],
            json!({"harness": "claude", "preset": "default", "model_connection": "", "agent_model": "opus:high"}));
        // The legacy API accepts the offline session above, but a browser
        // must not offer to send a new question without a configured route.
        let native = presets_body["presets"].as_array().unwrap().iter()
            .find(|row| row["id"] == "eva:local").unwrap();
        assert_eq!(native["ready"], false);
        let from_chat = presets_body["presets"].as_array().unwrap().iter()
            .find(|row| row["id"] == "eva:agent-default").unwrap();
        assert_eq!(from_chat["ready"], false);
        assert_eq!(from_chat["active"], false);
        assert_eq!(presets_body["native_work_configured"], false);
        // Trust modes come with the presets; at Safe only "Ask for everything" is allowed.
        let modes = presets_body["trust_modes"].as_array().expect("trust_modes array");
        let ids: Vec<&str> = modes.iter().filter_map(|m| m["id"].as_str()).collect();
        // "Allow everything" is chosen for one running session, with its own warning.
        assert_eq!(ids, ["strict", "ask", "edits", "experienced_engineer"]);
        assert_eq!(modes[0]["label"], "Ask for everything");
        assert_eq!(modes[0]["allowed"], true);
        assert!(modes[0].get("reason").is_none(), "{presets_body}");
        assert_eq!(modes[2]["allowed"], false);
        assert!(modes[2]["reason"].as_str().unwrap_or("").contains("eva level balanced"));
    }

    #[tokio::test]
    async fn sandbox_enabled_project_fails_closed_when_backend_unavailable() {
        let tmp = TempDir::new("sandbox-failclosed");
        let proj_dir = tmp.0.join("sandboxed-repo");
        std::fs::create_dir_all(&proj_dir).unwrap();
        let db = EvaDb::open(tmp.0.join("eva-data").join("eva.db")).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let mgr = Arc::new(WorkSessionManager::new(Arc::clone(&cfg), db.clone()));
        let base = spawn_api(cfg, Arc::clone(&mgr)).await;

        let projects::AddOutcome::Added(proj) =
            projects::add_project_with_sandbox(&db, &proj_dir, Some("sandboxed-repo"), true).unwrap()
        else {
            panic!("project not added");
        };

        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions"),
            Some(json!({
                "project_id": proj.id,
                "harness": "eva",
                "trust_mode": "strict"
            })),
        )
        .await;
        if !eva_local::sandbox::detect_sandbox_backend().available {
            assert_eq!(code, 409, "{body}");
            assert_eq!(body["code"], "sandbox_unavailable");
        } else {
            assert_eq!(code, 201, "{body}");
            assert_eq!(body["session"]["sandbox_enabled"], true);
        }
    }

    async fn setup_eva_session(tag: &str) -> (TempDir, EvaDb, Arc<WorkSessionManager>, String, String) {
        let tmp = TempDir::new(tag);
        let proj_dir = tmp.0.join("example-project");
        std::fs::create_dir_all(&proj_dir).unwrap();
        let db = EvaDb::open(tmp.0.join("eva-data").join("eva.db")).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let mgr = Arc::new(WorkSessionManager::new(Arc::clone(&cfg), db.clone()));
        let base = spawn_api(cfg, Arc::clone(&mgr)).await;
        let projects::AddOutcome::Added(proj) =
            projects::add_project_with_sandbox(&db, &proj_dir, Some("example-project"), false).unwrap()
        else {
            panic!("project not added");
        };
        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions"),
            Some(json!({ "project_id": proj.id, "harness": "eva", "trust_mode": "strict" })),
        )
        .await;
        assert_eq!(code, 201, "{body}");
        let sid = body["session"]["id"].as_str().unwrap().to_string();
        (tmp, db, mgr, base, sid)
    }

    fn insert_events(db: &EvaDb, sid: &str, n: i64) -> i64 {
        let mut conn = db.open_conn().unwrap();
        let tx = conn.transaction().unwrap();
        let start: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM work_session_events WHERE session_id = ?1",
                [sid],
                |r| r.get(0),
            )
            .unwrap();
        for i in 1..=n {
            tx.execute(
                "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
                 VALUES (?1, ?2, 'tool_update', ?3, ?4)",
                rusqlite::params![sid, start + i, format!("{{\"i\":{i}}}"), now_iso()],
            )
            .unwrap();
        }
        tx.commit().unwrap();
        start + n
    }

    fn seqs(events: &Value) -> Vec<i64> {
        events
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["seq"].as_i64().unwrap())
            .collect()
    }

    async fn sse_body(url: String) -> String {
        tokio::task::spawn_blocking(move || {
            let r = ureq::get(&url)
                .timeout(Duration::from_secs(30))
                .call()
                .unwrap();
            assert_eq!(r.status(), 200);
            r.into_string().unwrap()
        })
        .await
        .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn omp_plugin_launch_survives_a_short_tail_and_empty_reconnect() {
        let (_tmp, db, mgr, base, sid) = setup_eva_session("plugin-launch").await;
        mgr.end_session("owner", &sid).await.unwrap();
        let last = insert_events(&db, &sid, 325);
        let c = db.open_conn().unwrap();
        c.execute(
            "UPDATE work_sessions SET harness='omp', model_connection='shared:studio' WHERE id=?1",
            [&sid],
        ).unwrap();
        let set_status = |seq: i64, data: Value| {
            c.execute("UPDATE work_session_events SET kind='status',payload_json=?3
                       WHERE session_id=?1 AND seq=?2", rusqlite::params![sid, seq, data.to_string()]).unwrap();
        };
        let launch = json!({"state":"omp_plugins","tools":["eva_demo_1__list_items"],"labels":["Studio"]});
        set_status(3, launch.clone());
        set_status(4, json!({"state":"connected"}));
        set_status(last, json!({"state":"omp_plugins","tools":["eva_demo_1__other"]}));
        let url = format!("{base}/api/local/work-sessions/{sid}");
        for suffix in ["?tail=1".to_string(), format!("?after={last}")] {
            let (code, body) = req_json("GET", format!("{url}{suffix}"), None).await;
            assert_eq!(code, 200);
            assert_eq!(body["events_last_seq"], last);
            assert_eq!(body["events"].as_array().unwrap().len(), usize::from(suffix == "?tail=1"));
            let record = &body["session"]["omp_plugin_launch"];
            assert_eq!(record["tools"], launch["tools"]);
            assert_eq!(record["labels"], launch["labels"]);
        }
        // An OMP preset uses the harness login, without a shared model account.
        c.execute("UPDATE work_sessions SET model_connection='' WHERE id=?1", [&sid]).unwrap();
        let (_, body) = req_json("GET", format!("{url}?after={last}"), None).await;
        assert_eq!(body["session"]["omp_plugin_launch"]["tools"], launch["tools"]);
        assert_eq!(body["session"]["omp_plugin_launch"]["labels"], launch["labels"]);
        // A later tool event cannot invent a selection for a plugin-free launch.
        set_status(3, json!({"state":"connected"}));
        set_status(4, launch);
        let (_, body) = req_json("GET", format!("{url}?after=0"), None).await;
        assert!(body["session"].get("omp_plugin_launch").is_none());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn long_sessions_load_by_tail_and_history_and_sse_replays_everything() {
        let (_tmp, db, _mgr, base, sid) = setup_eva_session("long").await;
        let (code, _) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/end"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 200);
        let last = insert_events(&db, &sid, 2600);

        // Default load: the newest 300, oldest first, with paging hints.
        let (code, body) = req_json("GET", format!("{base}/api/local/work-sessions/{sid}"), None).await;
        assert_eq!(code, 200, "{body}");
        let tail = seqs(&body["events"]);
        assert_eq!(tail.len(), 300);
        assert_eq!(*tail.last().unwrap(), last);
        assert!(tail.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(body["events_has_more_before"], true);
        assert_eq!(body["events_first_seq"], tail[0]);
        assert_eq!(body["events_last_seq"], last);

        let (_, body) = req_json("GET", format!("{base}/api/local/work-sessions/{sid}?tail=10"), None).await;
        assert_eq!(seqs(&body["events"]), ((last - 9)..=last).collect::<Vec<_>>());
        let (_, body) = req_json("GET", format!("{base}/api/local/work-sessions/{sid}?tail=9000"), None).await;
        assert_eq!(seqs(&body["events"]).len(), 2000, "a tail is capped at 2000");

        // `after` keeps its old meaning.
        let (_, body) = req_json(
            "GET",
            format!("{base}/api/local/work-sessions/{sid}?after=0&limit=5"),
            None,
        )
        .await;
        assert_eq!(seqs(&body["events"]), vec![1, 2, 3, 4, 5]);
        assert_eq!(body["events_has_more_before"], false);
        assert_eq!(body["events_last_seq"], 5);
        let (_, body) = req_json(
            "GET",
            format!("{base}/api/local/work-sessions/{sid}?after={last}"),
            None,
        )
        .await;
        assert!(body["events"].as_array().unwrap().is_empty());
        assert_eq!(body["events_last_seq"], last, "nothing new: last_seq stays at `after`");

        // "Show earlier" pages back to the start.
        let mut before = tail[0];
        let mut loaded = tail.len();
        loop {
            let (code, page) = req_json(
                "GET",
                format!("{base}/api/local/work-sessions/{sid}/history?before={before}&limit=700"),
                None,
            )
            .await;
            assert_eq!(code, 200, "{page}");
            let got = seqs(&page["events"]);
            assert!(!got.is_empty());
            assert_eq!(*got.last().unwrap(), before - 1);
            loaded += got.len();
            before = got[0];
            if page["has_more_before"] == false {
                assert_eq!(got[0], 1);
                break;
            }
        }
        assert_eq!(loaded as i64, last);
        let (code, missing) = req_json("GET", format!("{base}/api/local/work-sessions/ws_none/history"), None).await;
        assert_eq!(code, 404, "{missing}");

        // SSE on a stopped session replays everything after `after` (no 2000 cap) and closes.
        let all = sse_body(format!("{base}/api/local/work-sessions/{sid}/events?after=0")).await;
        let ids = |body: &str| body.lines().filter(|l| l.starts_with("id: ")).count();
        assert_eq!(ids(&all), last as usize);
        assert!(all.contains(&format!("id: {last}\n")));
        let some = sse_body(format!("{base}/api/local/work-sessions/{sid}/events?after={}", last - 3)).await;
        assert_eq!(ids(&some), 3);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_sse_streams_until_the_session_stops() {
        let (_tmp, _db, _mgr, base, sid) = setup_eva_session("live-sse").await;
        let (_, detail) = req_json("GET", format!("{base}/api/local/work-sessions/{sid}"), None).await;
        let last_seq = detail["events_last_seq"].as_i64().unwrap();
        assert_eq!(detail["session"]["live"], true);

        let url = format!("{base}/api/local/work-sessions/{sid}/events?after={last_seq}");
        let (line_tx, line_rx) = std::sync::mpsc::channel::<String>();
        let reader = tokio::task::spawn_blocking(move || {
            use std::io::BufRead;
            let r = ureq::get(&url).timeout(Duration::from_secs(30)).call().unwrap();
            let _ = line_tx.send("open".to_string());
            for line in std::io::BufReader::new(r.into_reader()).lines() {
                let Ok(line) = line else { break };
                let _ = line_tx.send(line);
            }
            let _ = line_tx.send("closed".to_string());
        });
        // Wait until the stream is open, then send a message and end the session.
        let first = tokio::task::spawn_blocking({
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            move || {
                let mut seen = Vec::new();
                while std::time::Instant::now() < deadline {
                    if let Ok(l) = line_rx.recv_timeout(Duration::from_millis(100)) {
                        let open = l == "open";
                        seen.push(l);
                        if open {
                            return (seen, line_rx);
                        }
                    }
                }
                panic!("the stream did not open");
            }
        })
        .await
        .unwrap();
        let (_, line_rx) = first;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let (code, _) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/input"),
            Some(json!({ "message": "hello" })),
        )
        .await;
        assert_eq!(code, 200);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let (code, _) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/end"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 200);
        tokio::time::timeout(Duration::from_secs(10), reader)
            .await
            .expect("the stream closes once the session ended")
            .unwrap();
        let lines: Vec<String> = line_rx.try_iter().collect();
        assert_eq!(lines.last().map(String::as_str), Some("closed"));
        let text = lines.join("\n");
        assert!(text.contains("event: user_message"), "{text}");
        assert!(text.contains("event: session_status"), "{text}");
        assert!(text.contains("\"status\":\"ended\""), "{text}");
        // Nothing at or before `after` was replayed.
        assert!(!text.contains(&format!("id: {last_seq}\n")));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn work_activity_preserves_live_rows_and_marks_partial_history() {
        let (_tmp, db, mgr, base, sid) = setup_eva_session("activity-page").await;
        {
            let conn = db.open_conn().unwrap();
            for i in 0..DEFAULT_SESSIONS_LIMIT {
                conn.execute(
                    "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset,
                     trust_mode, advisor, worktree, sandbox_enabled, sandbox_backend, status, title,
                     created_at, updated_at)
                     SELECT ?1, project_id, project_name, cwd, harness, preset, trust_mode, advisor,
                     worktree, sandbox_enabled, sandbox_backend, 'ended', title, created_at, updated_at
                     FROM work_sessions WHERE id = ?2",
                    [format!("ws_old{i}"), sid.clone()],
                )
                .unwrap();
            }
        }
        for suffix in ["?activity=true", ""] {
            let url = format!("{base}/api/local/work-sessions{suffix}");
            let (code, snapshot) = req_json("GET", url, None).await;
            assert_eq!(code, 200);
            assert_eq!(snapshot["has_more"], true);
            assert_eq!(snapshot["sessions"][0]["id"], sid);
            assert_eq!(snapshot["sessions"][0]["live"], true);
            let rows = snapshot["sessions"].as_array().unwrap();
            assert_eq!(rows.len(), DEFAULT_SESSIONS_LIMIT);
            if suffix.is_empty() {
                assert_eq!(snapshot["projects"][0]["active_sessions"], 1);
            }
        }
        mgr.simulate_daemon_stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn resume_endpoint_relaunches_stopped_sessions_and_refuses_the_rest() {
        let (_tmp, db, mgr, base, sid) = setup_eva_session("resume").await;
        // Live: a no-op.
        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/resume"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["session"]["live"], true);

        // eva-d restarts: the session is interrupted and resumable.
        mgr.simulate_daemon_stop().await;
        crate::work_sessions::recover_interrupted(&db).unwrap();
        let (_, body) = req_json("GET", format!("{base}/api/local/work-sessions/{sid}"), None).await;
        assert_eq!(body["session"]["status"], "interrupted");
        assert_eq!(body["session"]["live"], false);
        assert_eq!(body["session"]["resumable"], true);
        let (_, list) = req_json("GET", format!("{base}/api/local/work-sessions"), None).await;
        assert_eq!(list["sessions"][0]["status"], "interrupted");
        assert_eq!(list["projects"][0]["active_sessions"], 0);
        assert_eq!(list["progress"], json!({}));

        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/resume"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["ok"], true);
        assert_eq!(body["session"]["status"], "idle");
        assert_eq!(body["session"]["live"], true);
        let (_, list) = req_json("GET", format!("{base}/api/local/work-sessions"), None).await;
        assert_eq!(list["projects"][0]["active_sessions"], 1);
        let (_, detail) = req_json("GET", format!("{base}/api/local/work-sessions/{sid}?tail=4"), None).await;
        let kinds: Vec<String> = detail["events"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["kind"] == "session_status")
            .map(|e| e["payload"]["status"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(kinds, vec!["interrupted", "starting", "idle"]);

        // Ended: refused.
        let (code, _) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/end"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 200);
        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/{sid}/resume"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 409, "{body}");
        assert_eq!(body["code"], "session_ended");

        // A harness Eva cannot reopen: refused with a reason.
        db.open_conn()
            .unwrap()
            .execute(
                "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset, trust_mode, advisor, worktree, sandbox_enabled, sandbox_backend, status, title, created_at, updated_at)
                 VALUES ('ws_freehand1', NULL, 'example-project', '/tmp', 'freehand', '', 'strict', 0, 0, 0, '', 'interrupted', 'Old', '2026-12-08T00:00:00Z', '2026-12-08T00:00:00Z')",
                [],
            )
            .unwrap();
        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/ws_freehand1/resume"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 409, "{body}");
        assert_eq!(body["code"], "not_resumable");
        assert!(!body["error"].as_str().unwrap().is_empty());
        let (code, body) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/ws_freehand1/input"),
            Some(json!({ "message": "hi" })),
        )
        .await;
        assert_eq!(code, 409, "{body}");
        assert_eq!(body["code"], "not_resumable");
        let (code, _) = req_json(
            "POST",
            format!("{base}/api/local/work-sessions/ws_missing/resume"),
            Some(json!({})),
        )
        .await;
        assert_eq!(code, 404);
    }

    #[tokio::test]
    async fn handoff_api_rejects_malformed_unknown_and_oversize_bodies() {
        let dir = TempDir::new("handoff-body-validation");
        let proj = dir.0.join("demo-repo");
        std::fs::create_dir_all(&proj).unwrap();
        let proj = projects::canonicalize_clean(proj).unwrap();
        let db = EvaDb::open(dir.0.join("eva.db")).unwrap();
        projects::add_project_with_sandbox(&db, &proj, Some("Demo"), false).unwrap();
        let (session, held) = eva_agent::chats::create(&db.data_dir(), &proj.to_string_lossy(), "terminal").unwrap();
        let sid = session.id().to_string();
        drop((session, held));

        let cfg = Arc::new(EvaConfig::default());
        let mgr = Arc::new(WorkSessionManager::new(cfg.clone(), db.clone()));
        let base = spawn_api(cfg, mgr.clone()).await;
        let url = format!("{base}/api/local/work-sessions/{sid}/handoff");

        let send_raw = |url: String, raw: String| {
            tokio::task::spawn_blocking(move || {
                let res = ureq::post(&url)
                    .set("Content-Type", "application/json")
                    .send_string(&raw);
                let response = match res {
                    Ok(r) | Err(ureq::Error::Status(_, r)) => r,
                    Err(e) => panic!("POST {url} failed: {e}"),
                };
                let status = response.status();
                let body: Value = response.into_json().unwrap();
                (status, body)
            })
        };

        // 1. Malformed JSON -> 400 invalid_body, must not adopt or start work.
        let (status, body) = send_raw(url.clone(), "{not valid json".into()).await.unwrap();
        assert_eq!(status, 400, "{body}");
        assert_eq!(body["code"], "invalid_body");
        assert!(mgr.get_session(&sid).is_err());

        // 2. Unknown field -> 400 invalid_body.
        let (status, body) = send_raw(url.clone(), r#"{"prompt":"hi","bogus":true}"#.into()).await.unwrap();
        assert_eq!(status, 400, "{body}");
        assert_eq!(body["code"], "invalid_body");
        assert!(mgr.get_session(&sid).is_err());

        // 3. Oversize body (> MAX_HANDOFF_BODY) -> 413 body_too_large.
        let big = format!(r#"{{"prompt":"{}"}}"#, "x".repeat(MAX_HANDOFF_BODY + 128));
        let (status, body) = send_raw(url.clone(), big).await.unwrap();
        assert_eq!(status, 413, "{body}");
        assert_eq!(body["code"], "body_too_large");
        assert!(mgr.get_session(&sid).is_err());

        // 4. Conflicting prompt + continue_turn=true -> 400 invalid_body.
        let (status, body) = send_raw(
            url,
            r#"{"prompt":"hi","continue_turn":true}"#.into(),
        )
        .await
        .unwrap();
        assert_eq!(status, 400, "{body}");
        assert_eq!(body["code"], "invalid_body");
        assert!(mgr.get_session(&sid).is_err());
    }
}

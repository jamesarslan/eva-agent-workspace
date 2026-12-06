//! HTTP routes exposing custom MCP server management under `/api/local/mcp-servers*`.
//!
//! All routes are mounted behind the daemon's bearer-auth layer (`require_api_bearer`) and
//! enforce Cloudflare Zero Trust Access when configured. Server definitions are persisted
//! atomically in `<data_dir>/custom-mcp-servers.json`, default to `enabled: false`, and
//! refuse sandboxed validation unless the caller explicitly passes `command_approved: true`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post, put};
use axum::Router;
use chrono::{SecondsFormat, Utc};
use eva_mcp::{
    validate_mcp_server_sandboxed, CustomMcpError, CustomMcpServer, CustomMcpStore,
    CustomMcpTransport, SandboxValidationOptions,
};
use serde::Deserialize;
use serde_json::json;

use crate::config::EvaConfig;

const MIN_TIMEOUT_MS: u64 = 100;
const MAX_TIMEOUT_MS: u64 = 60_000;

/// Shared state for `/api/local/mcp-servers*`.
#[derive(Clone)]
pub struct McpApiState {
    cfg: Arc<EvaConfig>,
    data_dir: PathBuf,
}

/// Mount `/api/local/mcp-servers*` backed by `CustomMcpStore::new(&data_dir)`.
pub fn routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    data_dir: PathBuf,
) -> Router<S> {
    let state = McpApiState { cfg, data_dir };
    Router::new()
        .route("/api/local/mcp-servers", get(api_list_servers).post(api_create_server))
        .route("/api/local/mcp-servers/{id}/enabled", put(api_set_enabled))
        .route("/api/local/mcp-servers/{id}/validate", post(api_validate_server))
        .route("/api/local/mcp-servers/{id}", delete(api_delete_server))
        .with_state(state)
}

#[derive(Debug, Deserialize)]
struct CreateMcpServerBody {
    id: String,
    name: String,
    transport: CustomMcpTransport,
    #[serde(default)]
    notes: String,
}

#[derive(Debug, Deserialize)]
struct SetEnabledBody {
    enabled: bool,
}

#[derive(Debug, Default, Deserialize)]
struct ValidateMcpServerBody {
    #[serde(default)]
    command_approved: bool,
    #[serde(default)]
    timeout_ms: Option<u64>,
}

fn err(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    (status, Json(json!({ "error": message.into(), "code": code }))).into_response()
}

fn owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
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
        Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Cloudflare Zero Trust Access header missing or email not allowlisted",
        ))
    }
}

fn map_custom_mcp_error(e: CustomMcpError) -> Response {
    let msg = e.to_string();
    match e {
        CustomMcpError::ApprovalRequired { .. } => {
            err(StatusCode::BAD_REQUEST, "approval_required", msg)
        }
        CustomMcpError::DuplicateId(_) => err(StatusCode::BAD_REQUEST, "duplicate_id", msg),
        CustomMcpError::InvalidServer(_) => err(StatusCode::BAD_REQUEST, "invalid_server", msg),
        CustomMcpError::NotFound(_) => err(StatusCode::NOT_FOUND, "not_found", msg),
        CustomMcpError::Mcp(_) => err(StatusCode::BAD_GATEWAY, "mcp_validation_failed", msg),
        CustomMcpError::Io(_) | CustomMcpError::Parse(_) => {
            err(StatusCode::INTERNAL_SERVER_ERROR, "store_error", msg)
        }
    }
}

async fn api_list_servers(State(st): State<McpApiState>, headers: HeaderMap) -> Response {
    if let Err(resp) = owner(&st.cfg, &headers) {
        return resp;
    }
    let store = CustomMcpStore::new(&st.data_dir);
    match store.list() {
        Ok(servers) => (StatusCode::OK, Json(json!({ "servers": servers }))).into_response(),
        Err(e) => map_custom_mcp_error(e),
    }
}

async fn api_create_server(
    State(st): State<McpApiState>,
    headers: HeaderMap,
    Json(body): Json<CreateMcpServerBody>,
) -> Response {
    if let Err(resp) = owner(&st.cfg, &headers) {
        return resp;
    }
    let server = CustomMcpServer {
        id: body.id.trim().to_string(),
        name: body.name.trim().to_string(),
        transport: body.transport,
        enabled: false,
        approved_command: false,
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        notes: body.notes,
    };
    let store = CustomMcpStore::new(&st.data_dir);
    match store.add(server) {
        Ok(created) => (StatusCode::CREATED, Json(created)).into_response(),
        Err(e) => map_custom_mcp_error(e),
    }
}

async fn api_set_enabled(
    State(st): State<McpApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<SetEnabledBody>,
) -> Response {
    if let Err(resp) = owner(&st.cfg, &headers) {
        return resp;
    }
    let store = CustomMcpStore::new(&st.data_dir);
    match store.set_enabled(id.trim(), body.enabled) {
        Ok(updated) => (StatusCode::OK, Json(updated)).into_response(),
        Err(e) => map_custom_mcp_error(e),
    }
}

async fn api_validate_server(
    State(st): State<McpApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<ValidateMcpServerBody>,
) -> Response {
    if let Err(resp) = owner(&st.cfg, &headers) {
        return resp;
    }
    let trimmed = id.trim().to_string();
    let store = CustomMcpStore::new(&st.data_dir);
    let server = match store.get(&trimmed) {
        Ok(Some(s)) => s,
        Ok(None) => return map_custom_mcp_error(CustomMcpError::NotFound(trimmed)),
        Err(e) => return map_custom_mcp_error(e),
    };

    let mut opts = SandboxValidationOptions {
        command_approved: body.command_approved,
        ..SandboxValidationOptions::default()
    };
    if let Some(ms) = body.timeout_ms {
        opts.timeout = Duration::from_millis(ms.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS));
    }

    match tokio::task::spawn_blocking(move || validate_mcp_server_sandboxed(&server, &opts)).await {
        Ok(Ok(report)) => (StatusCode::OK, Json(report)).into_response(),
        Ok(Err(e)) => map_custom_mcp_error(e),
        Err(join_err) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "validation_task_failed",
            format!("sandbox validation task failed: {join_err}"),
        ),
    }
}

async fn api_delete_server(
    State(st): State<McpApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(resp) = owner(&st.cfg, &headers) {
        return resp;
    }
    let store = CustomMcpStore::new(&st.data_dir);
    match store.remove(id.trim()) {
        Ok(removed) => (StatusCode::OK, Json(json!({ "removed": removed }))).into_response(),
        Err(e) => map_custom_mcp_error(e),
    }
}

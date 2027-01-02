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
use axum::routing::{get, post, put};
use axum::Router;
use chrono::{SecondsFormat, Utc};
use eva_mcp::{
    validate_mcp_server_sandboxed, CustomMcpError, CustomMcpServer, CustomMcpStore,
    CustomMcpTransport, SandboxValidationOptions, ServerChange,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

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
        .route("/api/local/mcp-servers/{id}/command", put(api_command_approval))
        .route("/api/local/mcp-servers/{id}/validate", post(api_validate_server))
        .route("/api/local/mcp-servers/{id}", put(api_edit_server).delete(api_delete_server))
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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandApprovalBody {
    approved: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EditServerBody {
    name: String,
    transport: CustomMcpTransport,
}

// Pin the definition displayed to the owner, including the actual command
// and its argument boundaries. Never include a command in the HTTP header.
fn revision(server: &CustomMcpServer) -> String {
    format!("\"{:x}\"", Sha256::digest(json!(server).to_string().as_bytes()))
}

fn shown(server: &CustomMcpServer) -> Value {
    let mut response = json!(server);
    response["revision"] = json!(revision(server));
    response
}

fn reviewed(headers: &HeaderMap, server: &CustomMcpServer) -> bool {
    // Older clients have no revision for the original actions.
    headers.get("if-match").is_none_or(|tag| tag.as_bytes() == revision(server).as_bytes())
}

fn changed() -> Response {
    err(StatusCode::PRECONDITION_FAILED, "changed", "The server changed. Refresh the list and review it again.")
}

fn change(st: &McpApiState, headers: &HeaderMap, id: &str, action: ServerChange) -> Response {
    let deleting = matches!(action, ServerChange::Remove);
    let store = CustomMcpStore::new(&st.data_dir);
    match store.change_if(id.trim(), |server| reviewed(headers, server), action) {
        Ok(Some(server)) if deleting => Json(json!({ "removed": server })).into_response(),
        Ok(Some(server)) => Json(shown(&server)).into_response(),
        Ok(None) => changed(),
        Err(e) => map_custom_mcp_error(e),
    }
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
        Ok(servers) => Json(json!({ "servers": servers.iter().map(shown).collect::<Vec<_>>() })).into_response(),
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
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true),
        notes: body.notes,
    };
    let store = CustomMcpStore::new(&st.data_dir);
    match store.add(server) {
        Ok(created) => (StatusCode::CREATED, Json(shown(&created))).into_response(),
        Err(e) => map_custom_mcp_error(e),
    }
}

async fn api_edit_server(
    State(st): State<McpApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<EditServerBody>,
) -> Response {
    if let Err(resp) = owner(&st.cfg, &headers) {
        return resp;
    }
    if !headers.contains_key("if-match") {
        return changed();
    }
    change(&st, &headers, &id, ServerChange::Edit {
        name: body.name.trim().to_owned(),
        transport: body.transport,
    })
}

// The terminal also requires explicit consent for a local command. A one-off
// connection test and the daemon's own enable switch never imply that consent.
async fn api_command_approval(
    State(st): State<McpApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<CommandApprovalBody>,
) -> Response {
    if let Err(resp) = owner(&st.cfg, &headers) {
        return resp;
    }
    if !headers.contains_key("if-match") {
        return changed();
    }
    change(&st, &headers, &id, ServerChange::CommandApproval(body.approved))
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
    change(&st, &headers, &id, ServerChange::Enabled(body.enabled))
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
        Ok(Some(s)) if !reviewed(&headers, &s) => return changed(),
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
    change(&st, &headers, &id, ServerChange::Remove)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn editing_a_server_resets_access_and_rejects_an_old_tabs_review() {
        let home = tempfile::tempdir().unwrap();
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let state = McpApiState { cfg: Arc::new(cfg), data_dir: home.path().to_owned() };
        let store = CustomMcpStore::new(home.path());
        let mut saved = CustomMcpServer::new_http("demo", "Demo", "https://example.com/tools");
        saved.enabled = true;
        saved.approved_command = true;
        saved.notes = "Keep".into();
        store.add(saved.clone()).unwrap();
        let path = || AxumPath(saved.id.clone());
        let edit = |headers, command: &str| api_edit_server(State(state.clone()), headers, path(), Json(EditServerBody {
            name: "Updated".into(),
            transport: CustomMcpTransport::Stdio {
                command: command.into(), args: vec!["a b".into(), "".into()], env_keys: vec![],
            },
        }));
        let mut headers = HeaderMap::new();
        assert_eq!(edit(headers.clone(), "demo").await.status(), StatusCode::FORBIDDEN);
        headers.insert("cf-access-authenticated-user-email", "owner@example.com".parse().unwrap());
        assert_eq!(edit(headers.clone(), "demo").await.status(), StatusCode::PRECONDITION_FAILED);
        headers.insert("if-match", revision(&saved).parse().unwrap());
        assert_eq!(edit(headers.clone(), "").await.status(), StatusCode::BAD_REQUEST);
        assert_eq!(store.get("demo").unwrap(), Some(saved.clone()));
        assert_eq!(edit(headers.clone(), "demo").await.status(), StatusCode::OK);
        let updated = store.get("demo").unwrap().unwrap();
        assert!(!updated.enabled && !updated.approved_command);
        assert_eq!(updated.notes, "Keep");
        assert_ne!(revision(&updated), revision(&saved));
        assert_eq!(edit(headers.clone(), "other").await.status(), StatusCode::PRECONDITION_FAILED);
        let stale = StatusCode::PRECONDITION_FAILED;
        assert_eq!(api_set_enabled(State(state.clone()), headers.clone(), path(), Json(SetEnabledBody { enabled: true })).await.status(), stale);
        assert_eq!(api_validate_server(State(state.clone()), headers.clone(), path(), Json(ValidateMcpServerBody::default())).await.status(), stale);
        assert_eq!(api_delete_server(State(state.clone()), headers.clone(), path()).await.status(), stale);
        let approval = |headers, approved| api_command_approval(State(state.clone()), headers, path(), Json(CommandApprovalBody { approved }));
        assert_eq!(approval(headers.clone(), true).await.status(), stale);
        assert_eq!(store.get("demo").unwrap(), Some(updated.clone()));
        headers.insert("if-match", revision(&updated).parse().unwrap());
        assert_eq!(approval(headers.clone(), true).await.status(), StatusCode::OK);
        let approved = store.get("demo").unwrap().unwrap();
        assert!(approved.approved_command && !approved.enabled);
        headers.insert("if-match", revision(&approved).parse().unwrap());
        assert_eq!(approval(headers, false).await.status(), StatusCode::OK);
        assert_eq!(store.get("demo").unwrap(), Some(updated));
    }
}

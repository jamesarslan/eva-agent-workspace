//! HTTP routes exposing Stage 7 built-in Makers under `/api/local/makers*`.
//!
//! All routes are mounted behind the daemon's bearer-auth layer (`require_api_bearer`) and
//! enforce Cloudflare Zero Trust Access when configured. Built-in makers are Guarded:
//! staged skills are validated and deleted on error (including secret detection), scaffolded
//! MCP servers are never executed without explicit `command_approved: true`, and all outputs
//! start disabled (`enabled: false`).

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use chrono::{SecondsFormat, Utc};
use eva_factory::{built_in_makers, scaffold_mcp_server, scaffold_skill};
use eva_mcp::{
    validate_mcp_server_sandboxed, CustomMcpError, CustomMcpServer, CustomMcpStore,
    CustomMcpTransport, SandboxValidationOptions,
};
use serde::Deserialize;
use serde_json::json;

use crate::config::EvaConfig;

const MIN_TIMEOUT_MS: u64 = 100;
const MAX_TIMEOUT_MS: u64 = 60_000;

/// Shared state for `/api/local/makers*`.
#[derive(Clone)]
pub struct MakersApiState {
    cfg: Arc<EvaConfig>,
    data_dir: PathBuf,
}

/// Mount `/api/local/makers*` backed by `<data_dir>/skills-staged`, `<data_dir>/mcp-staged`,
/// and `CustomMcpStore::new(&data_dir)`.
pub fn routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    data_dir: PathBuf,
) -> Router<S> {
    let state = MakersApiState { cfg, data_dir };
    Router::new()
        .route("/api/local/makers", get(api_list_makers))
        .route("/api/local/makers/skill", post(api_make_skill))
        .route("/api/local/makers/mcp", post(api_make_mcp))
        .with_state(state)
}

#[derive(Debug, Deserialize)]
struct MakeSkillBody {
    name: String,
    description: String,
    instructions: String,
}

#[derive(Debug, Deserialize)]
struct MakeMcpBody {
    id: String,
    name: String,
    tool_name: String,
    tool_description: String,
    #[serde(default)]
    validate: bool,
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

async fn api_list_makers(State(st): State<MakersApiState>, headers: HeaderMap) -> Response {
    if let Err(resp) = owner(&st.cfg, &headers) {
        return resp;
    }
    (StatusCode::OK, Json(json!({ "makers": built_in_makers() }))).into_response()
}

async fn api_make_skill(
    State(st): State<MakersApiState>,
    headers: HeaderMap,
    Json(body): Json<MakeSkillBody>,
) -> Response {
    if let Err(resp) = owner(&st.cfg, &headers) {
        return resp;
    }
    let staged_root = st.data_dir.join("skills-staged");
    match scaffold_skill(&staged_root, &body.name, &body.description, &body.instructions) {
        Ok(result) => (StatusCode::CREATED, Json(result)).into_response(),
        Err(msg) => err(StatusCode::BAD_REQUEST, "invalid_skill", msg),
    }
}

async fn api_make_mcp(
    State(st): State<MakersApiState>,
    headers: HeaderMap,
    Json(body): Json<MakeMcpBody>,
) -> Response {
    if let Err(resp) = owner(&st.cfg, &headers) {
        return resp;
    }

    let trimmed_id = body.id.trim().to_string();
    let store = CustomMcpStore::new(&st.data_dir);
    match store.get(&trimmed_id) {
        Ok(Some(_)) => {
            return map_custom_mcp_error(CustomMcpError::DuplicateId(trimmed_id));
        }
        Ok(None) => {}
        Err(e) => return map_custom_mcp_error(e),
    }

    let staged_root = st.data_dir.join("mcp-staged");
    let scaffold = match scaffold_mcp_server(
        &staged_root,
        &body.id,
        &body.name,
        &body.tool_name,
        &body.tool_description,
    ) {
        Ok(s) => s,
        Err(msg) => return err(StatusCode::BAD_REQUEST, "invalid_mcp_scaffold", msg),
    };

    let server = CustomMcpServer {
        id: scaffold.id.clone(),
        name: scaffold.name.clone(),
        transport: CustomMcpTransport::Stdio {
            command: scaffold.command.clone(),
            args: scaffold.args.clone(),
            env_keys: Vec::new(),
        },
        enabled: false,
        approved_command: body.validate && body.command_approved,
        created_at: Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true),
        notes: format!("Scaffolded by MCP Maker (tool: {})", scaffold.tool_name),
    };

    let validation = if body.validate {
        let mut opts = SandboxValidationOptions {
            command_approved: body.command_approved,
            ..SandboxValidationOptions::default()
        };
        if let Some(ms) = body.timeout_ms {
            opts.timeout = Duration::from_millis(ms.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS));
        }
        let server_for_validation = server.clone();
        match tokio::task::spawn_blocking(move || {
            validate_mcp_server_sandboxed(&server_for_validation, &opts)
        })
        .await
        {
            Ok(Ok(report)) => Some(report),
            Ok(Err(e)) => {
                let _ = fs::remove_dir_all(&scaffold.dir);
                return map_custom_mcp_error(e);
            }
            Err(join_err) => {
                let _ = fs::remove_dir_all(&scaffold.dir);
                return err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "validation_task_failed",
                    format!("sandbox validation task failed: {join_err}"),
                );
            }
        }
    } else {
        None
    };

    let created = match store.add(server) {
        Ok(saved) => saved,
        Err(e) => {
            let _ = fs::remove_dir_all(&scaffold.dir);
            return map_custom_mcp_error(e);
        }
    };

    (
        StatusCode::CREATED,
        Json(json!({
            "server": created,
            "scaffold": scaffold,
            "validation": validation,
        })),
    )
        .into_response()
}

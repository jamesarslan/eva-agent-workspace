//! Unified Streamable HTTP MCP Server endpoint (`POST /api/local/mcp`).
//!
//! Exposes Eva's native workspace batteries, interactive question/checklist tools, and federated
//! plugin / custom MCP servers behind `require_api_bearer` + `check_cf_access` using
//! `eva_mcp::server::handle_http_json_with_protocol`.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::post;
use axum::Router;
use eva_harness::tools::ask_user::{ask_user_schema, parse_ask_user_batch};
use eva_harness::tools::todo::{apply_todo_args, update_todo_schema};
use eva_harness::{ToolContext, Workspace};
use eva_mcp::server::{
    handle_http_json_with_protocol, materialize_tool_result, BoxFuture, McpResource,
    McpResourceContents, McpServerError, McpServerHandler, ServerContentBlock, ServerToolResult,
    DEFAULT_LARGE_OUTPUT_BYTES,
};
use eva_mcp::{
    ContentBlock, CustomMcpStore, McpClient, McpToolDef, ServerInfo, ToolAnnotations,
    HEADER_PROTOCOL_VERSION,
};
use eva_plugins::access::{App, Caller, Says, Who};
use eva_plugins::{AccountView, PathLookup, PluginStore};
use serde_json::{json, Value};

use crate::config::EvaConfig;
use crate::db::EvaDb;
use crate::harness_chat::custom_server_to_plugin_config;
use crate::questions_api::QuestionBroker;
use crate::route::{self, BinEnv};

const DEFAULT_MCP_ASK_TIMEOUT_SECS: u64 = 105;
const MAX_MCP_ASK_TIMEOUT_SECS: u64 = 600;

#[derive(Clone)]
struct EvaMcpServerState {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    questions: Arc<QuestionBroker>,
}

/// Marks the endpoint that Eva gives to a chat.
#[derive(Clone, Copy)]
struct ChatCore {
    /// The agent keeps its own memory, so it neither reads nor writes shared notes.
    own_memory: bool,
}

impl ChatCore {
    /// Why a chat does not get this tool.
    fn hides(self, tool: &str) -> Option<&'static str> {
        if tool.starts_with("eva_plugin") {
            Some("Use the plugin servers shared with this Chat.")
        } else if self.own_memory && tool.starts_with("eva_memory") {
            Some("This agent keeps its own memory and does not use shared notes.")
        } else {
            None
        }
    }
}

#[derive(Clone)]
struct EvaMcpHandler {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    questions: Arc<QuestionBroker>,
    actor: String,
    chat_core: Option<ChatCore>,
}

fn tool_def(
    name: &str,
    title: &str,
    description: &str,
    input_schema: Value,
    read_only: bool,
    destructive: bool,
) -> McpToolDef {
    McpToolDef {
        name: name.to_string(),
        title: Some(title.to_string()),
        description: Some(description.to_string()),
        input_schema,
        annotations: Some(ToolAnnotations {
            title: Some(title.to_string()),
            read_only_hint: Some(read_only),
            destructive_hint: Some(destructive),
            idempotent_hint: Some(read_only),
            open_world_hint: Some(false),
        }),
    }
}

fn eva_tool_catalog() -> Vec<McpToolDef> {
    vec![
        eva_mcp::visuals::definition(),
        tool_def("eva_work_plan", "Draft a Work plan", eva_kits::brief::DESCRIPTION, eva_kits::brief::schema(), true, false),
        tool_def(
            "eva_ask_user",
            "Ask User Structured Questions",
            "Present 1 to 6 structured clarifying questions in Eva's chat UI and wait for the user's answers.",
            ask_user_schema(),
            true,
            false,
        ),
        tool_def(
            "eva_todo_update",
            "Update Live Task Checklist",
            "Create, update, or clear the live task checklist shown in the active Eva chat thread.",
            update_todo_schema(),
            false,
            false,
        ),
        tool_def(
            "eva_projects_list",
            "List Projects",
            "List configured Eva project folders and their chat counts.",
            json!({ "type": "object", "properties": {} }),
            true,
            false,
        ),
        tool_def(
            "eva_runs_list",
            "List Workbench Runs",
            "List active and recent Workbench (wb) runs.",
            json!({
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "enum": ["all", "active", "recent"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                }
            }),
            true,
            false,
        ),
        tool_def(
            "eva_runs_start",
            "Start Workbench Run",
            "Start a background Workbench (wb) run for a coding or planning task.",
            json!({
                "type": "object",
                "properties": {
                    "task": { "type": "string", "description": "Task description for the run." },
                    "repo": { "type": "string", "description": "Optional repository path or \"scratch\"." },
                    "profile": { "type": "string", "description": "Optional harness profile (e.g. freehand, omp-gemini)." },
                    "workflow": { "type": "string", "enum": ["explain-loop", "sdlc", "direct"] }
                },
                "required": ["task"]
            }),
            false,
            false,
        ),
        tool_def(
            "eva_memory_search",
            "Search Eva Memory",
            "Search Eva's FTS5 memory archive and opt-in global/folder scoped memories, returning core memory context.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "scope": { "type": "string", "description": "Optional scope ID (e.g. global or folder_<hash>)." },
                    "folder": { "type": "string", "description": "Optional folder path to match folder-scoped memory." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50 }
                },
                "required": ["query"]
            }),
            true,
            false,
        ),
        tool_def(
            "eva_memory_remember",
            "Save Fact to Memory",
            "Store or update a concise fact in Eva's core memory. At most 240 characters.",
            json!({
                "type": "object",
                "properties": {
                    "key": { "type": "string" },
                    "value": { "type": "string" },
                    "category": { "type": "string" }
                },
                "required": ["key", "value"]
            }),
            false,
            false,
        ),
        tool_def(
            "eva_memory_scope_list",
            "List Memory Scopes",
            "List Eva's configured global and folder memory scopes and opt-in flags.",
            json!({ "type": "object", "properties": {} }),
            true,
            false,
        ),
        tool_def(
            "eva_memory_scope_bind",
            "Bind Folder Memory Scope",
            "Enable or configure a global or folder-scoped memory scope for best practices and lessons.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Folder path to bind, or omit for global scope." },
                    "label": { "type": "string" },
                    "enabled": { "type": "boolean" },
                    "auto_practices": { "type": "boolean" }
                }
            }),
            false,
            false,
        ),
        tool_def(
            "eva_memory_record",
            "Record Scoped Memory",
            "Record a constraint, decision, procedure, or lesson in global or folder memory (rejects secrets).",
            json!({
                "type": "object",
                "properties": {
                    "scope_id": { "type": "string" },
                    "folder": { "type": "string" },
                    "kind": { "type": "string", "enum": ["constraint", "decision", "procedure", "lesson"] },
                    "title": { "type": "string" },
                    "body": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["title", "body"]
            }),
            false,
            false,
        ),
        tool_def(
            "eva_memory_rate",
            "Rate Scoped Memory",
            "Mark a scoped memory entry as helpful or unhelpful to improve future ranking.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "helpful": { "type": "boolean" }
                },
                "required": ["id", "helpful"]
            }),
            false,
            false,
        ),
        tool_def(
            "eva_spaces_save",
            "Save Page to Space",
            "Create or update a Markdown note page inside an Eva Space.",
            json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "space": { "type": "string" },
                    "title": { "type": "string" },
                    "body_md": { "type": "string" }
                },
                "required": ["space", "title", "body_md"]
            }),
            false,
            false,
        ),
        tool_def(
            "eva_web_read",
            "Read Web Page",
            "Fetch and read a web page as clean Markdown text.",
            json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string" },
                    "start_word": { "type": "integer" }
                },
                "required": ["url"]
            }),
            true,
            false,
        ),
        tool_def(
            "eva_web_search",
            "Search the Web",
            "Search the web and get titles, addresses, dates and short summaries. No key or account is needed. Read a result with eva_web_read.",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "recent": { "type": "boolean", "description": "True for news: only pages of about the past week." },
                    "limit": { "type": "integer" }
                },
                "required": ["query"]
            }),
            true,
            false,
        ),
        tool_def(
            "eva_skills_list",
            "List Eva Skills",
            "List available starter kit skills, FreeHand battery skills, and local skill folders.",
            json!({ "type": "object", "properties": {} }),
            true,
            false,
        ),
        tool_def(
            "eva_skills_read",
            "Read Eva Skill",
            "Read the full SKILL.md (or relative file) for a named skill.",
            json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "kit": { "type": "string" },
                    "file": { "type": "string" }
                },
                "required": ["name"]
            }),
            true,
            false,
        ),
        tool_def(
            "eva_send_file",
            "Deliver Rendered Image or File in Web Chat",
            "Validate a generated image or artifact file (e.g. PNG/WebP render, PDF, .blend, .glb) under Eva's allowed workspace/artifact roots and return an authenticated Web Chat URL and Markdown embed (`![caption](/api/files/artifact?path=...)`). Always include the returned `markdown` verbatim in your reply so the user sees images inline.",
            json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the generated file under an allowed workspace, artifact, blender-workspace, or temp folder." },
                    "caption": { "type": "string", "description": "Optional short caption or alt text for inline display." }
                },
                "required": ["path"]
            }),
            true,
            false,
        ),
        tool_def(
            "eva_plugins_list",
            "List Connected Plugins",
            "List configured Eva plugin accounts and enabled custom MCP servers (never exposes secrets).",
            json!({ "type": "object", "properties": {} }),
            true,
            false,
        ),
        tool_def(
            "eva_plugin_load",
            "Load Plugin Tools",
            "Connect to a configured plugin account or custom MCP server and list its available tools.",
            json!({
                "type": "object",
                "properties": {
                    "plugin": { "type": "string", "description": "Account ID, account name, service slug, or custom MCP server ID." }
                },
                "required": ["plugin"]
            }),
            true,
            false,
        ),
        tool_def(
            "eva_plugin_call",
            "Call Plugin Tool",
            "Invoke one tool on a configured plugin account or custom MCP server with automatic large-output materialization.",
            json!({
                "type": "object",
                "properties": {
                    "plugin": { "type": "string" },
                    "tool": { "type": "string" },
                    "arguments": { "type": "object" }
                },
                "required": ["plugin", "tool"]
            }),
            false,
            false,
        ),
    ]
}

fn convert_client_blocks(blocks: Vec<ContentBlock>) -> Vec<ServerContentBlock> {
    blocks
        .into_iter()
        .map(|b| match b {
            ContentBlock::Text(text) => ServerContentBlock::Text { text },
            ContentBlock::Image { mime_type } => ServerContentBlock::Text {
                text: format!(
                    "[image content ({})]",
                    mime_type.as_deref().unwrap_or("application/octet-stream")
                ),
            },
            ContentBlock::Audio { mime_type } => ServerContentBlock::Text {
                text: format!(
                    "[audio content ({})]",
                    mime_type.as_deref().unwrap_or("application/octet-stream")
                ),
            },
            ContentBlock::Resource {
                uri,
                mime_type,
                text,
            } => ServerContentBlock::Resource {
                resource: McpResourceContents {
                    uri: uri.unwrap_or_else(|| "eva://resource".to_string()),
                    mime_type,
                    text,
                    blob: None,
                },
            },
            ContentBlock::ResourceLink {
                uri,
                name,
                mime_type,
            } => ServerContentBlock::ResourceLink {
                uri,
                name,
                description: None,
                mime_type,
            },
            ContentBlock::Other { kind } => ServerContentBlock::Text {
                text: format!("[unsupported content block: {kind}]"),
            },
        })
        .collect()
}

/// Why an app gave no answer, without anything that looks like a key.
fn failed(app: &str, error: &eva_mcp::McpError) -> String {
    format!("{app}: {}", crate::secrets::without_keys(&error.about(app)))
}

/// Keep the list an app just gave, and what the person chose for it.
fn listed(data_dir: &Path, account: &str, tools: &[eva_mcp::McpToolDef]) -> Result<App, String> {
    PluginStore::open_default(data_dir).and_then(|store| store.saw_tools(account, tools)).map_err(|e| e.to_string())
}

fn resolve_federated_plugin_config(
    data_dir: &PathBuf,
    plugin_query: &str,
) -> Result<(String, eva_mcp::PluginConfig, Option<AccountView>), String> {
    let query = plugin_query.trim();
    if query.is_empty() {
        return Err("Provide a plugin account ID, name, service slug, or custom MCP server ID.".into());
    }
    if let Ok(store) = PluginStore::open_default(data_dir) {
        if let Some(acct) = store.find_account_any(query).ok().filter(AccountView::open_to_programs) {
            let cfg = store
                .mcp_config(&acct.id, &PathLookup)
                .map_err(|e| e.to_string())?;
            return Ok((acct.service_label.clone(), cfg, Some(acct)));
        }
    }
    if let Ok(Some(srv)) = CustomMcpStore::new(data_dir).get(query) {
        if !srv.enabled {
            return Err(format!("Custom MCP server '{}' is disabled.", srv.id));
        }
        let cfg = custom_server_to_plugin_config(&srv).map_err(|e| e.to_string())?;
        return Ok((srv.name, cfg, None));
    }
    Err(format!("No configured plugin or enabled custom MCP server matched '{query}'."))
}

impl EvaMcpHandler {
    fn thread_coords(&self, args: &Value) -> (String, String) {
        let (active_dot, active_thread) = self.questions.active_thread();
        let dot_id = args
            .get("dot_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or(active_dot);
        let thread_id = args
            .get("thread_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or(active_thread);
        (dot_id, thread_id)
    }

    async fn handle_ask_user(&self, args: Value) -> Result<ServerToolResult, McpServerError> {
        let batch = parse_ask_user_batch(&args).map_err(McpServerError::invalid_params)?;
        let (dot_id, thread_id) = self.thread_coords(&args);
        let wait = args.get("wait").and_then(Value::as_bool).unwrap_or(true);
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_MCP_ASK_TIMEOUT_SECS)
            .clamp(1, MAX_MCP_ASK_TIMEOUT_SECS);

        if !wait {
            let (registered, _rx) = self.questions.register(&dot_id, &thread_id, batch);
            return ServerToolResult::json(&json!({
                "status": "pending",
                "batch_id": registered.id,
                "dot_id": dot_id,
                "thread_id": thread_id,
            }));
        }

        match self
            .questions
            .ask_async(&dot_id, &thread_id, batch, Duration::from_secs(timeout_secs))
            .await
        {
            Ok(resp) => ServerToolResult::json(&resp),
            Err(msg) => Ok(ServerToolResult::error_text(msg)),
        }
    }

    fn handle_todo_update(&self, args: Value) -> Result<ServerToolResult, McpServerError> {
        let (dot_id, thread_id) = self.thread_coords(&args);
        let mut current = self.questions.get_todos(&dot_id, &thread_id);
        let updated = apply_todo_args(&mut current, &args).map_err(McpServerError::invalid_params)?;
        self.questions.set_todos(&dot_id, &thread_id, updated.clone());
        ServerToolResult::json(&json!({
            "ok": true,
            "dot_id": dot_id,
            "thread_id": thread_id,
            "items": updated,
        }))
    }

    fn handle_web_tool(&self, tool_name: &str, args: Value) -> Result<ServerToolResult, McpServerError> {
        if !self.cfg.web.enabled {
            return Ok(ServerToolResult::error_text(
                "Web tools are disabled in Eva's configuration.",
            ));
        }
        let tools = crate::web_search::tools(&self.cfg, &self.db);
        let Some(tool) = tools.into_iter().find(|t| t.name() == tool_name) else {
            return Ok(ServerToolResult::error_text(eva_webtools::SEARCH_OFF));
        };
        let ws_dir = self.db.data_dir().join("workspaces").join("mcp");
        let _ = std::fs::create_dir_all(&ws_dir);
        let ws = Workspace::new(&ws_dir)
            .map_err(|e| McpServerError::internal(format!("workspace init failed: {e}")))?;
        let cancel = AtomicBool::new(false);
        let ctx = ToolContext { command_timeout_max: Duration::from_secs(30), output_limit: 32 * 1024, ..ToolContext::new(&ws, &cancel) };
        let output = tool.run(args, &ctx);
        if output.is_error {
            Ok(ServerToolResult::error_text(output.content))
        } else {
            let cache_dir = self.db.data_dir().join("mcp-attachments");
            let raw = ServerToolResult::text(output.content);
            materialize_tool_result(&cache_dir, raw, DEFAULT_LARGE_OUTPUT_BYTES)
                .map_err(|e| McpServerError::internal(e.to_string()))
        }
    }

    fn handle_skills_list(&self) -> Result<ServerToolResult, McpServerError> {
        let mut skills = Vec::new();
        for kit in eva_kits::list_kits() {
            for s in kit.skills {
                skills.push(json!({
                    "name": s.name,
                    "description": s.description,
                    "source": format!("kit:{}", kit.id),
                }));
            }
        }
        for asset in eva_kits::all_freehand_assets() {
            if let Some(rest) = asset.rel_path.strip_prefix("skills/") {
                if let Some(name) = rest.strip_suffix("/SKILL.md") {
                    skills.push(json!({
                        "name": name,
                        "description": "Eva FreeHand battery skill",
                        "source": "freehand-battery",
                    }));
                }
            }
        }
        for disc in crate::agent::discover_skills(&self.cfg.connectors.skills_dirs) {
            skills.push(json!({
                "name": disc.name,
                "description": disc.preview,
                "source": "local",
                "path": disc.path,
            }));
        }
        ServerToolResult::json(&json!({ "skills": skills }))
    }

    fn handle_skills_read(&self, args: Value) -> Result<ServerToolResult, McpServerError> {
        let name = args
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| McpServerError::invalid_params("missing required string 'name'"))?;
        let rel_file = args
            .get("file")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("SKILL.md");

        if let Some(kit_id) = args
            .get("kit")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Ok(data) = eva_kits::load_skill(kit_id, name) {
                if let Some(content) = data.files.get(rel_file) {
                    return Ok(ServerToolResult::text(content.clone()));
                }
            }
        }
        for kit in eva_kits::list_kits() {
            if let Ok(data) = eva_kits::load_skill(&kit.id, name) {
                if let Some(content) = data.files.get(rel_file) {
                    return Ok(ServerToolResult::text(content.clone()));
                }
            }
        }
        let target_battery = format!("skills/{name}/{rel_file}");
        for asset in eva_kits::all_freehand_assets() {
            if asset.rel_path == target_battery {
                return Ok(ServerToolResult::text(asset.content));
            }
        }
        for disc in crate::agent::discover_skills(&self.cfg.connectors.skills_dirs) {
            if disc.name.eq_ignore_ascii_case(name) {
                if let Ok(content) = std::fs::read_to_string(&disc.path) {
                    return Ok(ServerToolResult::text(content));
                }
            }
        }
        Ok(ServerToolResult::error_text(format!(
            "Skill '{name}' ({rel_file}) was not found."
        )))
    }

    fn handle_send_file(&self, args: Value) -> Result<ServerToolResult, McpServerError> {
        let raw_path = args
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| McpServerError::invalid_params("missing required string 'path'"))?;
        let caption = args
            .get("caption")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let data_dir = self.db.data_dir();
        let validated = match crate::artifacts_api::validate_artifact_path(&data_dir, &self.db, raw_path) {
            Ok(v) => v,
            Err(err) => return Ok(ServerToolResult::error_text(err.message)),
        };
        let delivered = crate::artifacts_api::delivered_from_validated(&validated, caption);
        let markdown = crate::artifacts_api::format_artifact_markdown(&delivered);
        self.db.append_audit(
            &self.actor,
            "mcp_send_file",
            &format!("{} ({} bytes)", validated.file_name, validated.size_bytes),
        );
        ServerToolResult::json(&json!({
            "ok": true,
            "artifact_url": delivered.artifact_url,
            "markdown": markdown,
            "is_image": validated.is_image,
            "size_bytes": validated.size_bytes,
            "mime": validated.mime,
            "file_name": validated.file_name,
        }))
    }

    fn handle_plugins_list(&self) -> Result<ServerToolResult, McpServerError> {
        let data_dir = self.db.data_dir();
        let mut plugins = Vec::new();
        if let Ok(store) = PluginStore::open_default(&data_dir) {
            if let Ok(accounts) = store.list_accounts(None) {
                // Eva cannot tell which agent asks here, so an app of some agents is left out.
                for acct in accounts.into_iter().filter(AccountView::open_to_programs) {
                    plugins.push(json!({
                        "kind": "plugin",
                        "id": acct.id,
                        "name": acct.name,
                        "service": acct.service,
                        "service_label": acct.service_label,
                        "ready": acct.ready,
                        "read_only": acct.read_only,
                        "allowed_tools": acct.allowed_tools,
                    }));
                }
            }
        }
        if let Ok(servers) = CustomMcpStore::new(&data_dir).list() {
            for srv in servers {
                if !srv.enabled {
                    continue;
                }
                plugins.push(json!({
                    "kind": "custom_mcp",
                    "id": srv.id,
                    "name": srv.name,
                    "enabled": srv.enabled,
                    "notes": srv.notes,
                }));
            }
        }
        ServerToolResult::json(&json!({ "plugins": plugins }))
    }

    fn handle_plugin_load(&self, args: Value) -> Result<ServerToolResult, McpServerError> {
        let query = args
            .get("plugin")
            .and_then(Value::as_str)
            .ok_or_else(|| McpServerError::invalid_params("missing required string 'plugin'"))?;
        let data_dir = self.db.data_dir();
        let (label, mut cfg, account) = match resolve_federated_plugin_config(&data_dir, query) {
            Ok(v) => v,
            Err(msg) => return Ok(ServerToolResult::error_text(msg)),
        };
        cfg.timeouts.initialize = cfg.timeouts.initialize.min(Duration::from_secs(10));
        cfg.timeouts.list_tools = cfg.timeouts.list_tools.min(Duration::from_secs(10));
        cfg.timeouts.shutdown = cfg.timeouts.shutdown.min(Duration::from_secs(3));
        let client = match McpClient::connect(&cfg) {
            Ok(c) => c,
            Err(e) => return Ok(ServerToolResult::error_text(failed(&label, &e))),
        };
        let defs = client.list_tools();
        let _ = client.shutdown();
        match defs {
            Ok(mut tools) => {
                if let Some(account) = account {
                    match listed(&data_dir, &account.id, &tools) {
                        Ok(app) => tools.retain(|tool| app.shows(tool)),
                        Err(why) => return Ok(ServerToolResult::error_text(why)),
                    }
                }
                ServerToolResult::json(&json!({
                    "plugin": query,
                    "label": label,
                    "tools": tools,
                }))
            }
            Err(e) => Ok(ServerToolResult::error_text(failed(&label, &e))),
        }
    }

    fn handle_plugin_call(&self, args: Value) -> Result<ServerToolResult, McpServerError> {
        let query = args
            .get("plugin")
            .and_then(Value::as_str)
            .ok_or_else(|| McpServerError::invalid_params("missing required string 'plugin'"))?;
        let tool_name = args
            .get("tool")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| McpServerError::invalid_params("missing required string 'tool'"))?;
        let tool_args = args
            .get("arguments")
            .cloned()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));

        let data_dir = self.db.data_dir();
        let (label, mut cfg, account) = match resolve_federated_plugin_config(&data_dir, query) {
            Ok(v) => v,
            Err(msg) => return Ok(ServerToolResult::error_text(msg)),
        };
        cfg.timeouts.initialize = cfg.timeouts.initialize.min(Duration::from_secs(10));
        cfg.timeouts.call_tool = cfg.timeouts.call_tool.min(Duration::from_secs(30));
        cfg.timeouts.shutdown = cfg.timeouts.shutdown.min(Duration::from_secs(3));

        let client = match McpClient::connect(&cfg) {
            Ok(c) => c,
            Err(e) => return Ok(ServerToolResult::error_text(failed(&label, &e))),
        };
        if let Some(account) = account {
            let refused = match client.list_tools() {
                Ok(tools) => match tools.iter().find(|tool| tool.name == tool_name) {
                    Some(tool) => listed(&data_dir, &account.id, &tools).map_or_else(Some, |app| {
                        let answer = app.decide(tool, &tool_args, &data_dir, &Caller { who: Who::Outside, only_reads: false });
                        (answer.says != Says::Allow).then_some(answer.why)
                    }),
                    None => Some(format!("{label} has no tool named '{tool_name}'.")),
                },
                Err(e) => Some(failed(&label, &e)),
            };
            if let Some(reason) = refused {
                let _ = client.shutdown();
                return Ok(ServerToolResult::error_text(reason));
            }
        }
        let call_res = client.call_tool(tool_name, tool_args, Some(Duration::from_secs(30)), None);
        let _ = client.shutdown();
        match call_res {
            Ok(res) => {
                let server_res = ServerToolResult::with_blocks(
                    convert_client_blocks(res.content),
                    res.is_error,
                );
                let cache_dir = data_dir.join("mcp-attachments");
                materialize_tool_result(&cache_dir, server_res, DEFAULT_LARGE_OUTPUT_BYTES)
                    .map_err(|e| McpServerError::internal(e.to_string()))
            }
            Err(e) => Ok(ServerToolResult::error_text(failed(&label, &e))),
        }
    }
}

impl McpServerHandler for EvaMcpHandler {
    fn server_info(&self) -> ServerInfo {
        ServerInfo {
            name: "eva-core".to_string(),
            version: Some(crate::VERSION.to_string()),
        }
    }

    fn instructions(&self) -> Option<String> {
        if self.chat_core.is_some() {
            return Some("Use eva_create_visual for charts, pictures and PDFs, eva_ask_user for questions, eva_todo_update for checklists and eva_send_file to deliver files. Use the separate approved servers for plugin tools.".into());
        }
        Some(
            "Use eva_create_visual for charts, pictures and PDFs, eva_ask_user for structured clarifying questions, \
             eva_todo_update for live checklists, eva_send_file to embed rendered images or \
             deliverable files inline in Web Chat, eva_runs_* / eva_projects_list / eva_memory_* / \
             eva_spaces_save for workspace batteries, and eva_plugins_list / eva_plugin_load / \
             eva_plugin_call to access connected plugins."
                .to_string(),
        )
    }

    fn list_tools(&self) -> BoxFuture<'_, Result<Vec<McpToolDef>, McpServerError>> {
        Box::pin(async move {
            let mut tools = eva_tool_catalog();
            if self.chat_core.is_none() && eva_images::enabled(&self.db.data_dir(), eva_images::Audience::Mcp) {
                tools.push(eva_mcp::visuals::image_definition());
            }
            if let Some(chat) = self.chat_core {
                tools.retain(|tool| chat.hides(&tool.name).is_none());
            }
            Ok(tools)
        })
    }

    fn call_tool(
        &self,
        name: String,
        arguments: Value,
    ) -> BoxFuture<'_, Result<ServerToolResult, McpServerError>> {
        Box::pin(async move {
            if let Some(reason) = self.chat_core.and_then(|chat| chat.hides(&name)) {
                return Err(McpServerError::method_not_found(reason));
            }
            match name.as_str() {
                eva_images::NAME if self.chat_core.is_none() => {
                    if crate::secret_values::in_call(&self.db, &name, &arguments) {
                        return Ok(ServerToolResult::error_text("Leave secrets out of the image description."));
                    }
                    let data = self.db.data_dir();
                    tokio::task::spawn_blocking(move || eva_mcp::visuals::image_reply(&data, &arguments))
                        .await
                        .map_err(|_| McpServerError::internal("Eva could not make the image."))
                }
                eva_mcp::visuals::NAME => {
                    if crate::secret_values::in_call(&self.db, &name, &arguments) {
                        return Ok(ServerToolResult::error_text("Leave secrets out of the attachment."));
                    }
                    tokio::task::spawn_blocking(move || eva_mcp::visuals::reply(&arguments))
                        .await
                        .map_err(|_| McpServerError::internal("Eva could not make the attachment."))
                }
                "eva_work_plan" => Ok(match eva_kits::brief::command(arguments) {
                    Ok(command) => ServerToolResult::text(command),
                    Err(message) => ServerToolResult::error_text(message),
                }),
                "eva_ask_user" => self.handle_ask_user(arguments).await,
                "eva_todo_update" => self.handle_todo_update(arguments),
                "eva_projects_list" => {
                    let projects = crate::projects::list_projects(&self.db)
                        .map_err(McpServerError::internal)?;
                    ServerToolResult::json(&json!({ "projects": projects }))
                }
                "eva_runs_list" => {
                    let scope = arguments
                        .get("scope")
                        .and_then(Value::as_str)
                        .unwrap_or("all")
                        .to_string();
                    let limit = arguments
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(20) as usize;
                    let cfg = Arc::clone(&self.cfg);
                    let db = self.db.clone();
                    let out = tokio::task::spawn_blocking(move || {
                        crate::runs::list_runs(&cfg, &db, &scope, limit)
                    })
                    .await
                    .map_err(|e| McpServerError::internal(format!("runs list failed: {e}")))?;
                    ServerToolResult::json(&out)
                }
                "eva_runs_start" => {
                    let task = arguments
                        .get("task")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            McpServerError::invalid_params("missing required string 'task'")
                        })?
                        .to_string();
                    let cfg = Arc::clone(&self.cfg);
                    let db = self.db.clone();
                    let actor = self.actor.clone();
                    let action = arguments.clone();
                    let res = tokio::task::spawn_blocking(move || {
                        let wb = route::effective_workbench(&cfg, &db);
                        let stored = route::stored_policy(&db).map(|(p, _)| p);
                        let installed = route::Installed::probe(&BinEnv::from_process());
                        let d = route::resolve_delegation_in(
                            &wb, stored, &action, &task, &installed, None,
                        );
                        if let Some(refused) = d.refused {
                            return Err(refused);
                        }
                        let work = eva_worklevel::current_level(&db.data_dir());
                        let output = crate::wb_plugin::launch_wb_task(
                            &wb,
                            &d.repo,
                            &d.profile,
                            &d.workflow,
                            &task,
                            d.policy,
                            work,
                        )?;
                        route::record_launch(
                            &db,
                            "mcp",
                            &actor,
                            &d.repo,
                            &d.profile,
                            &d.workflow,
                            d.policy,
                            &task,
                            &output,
                            None,
                        );
                        db.append_audit(
                            &actor,
                            "mcp_run_start",
                            &format!("repo={} profile={} workflow={}", d.repo, d.profile, d.workflow),
                        );
                        Ok(json!({
                            "ok": true,
                            "repo": d.repo,
                            "profile": d.profile,
                            "workflow": d.workflow,
                            "run_id": crate::wb_plugin::id_of_started(&wb.wb_bin, &output),
                            "output": output,
                        }))
                    })
                    .await
                    .map_err(|e| McpServerError::internal(format!("run start failed: {e}")))?;
                    match res {
                        Ok(val) => ServerToolResult::json(&val),
                        Err(msg) => Ok(ServerToolResult::error_text(msg)),
                    }
                }
                "eva_memory_search" => {
                    let query = arguments
                        .get("query")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let scope = arguments.get("scope").and_then(Value::as_str);
                    let folder = arguments.get("folder").and_then(Value::as_str);
                    let limit = arguments
                        .get("limit")
                        .and_then(Value::as_u64)
                        .unwrap_or(10)
                        .clamp(1, 50) as usize;
                    let results = self.db.search_archive(query, limit).unwrap_or_default();
                    let core_yaml = self.db.render_core_memory_yaml();
                    let scoped_memories = self.db
                        .recall_scoped_memories(scope, folder, Some(query), limit)
                        .unwrap_or_default();
                    // Only the best matches count as used. The rest are filling.
                    let used: Vec<_> = scoped_memories.iter().take(3).map(|note| note.id.clone()).collect();
                    self.db.notes_recalled(&used);
                    ServerToolResult::json(&json!({
                        "query": query,
                        "results": results,
                        "scoped_memories": scoped_memories,
                        "core_yaml": core_yaml,
                    }))
                }
                "eva_memory_remember" => {
                    let key = arguments
                        .get("key")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            McpServerError::invalid_params("missing required string 'key'")
                        })?;
                    let value = arguments
                        .get("value")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            McpServerError::invalid_params("missing required string 'value'")
                        })?;
                    let category = arguments
                        .get("category")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("fact");
                    if let Err(message) = self.db.save_core_note(key, value, category, crate::memory::Origin::Connected) {
                        return Ok(ServerToolResult::error_text(message));
                    }
                    self.db
                        .append_audit(&self.actor, "mcp_memory_remember", "Saved a core note");
                    ServerToolResult::json(&json!({ "ok": true, "key": key, "category": category }))
                }
                "eva_memory_scope_list" => {
                    let scopes = self
                        .db
                        .list_memory_scopes()
                        .map_err(McpServerError::internal)?;
                    let config = self.db.get_memory_plugin_config();
                    ServerToolResult::json(&json!({ "config": config, "scopes": scopes }))
                }
                "eva_memory_scope_bind" => {
                    let path = arguments.get("path").and_then(Value::as_str);
                    let label = arguments.get("label").and_then(Value::as_str);
                    let enabled = arguments.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                    let auto_practices = arguments
                        .get("auto_practices")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let scope = self
                        .db
                        .bind_memory_scope(path, label, enabled, auto_practices)
                        .map_err(McpServerError::invalid_params)?;
                    ServerToolResult::json(&json!({ "ok": true, "scope": scope }))
                }
                "eva_memory_record" => {
                    let title = arguments
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| McpServerError::invalid_params("missing required string 'title'"))?;
                    let body = arguments
                        .get("body")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| McpServerError::invalid_params("missing required string 'body'"))?;
                    let kind = arguments
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("lesson");
                    let tags: Vec<String> = arguments
                        .get("tags")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    let scope_id = self.db.scope_for_note(
                        arguments.get("scope_id").and_then(Value::as_str),
                        arguments.get("folder").and_then(Value::as_str),
                    ).map_err(McpServerError::invalid_params)?;
                    match self.db.record_note(&scope_id, kind, title, body, &tags, &self.actor, crate::memory::Origin::Connected) {
                        Ok(entry) => {
                            let similar = self.db.similar_notes(&entry);
                            ServerToolResult::json(&json!({ "ok": true, "entry": entry, "similar": similar }))
                        }
                        Err(msg) => Ok(ServerToolResult::error_text(msg)),
                    }
                }
                "eva_memory_rate" => {
                    let id = arguments
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| McpServerError::invalid_params("missing required string 'id'"))?;
                    let helpful = arguments
                        .get("helpful")
                        .and_then(Value::as_bool)
                        .ok_or_else(|| McpServerError::invalid_params("missing required boolean 'helpful'"))?;
                    match self.db.rate_note(id, helpful, crate::memory::Origin::Connected) {
                        Ok(entry) => ServerToolResult::json(&json!({ "ok": true, "entry": entry })),
                        Err(msg) => Ok(ServerToolResult::error_text(msg)),
                    }
                }
                "eva_spaces_save" => {
                    let space = arguments
                        .get("space")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            McpServerError::invalid_params("missing required string 'space'")
                        })?;
                    let title = arguments
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| {
                            McpServerError::invalid_params("missing required string 'title'")
                        })?;
                    let body_md = arguments
                        .get("body_md")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let id = arguments
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    let page = self
                        .db
                        .upsert_space_page(id, space, title, body_md, &self.actor)
                        .map_err(McpServerError::internal)?;
                    self.db.append_audit(
                        &self.actor,
                        "mcp_spaces_save",
                        &format!("{}/{}", page.space, page.title),
                    );
                    ServerToolResult::json(&json!({ "ok": true, "page": page }))
                }
                "eva_web_read" => {
                    let h = self.clone();
                    tokio::task::spawn_blocking(move || {
                        h.handle_web_tool("read_page", arguments)
                    })
                    .await
                    .map_err(|e| McpServerError::internal(format!("web read panicked: {e}")))?
                }
                "eva_web_search" => {
                    let h = self.clone();
                    tokio::task::spawn_blocking(move || {
                        h.handle_web_tool("search_web", arguments)
                    })
                    .await
                    .map_err(|e| McpServerError::internal(format!("web search panicked: {e}")))?
                }
                "eva_skills_list" => self.handle_skills_list(),
                "eva_skills_read" => self.handle_skills_read(arguments),
                "eva_send_file" => self.handle_send_file(arguments),
                "eva_plugins_list" => self.handle_plugins_list(),
                "eva_plugin_load" => {
                    let h = self.clone();
                    tokio::task::spawn_blocking(move || {
                        h.handle_plugin_load(arguments)
                    })
                    .await
                    .map_err(|e| McpServerError::internal(format!("plugin load panicked: {e}")))?
                }
                "eva_plugin_call" => {
                    let h = self.clone();
                    tokio::task::spawn_blocking(move || {
                        h.handle_plugin_call(arguments)
                    })
                    .await
                    .map_err(|e| McpServerError::internal(format!("plugin call panicked: {e}")))?
                }
                other => Err(McpServerError::method_not_found(format!(
                    "Unknown Eva MCP tool: {other}"
                ))),
            }
        })
    }

    fn list_resources(&self) -> BoxFuture<'_, Result<Vec<McpResource>, McpServerError>> {
        Box::pin(async move {
            let mut resources = vec![McpResource {
                uri: "eva://memory/core".to_string(),
                name: "Core Memory".to_string(),
                title: Some("Eva Core Memory YAML".to_string()),
                description: Some("Compact structured core memory facts.".to_string()),
                mime_type: Some("text/yaml".to_string()),
            }];
            if let Ok(spaces) = self.db.list_spaces() {
                for page in spaces.into_iter().take(50) {
                    resources.push(McpResource {
                        uri: format!("eva://spaces/{}", page.id),
                        name: format!("{}/{}", page.space, page.title),
                        title: Some(page.title),
                        description: Some(format!("Eva Space page in {}", page.space)),
                        mime_type: Some("text/markdown".to_string()),
                    });
                }
            }
            Ok(resources)
        })
    }

    fn read_resource(
        &self,
        uri: String,
    ) -> BoxFuture<'_, Result<Vec<McpResourceContents>, McpServerError>> {
        Box::pin(async move {
            if uri == "eva://memory/core" {
                return Ok(vec![McpResourceContents::text(
                    uri,
                    "text/yaml",
                    self.db.render_core_memory_yaml(),
                )]);
            }
            if let Some(page_id) = uri.strip_prefix("eva://spaces/") {
                if let Ok(spaces) = self.db.list_spaces() {
                    if let Some(page) = spaces.into_iter().find(|p| p.id == page_id) {
                        return Ok(vec![McpResourceContents::text(
                            uri,
                            "text/markdown",
                            page.body_md,
                        )]);
                    }
                }
            }
            Err(McpServerError::resource_not_found(&uri))
        })
    }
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

async fn api_mcp_post(
    State(st): State<EvaMcpServerState>,
    chat_core: Option<axum::Extension<ChatCore>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };
    let incoming_proto = headers
        .get(HEADER_PROTOCOL_VERSION)
        .and_then(|v| v.to_str().ok());
    let body_str = match std::str::from_utf8(&body) {
        Ok(s) => s,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": "Request body must be valid UTF-8" }
                })),
            )
                .into_response();
        }
    };

    let handler = EvaMcpHandler {
        cfg: Arc::clone(&st.cfg),
        db: st.db.clone(),
        questions: Arc::clone(&st.questions),
        actor,
        chat_core: chat_core.map(|axum::Extension(chat)| chat),
    };
    let resp = handle_http_json_with_protocol(&handler, body_str, incoming_proto).await;
    let status = StatusCode::from_u16(resp.status).unwrap_or(StatusCode::OK);
    let mut out_headers = HeaderMap::new();
    if let Ok(pv) = HeaderValue::from_str(&resp.protocol_version) {
        out_headers.insert(
            HeaderName::from_static("mcp-protocol-version"),
            pv,
        );
    }
    if let Some(ct) = resp.content_type {
        out_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    }
    match resp.body {
        Some(text) => (status, out_headers, text).into_response(),
        None => (status, out_headers).into_response(),
    }
}

/// The Chat endpoints retain the core tools, with no account discovery or proxy.
/// An agent with separate memory gets the one without the memory tools.
pub fn routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    db: EvaDb,
    questions: Arc<QuestionBroker>,
) -> Router<S> {
    Router::new()
        .route("/api/local/mcp", post(api_mcp_post))
        .route("/api/local/mcp/chat", post(api_mcp_post).layer(axum::Extension(ChatCore { own_memory: false })))
        .route("/api/local/mcp/chat/own-memory", post(api_mcp_post).layer(axum::Extension(ChatCore { own_memory: true })))
        .with_state(EvaMcpServerState { cfg, db, questions })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::QuestionAnswer;

    #[tokio::test]
    async fn mcp_http_endpoint_initializes_lists_all_tools_and_runs_ask_user_and_todo() {
        let dir = std::env::temp_dir().join(format!("eva-mcp-api-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let broker = Arc::new(QuestionBroker::new());
        broker.set_active_thread("eva", "t-mcp");

        let app: Router = routes(Arc::clone(&cfg), db.clone(), Arc::clone(&broker));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let broker_ans = Arc::clone(&broker);
        let base_client = base.clone();
        let dir_client = dir.clone();
        tokio::task::spawn_blocking(move || {
            // 1. initialize
            let init: Value = ureq::post(&format!("{base_client}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": { "protocolVersion": "2025-06-18" }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(init["result"]["serverInfo"]["name"], "eva-core");

            // 2. tools/list
            let tools_resp: Value = ureq::post(&format!("{base_client}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "tools/list"
                }))
                .unwrap()
                .into_json()
                .unwrap();
            let names: Vec<&str> = tools_resp["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap())
                .collect();
            for expected in [
                "eva_create_visual",
                "eva_ask_user",
                "eva_todo_update",
                "eva_projects_list",
                "eva_runs_list",
                "eva_runs_start",
                "eva_memory_search",
                "eva_memory_remember",
                "eva_spaces_save",
                "eva_web_read",
                "eva_web_search",
                "eva_skills_list",
                "eva_skills_read",
                "eva_send_file",
                "eva_plugins_list",
                "eva_plugin_load",
                "eva_plugin_call",
            ] {
                assert!(names.contains(&expected), "missing MCP tool {expected}");
            }

            // Chat's injected server keeps the same core tools. Each direct
            // plugin must go through the separately approved ACP entry.
            let chat_at = |path: &str, method: &str, params: Value| -> Value {
                ureq::post(&format!("{base_client}/api/local/mcp/{path}"))
                    .send_json(json!({"jsonrpc":"2.0","id":9,"method":method,"params":params}))
                    .unwrap().into_json().unwrap()
            };
            let chat = |method: &str, params: Value| chat_at("chat", method, params);
            let core = chat("tools/list", json!({}));
            let chart = chat("tools/call", json!({"name":"eva_create_visual","arguments":{
                "kind":"chart","title":"Study","labels":["Mon","Tue"],"values":[3,4]
            }}));
            assert_eq!(chart["result"]["content"][1]["mimeType"], "image/png");
            let core_names: Vec<_> = core["result"]["tools"].as_array().unwrap().iter()
                .map(|tool| tool["name"].as_str().unwrap()).collect();
            for name in names {
                if name.starts_with("eva_plugin") {
                    assert!(!core_names.contains(&name));
                    let reply = chat("tools/call", json!({"name":name,"arguments":{}}));
                    assert_eq!(reply["error"]["code"], -32601);
                } else {
                    assert!(core_names.contains(&name));
                }
            }

            // An agent with separate memory has every other tool of a chat, and
            // cannot reach the shared notes by naming a tool it was not given.
            let own = chat_at("chat/own-memory", "tools/list", json!({}));
            let own_names: Vec<_> = own["result"]["tools"].as_array().unwrap().iter()
                .map(|tool| tool["name"].as_str().unwrap()).collect();
            let expected: Vec<_> = core_names.iter().filter(|name| !name.starts_with("eva_memory")).copied().collect();
            assert_eq!(own_names, expected);
            assert!(own_names.len() < core_names.len());
            let note = json!({"name":"eva_memory_remember","arguments":{"key":"tone","value":"Short answers"}});
            assert_eq!(chat_at("chat/own-memory", "tools/call", note.clone())["error"]["code"], -32601);
            let saved = |key: &str| db.list_core_state().unwrap().into_iter().find(|n| n.key == key);
            assert!(saved("tone").is_none());
            // A connected agent's note is marked, and a long one is refused, not cut.
            assert_eq!(chat("tools/call", note)["result"]["isError"], false);
            assert_eq!(saved("tone").unwrap().origin, "connected");
            let long = json!({"name":"eva_memory_remember","arguments":{"key":"release","value":"Check it. ".repeat(30)}});
            let refused = chat("tools/call", long);
            assert_eq!(refused["result"]["isError"], true);
            assert!(refused["result"]["content"][0]["text"].as_str().unwrap().contains("240"));
            assert!(saved("release").is_none());

            // 3. eva_todo_update
            let todo_resp: Value = ureq::post(&format!("{base_client}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "tools/call",
                    "params": {
                        "name": "eva_todo_update",
                        "arguments": {
                            "items": [
                                { "id": "1", "title": "Check repo", "status": "done" },
                                { "id": "2", "title": "Write tests", "status": "in_progress" }
                            ]
                        }
                    }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(todo_resp["result"]["isError"], false);
            assert_eq!(broker_ans.get_todos("eva", "t-mcp").len(), 2);

            // 4. eva_ask_user (answer asynchronously from a helper thread)
            let b2 = Arc::clone(&broker_ans);
            let answerer = std::thread::spawn(move || {
                for _ in 0..50 {
                    let pending = b2.list_pending(Some("eva"), Some("t-mcp"));
                    if let Some(first) = pending.first() {
                        b2.answer(
                            &first.id,
                            false,
                            vec![QuestionAnswer {
                                question_id: "q1".into(),
                                selected: vec!["fast".into()],
                                custom_text: None,
                            }],
                        )
                        .unwrap();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                panic!("eva_ask_user never registered a batch");
            });

            let ask_resp: Value = ureq::post(&format!("{base_client}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "tools/call",
                    "params": {
                        "name": "eva_ask_user",
                        "arguments": {
                            "title": "Quick choice",
                            "timeout_secs": 5,
                            "questions": [{
                                "id": "q1",
                                "prompt": "Speed vs depth?",
                                "options": [{ "id": "fast", "label": "Fast" }]
                            }]
                        }
                    }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            answerer.join().unwrap();
            assert_eq!(ask_resp["result"]["isError"], false);
            assert_eq!(
                ask_resp["result"]["structuredContent"]["answers"][0]["selected"][0],
                "fast"
            );

            // 5. eva_send_file validates a safe PNG and rejects secret files.
            let blender_dir = dir_client.join("blender-workspace");
            std::fs::create_dir_all(&blender_dir).unwrap();
            let render_png = blender_dir.join("render_preview.png");
            std::fs::write(&render_png, b"\x89PNG\r\n\x1a\nfake-image").unwrap();
            let secret_json = blender_dir.join("auth.json");
            std::fs::write(&secret_json, b"{}").unwrap();

            let send_ok: Value = ureq::post(&format!("{base_client}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "tools/call",
                    "params": {
                        "name": "eva_send_file",
                        "arguments": {
                            "path": render_png.display().to_string(),
                            "caption": "Rendered preview"
                        }
                    }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(send_ok["result"]["isError"], false, "{send_ok}");
            let sc = &send_ok["result"]["structuredContent"];
            assert_eq!(sc["ok"], true);
            assert_eq!(sc["is_image"], true);
            assert!(sc["artifact_url"]
                .as_str()
                .unwrap()
                .starts_with("/api/files/artifact?path="));
            assert!(sc["markdown"]
                .as_str()
                .unwrap()
                .starts_with("![Rendered preview](/api/files/artifact?path="));

            let send_bad: Value = ureq::post(&format!("{base_client}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 6,
                    "method": "tools/call",
                    "params": {
                        "name": "eva_send_file",
                        "arguments": { "path": secret_json.display().to_string() }
                    }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(send_bad["result"]["isError"], true, "{send_bad}");

            // 6. Scoped memory MCP tools (bind, record, search, rate) + secret rejection.
            let folder_scope_dir = dir_client.join("demo-repo");
            std::fs::create_dir_all(&folder_scope_dir).unwrap();
            let bind_resp: Value = ureq::post(&format!("{base_client}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 7,
                    "method": "tools/call",
                    "params": {
                        "name": "eva_memory_scope_bind",
                        "arguments": {
                            "path": folder_scope_dir.display().to_string(),
                            "label": "Demo Repo",
                            "enabled": true,
                            "auto_practices": true
                        }
                    }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(bind_resp["result"]["isError"], false, "{bind_resp}");
            let scope_id = bind_resp["result"]["structuredContent"]["scope"]["id"]
                .as_str()
                .unwrap()
                .to_string();

            let rec_resp: Value = ureq::post(&format!("{base_client}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 8,
                    "method": "tools/call",
                    "params": {
                        "name": "eva_memory_record",
                        "arguments": {
                            "scope_id": scope_id,
                            "kind": "procedure",
                            "title": "Check lint before PR",
                            "body": "Always run cargo clippy on changed crates."
                        }
                    }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(rec_resp["result"]["isError"], false, "{rec_resp}");
            let entry_id = rec_resp["result"]["structuredContent"]["entry"]["id"]
                .as_str()
                .unwrap()
                .to_string();

            let search_resp: Value = ureq::post(&format!("{base_client}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 9,
                    "method": "tools/call",
                    "params": {
                        "name": "eva_memory_search",
                        "arguments": {
                            "query": "clippy",
                            "folder": folder_scope_dir.display().to_string()
                        }
                    }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(
                search_resp["result"]["structuredContent"]["scoped_memories"][0]["id"],
                entry_id
            );

            let rate_resp: Value = ureq::post(&format!("{base_client}/api/local/mcp"))
                .send_json(json!({
                    "jsonrpc": "2.0",
                    "id": 10,
                    "method": "tools/call",
                    "params": {
                        "name": "eva_memory_rate",
                        "arguments": { "id": entry_id, "helpful": true }
                    }
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(
                rate_resp["result"]["structuredContent"]["entry"]["agent_helpful"],
                1
            );
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Pure-Rust MCP stdio server (`eva mcp serve`) exposing Eva workspace batteries and lazy
//! federated plugins (`eva-plugins` + `CustomMcpStore`).
//!
//! Strictly writes newline-delimited JSON-RPC 2.0 responses to stdout; all diagnostics go to
//! stderr so MCP stdio clients never see malformed frames.

use std::collections::BTreeMap;
use std::env;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::{Args, Subcommand};
use eva_control::{Api, CallError, LocalEva};
use eva_harness::{Tool, ToolContext, Workspace};
use eva_kits::front_matter::skill_description;
use eva_mcp::server::{
    materialize_tool_result, serve_stdio, BoxFuture, McpResource, McpResourceContents,
    McpServerError, McpServerHandler, ServerContentBlock, ServerToolResult,
    DEFAULT_LARGE_OUTPUT_BYTES,
};
use eva_mcp::{
    ContentBlock, CustomMcpServer, CustomMcpStore, CustomMcpTransport, Limits, McpClient,
    McpToolDef, PluginConfig, SecretValue, ServerInfo, Timeouts, ToolAnnotations, TransportConfig,
};
use eva_plugins::{tool_reads_only, AccountView, PluginStore, ServiceReach};
use eva_webtools::{FirecrawlConfig, WebConfig};
use serde_json::{json, Value};

use crate::plugins_cmd::CliProgramLookup;
use crate::settings_cmd::{load_settings, SettingsOverrides};
use crate::eva_data_dir;

mod planner;
mod plugins_only;

#[derive(Subcommand)]
pub(crate) enum McpAction {
    /// Prepare Work plans for review without accessing projects or accounts.
    Planner {
        /// Print the companion SKILL.md and exit instead of opening stdio.
        #[arg(long)]
        skill: bool,
    },
    /// Serve browser checks for a local web app in an isolated Chromium profile.
    Browser,
    /// Serve read-only GitHub CLI checks for one saved login and repository.
    Github,
    /// Serve read-only Notion CLI checks for one saved workspace and page.
    Notion,
    /// Run the installed NeptuneMemory server for one registered graph alias.
    Neptune,
    /// Read public web pages with the Firecrawl Local adapter installed from Plugins.
    FirecrawlLocal,
    /// Serve Eva workspace tools and connected plugins over MCP stdio.
    Serve(McpServeArgs),
}

#[derive(Args, Debug, Clone)]
pub(crate) struct McpServeArgs {
    /// Workspace directory to associate with MCP operations (defaults to current directory).
    #[arg(long)]
    pub(crate) workspace: Option<PathBuf>,

    /// Plugin accounts to federate (`all`, `none`, or one or more account IDs/names/services).
    #[arg(long = "plugins", value_name = "all|ID", num_args = 1.., value_delimiter = ',')]
    pub(crate) plugins: Vec<String>,

    /// Serve only the tools explicitly shared with OMP Chat for one exact plugin account ID.
    #[arg(long, value_name = "ACCOUNT_ID", conflicts_with_all = ["plugins", "workspace"])]
    pub(crate) plugins_only: Option<String>,

    /// Serve only the tools explicitly shared with native Pi Chat for one exact account ID.
    #[arg(long, value_name = "ACCOUNT_ID", conflicts_with_all = ["plugins", "workspace", "plugins_only"])]
    pub(crate) pi_plugins_only: Option<String>,

    /// Serve one account's explicitly shared Codex Chat tools.
    #[arg(long, value_name = "ACCOUNT_ID", group = "scoped_chat", requires = "chat_tools",
        conflicts_with_all = ["plugins", "workspace", "plugins_only", "pi_plugins_only"])]
    pub(crate) codex_plugins_only: Option<String>,

    /// Serve one account's explicitly shared Claude Chat tools.
    #[arg(long, value_name = "ACCOUNT_ID", group = "scoped_chat", requires = "chat_tools",
        conflicts_with_all = ["plugins", "workspace", "plugins_only", "pi_plugins_only"])]
    pub(crate) claude_plugins_only: Option<String>,

    /// Exact saved tool list at launch, sorted and comma-separated.
    #[arg(long, value_name = "NAMES", requires = "scoped_chat")]
    pub(crate) chat_tools: Option<String>,

    /// Absolute project folder for a scoped Claude or Codex Chat turn.
    #[arg(long, value_name = "FOLDER", requires = "scoped_chat")]
    pub(crate) chat_project: Option<PathBuf>,

    /// Expose read-only operations only and refuse mutating tools.
    #[arg(long = "read-only")]
    pub(crate) read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PluginFilter {
    All,
    None,
    Selected(Vec<String>),
}

impl PluginFilter {
    fn from_args(raw: &[String]) -> Self {
        let cleaned: Vec<String> = raw
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if cleaned.is_empty() {
            return Self::All;
        }
        if cleaned.iter().any(|s| s.eq_ignore_ascii_case("all")) {
            return Self::All;
        }
        if cleaned.len() == 1 && cleaned[0].eq_ignore_ascii_case("none") {
            return Self::None;
        }
        Self::Selected(cleaned)
    }

    fn matches_account(&self, acc: &AccountView) -> bool {
        match self {
            Self::All => true,
            Self::None => false,
            Self::Selected(items) => items.iter().any(|q| {
                acc.id.eq_ignore_ascii_case(q)
                    || acc.name.eq_ignore_ascii_case(q)
                    || acc.label.eq_ignore_ascii_case(q)
                    || acc.service.eq_ignore_ascii_case(q)
            }),
        }
    }

    fn matches_custom(&self, srv: &CustomMcpServer) -> bool {
        match self {
            Self::All => true,
            Self::None => false,
            Self::Selected(items) => items.iter().any(|q| {
                srv.id.eq_ignore_ascii_case(q) || srv.name.eq_ignore_ascii_case(q)
            }),
        }
    }
}

struct LoadedFederated {
    label: String,
    source: &'static str,
    account_read_only: bool,
    client: Arc<McpClient>,
    defs: BTreeMap<String, McpToolDef>,
}

struct WebToolsHolder {
    read_page: Box<dyn Tool>,
    search_web: Option<Box<dyn Tool>>,
}

/// Pure-Rust MCP server backing `eva mcp serve`.
pub(crate) struct EvaMcpServer {
    data_dir: PathBuf,
    workspace: PathBuf,
    plugin_filter: PluginFilter,
    read_only: bool,
    cache_dir: PathBuf,
    web_tools: Mutex<Option<WebToolsHolder>>,
    federated: Mutex<BTreeMap<String, LoadedFederated>>,
}

impl EvaMcpServer {
    pub(crate) fn new(
        data_dir: PathBuf,
        workspace: PathBuf,
        plugins: &[String],
        read_only: bool,
    ) -> Self {
        let cache_dir = data_dir.join("mcp-cache");
        Self {
            data_dir,
            workspace,
            plugin_filter: PluginFilter::from_args(plugins),
            read_only,
            cache_dir,
            web_tools: Mutex::new(None),
            federated: Mutex::new(BTreeMap::new()),
        }
    }

    fn shutdown_all(&self) {
        if let Ok(mut guard) = self.federated.lock() {
            let drained: Vec<LoadedFederated> = std::mem::take(&mut *guard).into_values().collect();
            for item in drained {
                let _ = item.client.shutdown();
            }
        }
    }

    fn tool_defs(&self) -> Vec<McpToolDef> {
        let mut tools = vec![
            planner::definition(),
            tool_def(
                "eva_projects_list",
                "List registered Eva projects and workspace folders.",
                json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
                true,
                false,
                false,
            ),
            tool_def(
                "eva_runs_list",
                "List active, waiting, and recent Eva Workbench runs.",
                json!({
                    "type": "object",
                    "properties": {
                        "scope": {
                            "type": "string",
                            "enum": ["all", "active", "waiting", "done"],
                            "description": "Optional run scope filter."
                        },
                        "limit": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 200,
                            "description": "Maximum number of runs to return."
                        }
                    },
                    "additionalProperties": false
                }),
                true,
                false,
                false,
            ),
            tool_def(
                "eva_runs_start",
                "Start a Workbench builder or planning run through the running Eva daemon.",
                json!({
                    "type": "object",
                    "properties": {
                        "task": {
                            "type": "string",
                            "description": "Task description for the run."
                        },
                        "repo": {
                            "type": "string",
                            "description": "Repository folder path (defaults to the current workspace)."
                        },
                        "profile": {
                            "type": "string",
                            "description": "Workbench agent profile (for example: freehand, claude-cli, codex-cli)."
                        },
                        "workflow": {
                            "type": "string",
                            "description": "Workbench workflow name (defaults to explain-loop)."
                        },
                        "dot_id": {
                            "type": "string",
                            "description": "Assistant profile ID (defaults to eva)."
                        }
                    },
                    "required": ["task"],
                    "additionalProperties": false
                }),
                false,
                false,
                false,
            ),
            tool_def(
                "eva_runs_reply",
                "Send a reply or approval to a paused Eva Workbench run.",
                json!({
                    "type": "object",
                    "properties": {
                        "run_id": {
                            "type": "string",
                            "description": "Workbench run identifier."
                        },
                        "text": {
                            "type": "string",
                            "description": "Reply text or revision instructions."
                        },
                        "execute": {
                            "type": "boolean",
                            "description": "Set true to approve and proceed to build execution."
                        },
                        "dot_id": {
                            "type": "string",
                            "description": "Optional assistant profile ID (defaults to eva)."
                        }
                    },
                    "required": ["run_id", "text"],
                    "additionalProperties": false
                }),
                false,
                false,
                false,
            ),
            tool_def(
                "eva_memory_search",
                "Search Eva's saved workspace memory and archive.",
                json!({
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Search query text."
                        }
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }),
                true,
                false,
                false,
            ),
            tool_def(
                "eva_memory_remember",
                "Store a durable fact or decision in Eva's workspace memory.",
                json!({
                    "type": "object",
                    "properties": {
                        "key": {
                            "type": "string",
                            "description": "Short key identifying the fact."
                        },
                        "value": {
                            "type": "string",
                            "description": "Value or summary to remember."
                        },
                        "category": {
                            "type": "string",
                            "description": "Optional memory category (defaults to fact)."
                        }
                    },
                    "required": ["key", "value"],
                    "additionalProperties": false
                }),
                false,
                false,
                false,
            ),
            tool_def(
                "eva_spaces_save",
                "Save a Markdown note, plan, or report to an Eva Space.",
                json!({
                    "type": "object",
                    "properties": {
                        "id": {
                            "type": "string",
                            "description": "Optional existing page ID to update."
                        },
                        "space": {
                            "type": "string",
                            "description": "Target space name (for example: plans, notes)."
                        },
                        "title": {
                            "type": "string",
                            "description": "Page title."
                        },
                        "body_md": {
                            "type": "string",
                            "description": "Markdown body content."
                        }
                    },
                    "required": ["space", "title", "body_md"],
                    "additionalProperties": false
                }),
                false,
                false,
                false,
            ),
            tool_def(
                "eva_web_read",
                "Read a web page and return clean Markdown text with paging support.",
                json!({
                    "type": "object",
                    "properties": {
                        "url": {
                            "type": "string",
                            "description": "The http or https URL to fetch."
                        },
                        "offset": {
                            "type": "integer",
                            "minimum": 0,
                            "description": "Optional word offset for paging."
                        },
                        "max_words": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "Optional maximum words to return."
                        }
                    },
                    "required": ["url"],
                    "additionalProperties": false
                }),
                true,
                false,
                true,
            ),
            tool_def(
                "eva_web_search",
                "Search the web through Eva's configured search backend.",
                json!({
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Search query."
                        },
                        "limit": {
                            "type": "integer",
                            "minimum": 1,
                            "maximum": 20,
                            "description": "Optional maximum number of results."
                        }
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }),
                true,
                false,
                true,
            ),
            tool_def(
                "eva_skills_list",
                "List bundled Eva starter-kit skills and FreeHand battery skills.",
                json!({
                    "type": "object",
                    "properties": {
                        "kit": {
                            "type": "string",
                            "description": "Optional starter kit ID (or 'freehand') to filter by."
                        }
                    },
                    "additionalProperties": false
                }),
                true,
                false,
                false,
            ),
            tool_def(
                "eva_skills_read",
                "Read the full Markdown instructions of a bundled Eva or FreeHand skill.",
                json!({
                    "type": "object",
                    "properties": {
                        "name": {
                            "type": "string",
                            "description": "Skill name (for example: eva-workspace) or '<kit>/<skill>'."
                        },
                        "kit": {
                            "type": "string",
                            "description": "Optional kit ID ('freehand' or a starter kit ID)."
                        }
                    },
                    "required": ["name"],
                    "additionalProperties": false
                }),
                true,
                false,
                false,
            ),
            tool_def(
                "eva_plugins_list",
                "List saved Eva plugin accounts and enabled custom MCP servers without exposing secrets.",
                json!({
                    "type": "object",
                    "properties": {},
                    "additionalProperties": false
                }),
                true,
                false,
                false,
            ),
            tool_def(
                "eva_plugin_load",
                "Lazily start a connected Eva plugin or custom MCP server and return its tool definitions.",
                json!({
                    "type": "object",
                    "properties": {
                        "account": {
                            "type": "string",
                            "description": "Plugin account ID, name, service slug, or custom MCP server ID."
                        }
                    },
                    "required": ["account"],
                    "additionalProperties": false
                }),
                true,
                false,
                false,
            ),
            tool_def(
                "eva_plugin_call",
                "Invoke a tool on a connected Eva plugin or custom MCP server with vault secrets kept inside Eva.",
                json!({
                    "type": "object",
                    "properties": {
                        "account": {
                            "type": "string",
                            "description": "Plugin account ID, name, service slug, or custom MCP server ID."
                        },
                        "tool": {
                            "type": "string",
                            "description": "Tool name returned by eva_plugin_load."
                        },
                        "arguments": {
                            "type": "object",
                            "description": "JSON arguments object forwarded to the plugin tool."
                        }
                    },
                    "required": ["account", "tool"],
                    "additionalProperties": false
                }),
                self.read_only,
                false,
                true,
            ),
        ];

        if self.read_only {
            tools.retain(|t| t.is_reads_only_hint());
        }
        tools
    }

    fn call_daemon(&self, method: &str, path: &str, body: Option<&Value>) -> ServerToolResult {
        let api = LocalEva::new(&self.data_dir);
        match api.call(method, path, body) {
            Ok((status, val)) if (200..300).contains(&status) => {
                match ServerToolResult::json(&val) {
                    Ok(res) => self.materialize(res),
                    Err(err) => ServerToolResult::error_text(err.message),
                }
            }
            Ok((401 | 403, _)) => ServerToolResult::error_text(
                "Eva rejected the local sign-in token. Run `eva setup` or check secrets.env, then try again.",
            ),
            Ok((status, val)) => {
                let detail = val
                    .get("error")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("Eva returned HTTP {status}."));
                ServerToolResult::error_text(detail)
            }
            Err(CallError::NotRunning(msg)) => ServerToolResult::error_text(format!(
                "{msg} (data folder: {})",
                self.data_dir.display()
            )),
            Err(CallError::Failed(msg)) => ServerToolResult::error_text(msg),
        }
    }

    fn materialize(&self, result: ServerToolResult) -> ServerToolResult {
        materialize_tool_result(&self.cache_dir, result, DEFAULT_LARGE_OUTPUT_BYTES)
            .unwrap_or_else(|err| ServerToolResult::error_text(format!("Failed to cache output: {err}")))
    }

    fn run_web_tool(&self, is_search: bool, args: Value) -> ServerToolResult {
        let mut guard = match self.web_tools.lock() {
            Ok(g) => g,
            Err(_) => return ServerToolResult::error_text("Web tools state lock poisoned."),
        };
        if guard.is_none() {
            let mut web_cfg = WebConfig::default();
            let Ok(settings) = load_settings(&SettingsOverrides::default()) else {
                return ServerToolResult::error_text(
                    "Eva could not load web settings. Check settings.toml with `eva settings show`.",
                );
            };
            web_cfg.allowed_hosts = settings.web_allow_hosts.value.clone();
            if let Some(url) = settings.web_reader_url.value.as_deref() {
                let mut fc = FirecrawlConfig::new(url);
                if let Some(key_env) = settings.web_reader_key_env.value.as_deref() {
                    if let Ok(key) = env::var(key_env) {
                        fc = fc.with_api_key(key);
                    }
                }
                web_cfg.firecrawl = Some(fc);
            }
            let mut built = eva_webtools::build_tools(web_cfg);
            let mut read_page: Option<Box<dyn Tool>> = None;
            let mut search_web: Option<Box<dyn Tool>> = None;
            for t in built.drain(..) {
                match t.name() {
                    "read_page" => read_page = Some(t),
                    "search_web" => search_web = Some(t),
                    _ => {}
                }
            }
            *guard = read_page.map(|read_page| WebToolsHolder { read_page, search_web });
        }

        let Some(holder) = guard.as_ref() else {
            return ServerToolResult::error_text("Web tools are unavailable.");
        };

        let ws = match Workspace::new(&self.workspace) {
            Ok(w) => w,
            Err(err) => {
                return ServerToolResult::error_text(format!("Invalid workspace folder: {err}"));
            }
        };
        let cancel = AtomicBool::new(false);
        let ctx = ToolContext {
            workspace: &ws,
            cancel: &cancel,
            command_timeout: Duration::from_secs(30),
            output_limit: 64 * 1024,
        };
        let output = if is_search {
            let Some(search) = &holder.search_web else {
                return ServerToolResult::error_text(
                    "Web search needs a Firecrawl-compatible service. Set web.reader_url in Eva's CLI settings and restart the MCP server. Use eva_web_read to open a known public URL.",
                );
            };
            search.run(args, &ctx)
        } else {
            holder.read_page.run(args, &ctx)
        };
        let res = if output.is_error {
            ServerToolResult::error_text(output.content)
        } else {
            ServerToolResult::text(output.content)
        };
        self.materialize(res)
    }

    fn handle_skills_list(&self, args: &Value) -> ServerToolResult {
        let kit_filter = args
            .get("kit")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut items = Vec::new();

        if kit_filter.is_none() || kit_filter.is_some_and(|k| k.eq_ignore_ascii_case("freehand")) {
            for asset in eva_kits::all_freehand_assets() {
                if let Some(name) = asset
                    .rel_path
                    .strip_prefix("skills/")
                    .and_then(|p| p.strip_suffix("/SKILL.md"))
                {
                    let normalized = asset.content.replace("\r\n", "\n");
                    let desc = skill_description(name, &normalized, asset.rel_path)
                        .unwrap_or_else(|_| String::new());
                    items.push(json!({
                        "kit": "freehand",
                        "name": name,
                        "description": desc,
                        "uri": format!("eva://skills/freehand/{name}")
                    }));
                }
            }
        }

        for kit in eva_kits::list_kits() {
            if let Some(filter) = kit_filter {
                if !kit.id.eq_ignore_ascii_case(filter) {
                    continue;
                }
            }
            for skill in kit.skills {
                items.push(json!({
                    "kit": kit.id,
                    "name": skill.name,
                    "description": skill.description,
                    "uri": format!("eva://skills/{}/{}", kit.id, skill.name)
                }));
            }
        }

        match ServerToolResult::json(&json!({ "skills": items })) {
            Ok(res) => res,
            Err(err) => ServerToolResult::error_text(err.message),
        }
    }

    fn handle_skills_read(&self, args: &Value) -> ServerToolResult {
        let Some(raw_name) = args
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ServerToolResult::error_text("Missing required string argument 'name'.");
        };

        let explicit_kit = args
            .get("kit")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let (kit_hint, skill_name) = if let Some((k, s)) = raw_name.split_once('/') {
            (Some(k.trim()), s.trim())
        } else {
            (explicit_kit, raw_name)
        };

        if kit_hint.is_none() || kit_hint.is_some_and(|k| k.eq_ignore_ascii_case("freehand")) {
            let skill_rel = format!("skills/{skill_name}/SKILL.md");
            let cmd_rel = format!("commands/{skill_name}.md");
            if let Some(asset) = eva_kits::all_freehand_assets()
                .iter()
                .find(|a| a.rel_path == skill_rel || a.rel_path == cmd_rel)
            {
                return ServerToolResult::text(asset.content.replace("\r\n", "\n"));
            }
        }

        if let Some(kit_id) = kit_hint {
            if !kit_id.eq_ignore_ascii_case("freehand") {
                match eva_kits::load_skill(kit_id, skill_name) {
                    Ok(data) => {
                        if let Some(body) = data.files.get("SKILL.md") {
                            return ServerToolResult::text(body.clone());
                        }
                        let joined: String = data
                            .files
                            .iter()
                            .map(|(k, v)| format!("# {k}\n\n{v}"))
                            .collect::<Vec<_>>()
                            .join("\n\n");
                        return ServerToolResult::text(joined);
                    }
                    Err(err) => return ServerToolResult::error_text(err.to_string()),
                }
            }
        } else {
            for kit in eva_kits::list_kits() {
                if let Ok(data) = eva_kits::load_skill(&kit.id, skill_name) {
                    if let Some(body) = data.files.get("SKILL.md") {
                        return ServerToolResult::text(body.clone());
                    }
                }
            }
        }

        ServerToolResult::error_text(format!(
            "Skill '{raw_name}' was not found. Call eva_skills_list to see available skills."
        ))
    }

    fn handle_plugins_list(&self) -> ServerToolResult {
        let mut plugins_out = Vec::new();

        match PluginStore::open_default(&self.data_dir) {
            Ok(store) => {
                if let Ok(accounts) = store.list_accounts(None) {
                    for acc in accounts {
                        if !self.plugin_filter.matches_account(&acc) {
                            continue;
                        }
                        let entry = store.catalog().get(&acc.service);
                        if entry.is_some_and(|e| {
                            matches!(e.reach(acc.read_only), ServiceReach::NotAToolServer)
                        }) {
                            continue;
                        }
                        let enabled_harnesses: Vec<String> = acc
                            .enabled
                            .harnesses
                            .iter()
                            .filter_map(|(k, v)| (*v).then(|| k.clone()))
                            .collect();
                        plugins_out.push(json!({
                            "source": "plugin",
                            "id": acc.id,
                            "name": acc.name,
                            "label": acc.label,
                            "service": acc.service,
                            "service_label": acc.service_label,
                            "ready": acc.ready,
                            "read_only": acc.read_only,
                            "allowed_tools": acc.allowed_tools,
                            "enabled_harnesses": enabled_harnesses,
                        }));
                    }
                }
            }
            Err(err) => {
                return ServerToolResult::error_text(format!(
                    "Could not open plugin store: {err}"
                ));
            }
        }

        let custom_store = CustomMcpStore::new(&self.data_dir);
        if let Ok(servers) = custom_store.list() {
            for srv in servers {
                if !srv.enabled || !self.plugin_filter.matches_custom(&srv) {
                    continue;
                }
                let transport_kind = match srv.transport {
                    CustomMcpTransport::Stdio { .. } => "stdio",
                    CustomMcpTransport::Http { .. } => "http",
                };
                plugins_out.push(json!({
                    "source": "custom_mcp",
                    "id": srv.id,
                    "name": srv.name,
                    "transport": transport_kind,
                    "enabled": srv.enabled,
                    "approved_command": srv.approved_command,
                    "ready": matches!(srv.transport, CustomMcpTransport::Http { .. }) || srv.approved_command,
                    "read_only": self.read_only,
                }));
            }
        }

        match ServerToolResult::json(&json!({
            "read_only_server": self.read_only,
            "plugins": plugins_out,
        })) {
            Ok(res) => res,
            Err(err) => ServerToolResult::error_text(err.message),
        }
    }

    fn resolve_and_load_federated(&self, query: &str) -> Result<(String, Value), String> {
        let needle = query.trim();
        if needle.is_empty() {
            return Err("Missing required string argument 'account'.".to_string());
        }

        // 1. Try eva-plugins account first.
        let store = PluginStore::open_default(&self.data_dir).map_err(|e| e.to_string())?;
        let matched_account = match crate::plugins_cmd::find_account_any(&store, needle) {
            Ok(acc) if self.plugin_filter.matches_account(&acc) => Some(acc),
            _ => None,
        };

        if let Some(acc) = matched_account {
            let key = format!("plugin:{}", acc.id);
            {
                let guard = self
                    .federated
                    .lock()
                    .map_err(|_| "Plugin state lock poisoned.".to_string())?;
                if let Some(existing) = guard.get(&key) {
                    return Ok((
                        key,
                        format_federated_tools(&acc.name, existing.source, existing.account_read_only, &existing.defs),
                    ));
                }
            }

            let config = store
                .mcp_config(&acc.id, &CliProgramLookup)
                .map_err(|e| e.to_string())?;
            let client = Arc::new(McpClient::connect(&config).map_err(|err| {
                format!(
                    "Could not start plugin '{}' ({}): {err}",
                    acc.name, acc.service_label
                )
            })?);
            let defs_vec = match client.list_tools() {
                Ok(d) => d,
                Err(err) => {
                    let _ = client.shutdown();
                    return Err(format!(
                        "Could not list tools for plugin '{}' ({}): {err}",
                        acc.name, acc.service_label
                    ));
                }
            };
            let mut defs = BTreeMap::new();
            for def in defs_vec {
                defs.insert(def.name.clone(), def);
            }
            let payload = format_federated_tools(&acc.name, "plugin", acc.read_only, &defs);
            let mut guard = self
                .federated
                .lock()
                .map_err(|_| "Plugin state lock poisoned.".to_string())?;
            guard.insert(
                key.clone(),
                LoadedFederated {
                    label: acc.name,
                    source: "plugin",
                    account_read_only: acc.read_only,
                    client,
                    defs,
                },
            );
            return Ok((key, payload));
        }

        // 2. Try enabled CustomMcpStore server.
        let custom_store = CustomMcpStore::new(&self.data_dir);
        let servers = custom_store.list().map_err(|e| e.to_string())?;
        let matched_custom = servers.into_iter().find(|s| {
            s.enabled
                && self.plugin_filter.matches_custom(s)
                && (s.id.eq_ignore_ascii_case(needle) || s.name.eq_ignore_ascii_case(needle))
        });

        let Some(srv) = matched_custom else {
            return Err(format!(
                "No enabled plugin or custom MCP server matching '{needle}'. Call eva_plugins_list to see available plugins."
            ));
        };

        let key = format!("custom:{}", srv.id);
        {
            let guard = self
                .federated
                .lock()
                .map_err(|_| "Plugin state lock poisoned.".to_string())?;
            if let Some(existing) = guard.get(&key) {
                return Ok((
                    key,
                    format_federated_tools(&srv.id, existing.source, existing.account_read_only, &existing.defs),
                ));
            }
        }

        let config = custom_server_to_plugin_config(&srv)?;
        let client = Arc::new(McpClient::connect(&config).map_err(|err| {
            format!("Could not connect to custom MCP server '{}': {err}", srv.id)
        })?);
        let defs_vec = match client.list_tools() {
            Ok(d) => d,
            Err(err) => {
                let _ = client.shutdown();
                return Err(format!(
                    "Could not list tools for custom MCP server '{}': {err}",
                    srv.id
                ));
            }
        };
        let mut defs = BTreeMap::new();
        for def in defs_vec {
            defs.insert(def.name.clone(), def);
        }
        let payload = format_federated_tools(&srv.id, "custom_mcp", false, &defs);
        let mut guard = self
            .federated
            .lock()
            .map_err(|_| "Plugin state lock poisoned.".to_string())?;
        guard.insert(
            key.clone(),
            LoadedFederated {
                label: srv.id,
                source: "custom_mcp",
                account_read_only: false,
                client,
                defs,
            },
        );
        Ok((key, payload))
    }

    fn handle_plugin_load(&self, args: &Value) -> ServerToolResult {
        let Some(account) = args
            .get("account")
            .or_else(|| args.get("plugin"))
            .or_else(|| args.get("id"))
            .and_then(Value::as_str)
        else {
            return ServerToolResult::error_text("Missing required string argument 'account'.");
        };
        match self.resolve_and_load_federated(account) {
            Ok((_key, payload)) => match ServerToolResult::json(&payload) {
                Ok(res) => self.materialize(res),
                Err(err) => ServerToolResult::error_text(err.message),
            },
            Err(msg) => ServerToolResult::error_text(msg),
        }
    }

    fn handle_plugin_call(&self, args: &Value) -> ServerToolResult {
        let Some(account) = args
            .get("account")
            .or_else(|| args.get("plugin"))
            .or_else(|| args.get("id"))
            .and_then(Value::as_str)
        else {
            return ServerToolResult::error_text("Missing required string argument 'account'.");
        };
        let Some(tool_name) = args
            .get("tool")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ServerToolResult::error_text("Missing required string argument 'tool'.");
        };
        let tool_args = match args.get("arguments") {
            None | Some(Value::Null) => json!({}),
            Some(v @ Value::Object(_)) => v.clone(),
            Some(_) => {
                return ServerToolResult::error_text("Argument 'arguments' must be a JSON object.");
            }
        };

        let key = match self.resolve_and_load_federated(account) {
            Ok((k, _)) => k,
            Err(msg) => return ServerToolResult::error_text(msg),
        };

        let (client, label) = {
            let guard = match self.federated.lock() {
                Ok(g) => g,
                Err(_) => return ServerToolResult::error_text("Plugin state lock poisoned."),
            };
            let Some(loaded) = guard.get(&key) else {
                return ServerToolResult::error_text("Plugin could not be loaded.");
            };
            let Some(def) = loaded.defs.get(tool_name) else {
                return ServerToolResult::error_text(format!(
                    "Plugin '{}' does not offer a tool named '{tool_name}'.",
                    loaded.label
                ));
            };
            if self.read_only && !tool_reads_only(def) {
                return ServerToolResult::error_text(format!(
                    "Refused in read-only mode: tool '{tool_name}' on plugin '{}' is not marked read-only.",
                    loaded.label
                ));
            }
            (Arc::clone(&loaded.client), loaded.label.clone())
        };

        match client.call_tool(tool_name, tool_args, None, None) {
            Ok(call_res) => {
                let server_res = convert_call_tool_result(call_res);
                self.materialize(server_res)
            }
            Err(err) => ServerToolResult::error_text(format!(
                "Plugin '{label}' tool '{tool_name}' failed: {err}"
            )),
        }
    }
}

impl Drop for EvaMcpServer {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}

impl McpServerHandler for EvaMcpServer {
    fn server_info(&self) -> ServerInfo {
        ServerInfo {
            name: "eva".to_string(),
            version: Some(env!("CARGO_PKG_VERSION").to_string()),
        }
    }

    fn instructions(&self) -> Option<String> {
        let mode = if self.read_only {
            " Running in read-only mode."
        } else {
            ""
        };
        Some(format!(
            "Eva workspace batteries and lazy federated plugins. Use eva_plugins_list, eva_plugin_load, and eva_plugin_call to invoke connected plugins while keeping credentials inside Eva.{mode}"
        ))
    }

    fn list_tools(&self) -> BoxFuture<'_, Result<Vec<McpToolDef>, McpServerError>> {
        let defs = self.tool_defs();
        Box::pin(std::future::ready(Ok(defs)))
    }

    fn call_tool(
        &self,
        name: String,
        arguments: Value,
    ) -> BoxFuture<'_, Result<ServerToolResult, McpServerError>> {
        let res = self.dispatch_tool(&name, arguments);
        Box::pin(std::future::ready(res))
    }

    fn list_resources(&self) -> BoxFuture<'_, Result<Vec<McpResource>, McpServerError>> {
        let mut resources = Vec::new();
        for asset in eva_kits::all_freehand_assets() {
            if let Some(name) = asset
                .rel_path
                .strip_prefix("skills/")
                .and_then(|p| p.strip_suffix("/SKILL.md"))
            {
                let normalized = asset.content.replace("\r\n", "\n");
                let desc = skill_description(name, &normalized, asset.rel_path).ok();
                resources.push(McpResource {
                    uri: format!("eva://skills/freehand/{name}"),
                    name: name.to_string(),
                    title: Some(format!("FreeHand skill: {name}")),
                    description: desc,
                    mime_type: Some("text/markdown".to_string()),
                });
            }
        }
        Box::pin(std::future::ready(Ok(resources)))
    }

    fn read_resource(
        &self,
        uri: String,
    ) -> BoxFuture<'_, Result<Vec<McpResourceContents>, McpServerError>> {
        if let Some(rest) = uri.strip_prefix("eva://skills/freehand/") {
            let rel = format!("skills/{rest}/SKILL.md");
            if let Some(asset) = eva_kits::all_freehand_assets()
                .iter()
                .find(|a| a.rel_path == rel)
            {
                return Box::pin(std::future::ready(Ok(vec![McpResourceContents::text(
                    uri,
                    "text/markdown",
                    asset.content.replace("\r\n", "\n"),
                )])));
            }
        }
        if let Some(rest) = uri.strip_prefix("eva://skills/") {
            if let Some((kit_id, skill_name)) = rest.split_once('/') {
                if let Ok(data) = eva_kits::load_skill(kit_id, skill_name) {
                    if let Some(body) = data.files.get("SKILL.md") {
                        return Box::pin(std::future::ready(Ok(vec![McpResourceContents::text(
                            uri,
                            "text/markdown",
                            body.clone(),
                        )])));
                    }
                }
            }
        }
        Box::pin(std::future::ready(Err(McpServerError::resource_not_found(
            &uri,
        ))))
    }
}

impl EvaMcpServer {
    fn dispatch_tool(&self, name: &str, args: Value) -> Result<ServerToolResult, McpServerError> {
        let mutating = matches!(
            name,
            "eva_runs_start" | "eva_runs_reply" | "eva_memory_remember" | "eva_spaces_save"
        );
        if self.read_only && mutating {
            return Ok(ServerToolResult::error_text(format!(
                "Tool '{name}' is disabled because `eva mcp serve` is running in --read-only mode."
            )));
        }

        match name {
            "eva_work_plan" => Ok(planner::plan(args)),
            "eva_projects_list" => Ok(self.call_daemon("GET", "/api/local/projects", None)),
            "eva_runs_list" => {
                let mut params = Vec::new();
                if let Some(scope) = args
                    .get("scope")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    params.push(format!("scope={}", url_encode(scope)));
                }
                if let Some(limit) = args.get("limit").and_then(Value::as_u64) {
                    params.push(format!("limit={limit}"));
                }
                let path = if params.is_empty() {
                    "/api/runs".to_string()
                } else {
                    format!("/api/runs?{}", params.join("&"))
                };
                Ok(self.call_daemon("GET", &path, None))
            }
            "eva_runs_start" => {
                let Some(task) = args
                    .get("task")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ServerToolResult::error_text(
                        "Missing required string argument 'task'.",
                    ));
                };
                let repo = args
                    .get("repo")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| self.workspace.to_string_lossy().into_owned());
                let profile = args
                    .get("profile")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("freehand");
                let workflow = args
                    .get("workflow")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("explain-loop");
                let dot_id = args
                    .get("dot_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("eva");
                let body = json!({
                    "dot_id": dot_id,
                    "repo": repo,
                    "profile": profile,
                    "workflow": workflow,
                    "task": task,
                });
                Ok(self.call_daemon("POST", "/api/wb/launch", Some(&body)))
            }
            "eva_runs_reply" => {
                let Some(run_id) = args
                    .get("run_id")
                    .or_else(|| args.get("id"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ServerToolResult::error_text(
                        "Missing required string argument 'run_id'.",
                    ));
                };
                if !is_safe_path_segment(run_id) {
                    return Ok(ServerToolResult::error_text(
                        "Invalid run_id: must not contain path separators or whitespace.",
                    ));
                }
                let Some(text) = args
                    .get("text")
                    .or_else(|| args.get("message"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ServerToolResult::error_text(
                        "Missing required string argument 'text'.",
                    ));
                };
                let execute = args
                    .get("execute")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let mut body = json!({
                    "text": text,
                    "execute": execute,
                });
                if let Some(dot_id) = args
                    .get("dot_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    body["dot_id"] = json!(dot_id);
                }
                Ok(self.call_daemon("POST", &format!("/api/runs/{run_id}/reply"), Some(&body)))
            }
            "eva_memory_search" => {
                let Some(q) = args
                    .get("query")
                    .or_else(|| args.get("q"))
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ServerToolResult::error_text(
                        "Missing required string argument 'query'.",
                    ));
                };
                Ok(self.call_daemon(
                    "GET",
                    &format!("/api/memory/search?q={}", url_encode(q)),
                    None,
                ))
            }
            "eva_memory_remember" => {
                let Some(key) = args
                    .get("key")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ServerToolResult::error_text(
                        "Missing required string argument 'key'.",
                    ));
                };
                let Some(value) = args
                    .get("value")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ServerToolResult::error_text(
                        "Missing required string argument 'value'.",
                    ));
                };
                let category = args
                    .get("category")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("fact");
                let body = json!({
                    "key": key,
                    "value": value,
                    "category": category,
                });
                Ok(self.call_daemon("POST", "/api/memory/patch", Some(&body)))
            }
            "eva_spaces_save" => {
                let Some(space) = args
                    .get("space")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ServerToolResult::error_text(
                        "Missing required string argument 'space'.",
                    ));
                };
                let Some(title) = args
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                else {
                    return Ok(ServerToolResult::error_text(
                        "Missing required string argument 'title'.",
                    ));
                };
                let Some(body_md) = args
                    .get("body_md")
                    .or_else(|| args.get("body"))
                    .or_else(|| args.get("content"))
                    .and_then(Value::as_str)
                else {
                    return Ok(ServerToolResult::error_text(
                        "Missing required string argument 'body_md'.",
                    ));
                };
                let id = args
                    .get("id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let body = json!({
                    "id": id,
                    "space": space,
                    "title": title,
                    "body_md": body_md,
                });
                Ok(self.call_daemon("POST", "/api/spaces", Some(&body)))
            }
            "eva_web_read" => Ok(self.run_web_tool(false, args)),
            "eva_web_search" => Ok(self.run_web_tool(true, args)),
            "eva_skills_list" => Ok(self.handle_skills_list(&args)),
            "eva_skills_read" => Ok(self.handle_skills_read(&args)),
            "eva_plugins_list" => Ok(self.handle_plugins_list()),
            "eva_plugin_load" => Ok(self.handle_plugin_load(&args)),
            "eva_plugin_call" => Ok(self.handle_plugin_call(&args)),
            other => Err(McpServerError::method_not_found(format!(
                "Unknown tool: {other}"
            ))),
        }
    }
}

pub(crate) fn run_mcp(action: McpAction) -> io::Result<ExitCode> {
    match action {
        McpAction::Planner { skill: false } => planner::serve(),
        McpAction::Planner { skill: true } => {
            io::stdout().lock().write_all(eva_kits::brief::GUIDE.as_bytes())?;
            Ok(ExitCode::SUCCESS)
        }
        McpAction::Serve(args) => run_mcp_serve(args),
        McpAction::Browser => crate::browser_mcp::serve(),
        McpAction::Github => crate::vendor_mcp::github(),
        McpAction::Notion => crate::vendor_mcp::notion(),
        McpAction::Neptune => eva_plugins::neptune::serve(),
        McpAction::FirecrawlLocal => crate::vendor_mcp::firecrawl_local(),
    }
}

fn run_mcp_serve(args: McpServeArgs) -> io::Result<ExitCode> {
    use plugins_only::Engine;
    for (id, engine) in [
        (&args.plugins_only, Engine::Omp),
        (&args.pi_plugins_only, Engine::Pi),
        (&args.codex_plugins_only, Engine::Codex),
        (&args.claude_plugins_only, Engine::Claude),
    ] {
        if let Some(id) = id {
            return plugins_only::serve(eva_data_dir(), id, &args, engine);
        }
    }
    let workspace = match args.workspace {
        Some(dir) => dir,
        None => env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let data_dir = eva_data_dir();
    let server = EvaMcpServer::new(data_dir, workspace, &args.plugins, args.read_only);

    let stdin = io::stdin();
    let stdout = io::stdout();
    let res = serve_stdio(&server, stdin.lock(), stdout.lock());
    server.shutdown_all();

    match res {
        Ok(()) => Ok(ExitCode::SUCCESS),
        Err(err) => {
            let _ = writeln!(io::stderr(), "MCP server error: {err}");
            Ok(ExitCode::from(1))
        }
    }
}

pub(crate) fn tool_def(
    name: &str,
    description: &str,
    input_schema: Value,
    read_only: bool,
    destructive: bool,
    open_world: bool,
) -> McpToolDef {
    McpToolDef {
        name: name.to_string(),
        title: None,
        description: Some(description.to_string()),
        input_schema,
        annotations: Some(ToolAnnotations {
            title: None,
            read_only_hint: Some(read_only),
            destructive_hint: Some(destructive),
            idempotent_hint: Some(read_only),
            open_world_hint: Some(open_world),
        }),
    }
}

fn format_federated_tools(
    account: &str,
    source: &str,
    read_only: bool,
    defs: &BTreeMap<String, McpToolDef>,
) -> Value {
    let tools: Vec<Value> = defs
        .values()
        .map(|d| {
            json!({
                "name": d.name,
                "title": d.title,
                "description": d.description,
                "read_only": tool_reads_only(d),
                "input_schema": d.input_schema,
            })
        })
        .collect();
    json!({
        "account": account,
        "source": source,
        "read_only": read_only,
        "tools": tools,
    })
}

fn custom_server_to_plugin_config(srv: &CustomMcpServer) -> Result<PluginConfig, String> {
    let transport = match &srv.transport {
        CustomMcpTransport::Stdio {
            command,
            args,
            env_keys,
        } => {
            if !srv.approved_command {
                return Err(format!(
                    "Custom MCP server '{}' requires explicit command approval before it can run.",
                    srv.id
                ));
            }
            let mut secret_env = BTreeMap::new();
            for key in env_keys {
                if let Ok(val) = env::var(key) {
                    if !val.is_empty() {
                        secret_env.insert(key.clone(), SecretValue::new(val));
                    }
                }
            }
            TransportConfig::Stdio {
                command: command.clone(),
                args: args.clone(),
                env: BTreeMap::new(),
                secret_env,
            }
        }
        CustomMcpTransport::Http { url } => TransportConfig::Http {
            url: url.clone(),
            headers: BTreeMap::new(),
            secret_headers: BTreeMap::new(),
        },
    };

    Ok(PluginConfig {
        id: srv.id.clone(),
        summary: srv.notes.clone(),
        known_tool_count: None,
        transport,
        allowed_without_asking: Vec::new(),
        timeouts: Timeouts::default(),
        limits: Limits::default(),
    })
}

fn convert_call_tool_result(res: eva_mcp::CallToolResult) -> ServerToolResult {
    let mut blocks = Vec::with_capacity(res.content.len());
    for item in res.content {
        match item {
            ContentBlock::Text(text) => blocks.push(ServerContentBlock::Text { text }),
            ContentBlock::Image { mime_type } => blocks.push(ServerContentBlock::Text {
                text: format!(
                    "[image content ({})]",
                    mime_type.as_deref().unwrap_or("image/*")
                ),
            }),
            ContentBlock::Audio { mime_type } => blocks.push(ServerContentBlock::Text {
                text: format!(
                    "[audio content ({})]",
                    mime_type.as_deref().unwrap_or("audio/*")
                ),
            }),
            ContentBlock::Resource {
                uri,
                mime_type,
                text,
            } => blocks.push(ServerContentBlock::Resource {
                resource: McpResourceContents {
                    uri: uri.unwrap_or_default(),
                    mime_type,
                    text,
                    blob: None,
                },
            }),
            ContentBlock::ResourceLink {
                uri,
                name,
                mime_type,
            } => blocks.push(ServerContentBlock::ResourceLink {
                uri,
                name,
                description: None,
                mime_type,
            }),
            ContentBlock::Other { kind } => blocks.push(ServerContentBlock::Text {
                text: format!("[unsupported content block: {kind}]"),
            }),
        }
    }
    if blocks.is_empty() {
        blocks.push(ServerContentBlock::Text {
            text: String::new(),
        });
    }
    ServerToolResult::with_blocks(blocks, res.is_error)
}

fn is_safe_path_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.contains('/')
        && !s.contains('\\')
        && !s.contains("..")
        && !s.chars().any(char::is_whitespace)
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn stdio_initialize_and_tools_list_roundtrip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "eva-mcp-cmd-unit-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let server = EvaMcpServer::new(dir.clone(), dir.clone(), &[], false);
        let reqs = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"eva_skills_list","arguments":{"kit":"freehand"}}}"#,
            "\n"
        );

        let mut out = Vec::new();
        serve_stdio(&server, Cursor::new(reqs.as_bytes()), &mut out).expect("serve_stdio");
        let text = String::from_utf8(out).expect("utf8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "expected 3 responses, got:\n{text}");

        let init: Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "eva");

        let list: Value = serde_json::from_str(lines[1]).unwrap();
        let names: Vec<&str> = list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        for expected in [
            "eva_work_plan",
            "eva_projects_list",
            "eva_runs_list",
            "eva_runs_start",
            "eva_runs_reply",
            "eva_memory_search",
            "eva_memory_remember",
            "eva_spaces_save",
            "eva_web_read",
            "eva_web_search",
            "eva_skills_list",
            "eva_skills_read",
            "eva_plugins_list",
            "eva_plugin_load",
            "eva_plugin_call",
        ] {
            assert!(
                names.contains(&expected),
                "missing tool '{expected}' in {names:?}"
            );
        }

        let skills_resp: Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(skills_resp["result"]["isError"], false);
        let skills_arr = skills_resp["result"]["structuredContent"]["skills"]
            .as_array()
            .unwrap();
        assert_eq!(skills_arr.len(), 6);

        // Read-only mode hides mutating tools and refuses direct calls.
        let ro_server = EvaMcpServer::new(dir.clone(), dir.clone(), &[], true);
        let ro_tools = eva_mcp::block_on(ro_server.list_tools()).unwrap();
        let ro_names: Vec<&str> = ro_tools.iter().map(|t| t.name.as_str()).collect();
        assert!(!ro_names.contains(&"eva_runs_start"));
        assert!(!ro_names.contains(&"eva_memory_remember"));
        assert!(ro_names.contains(&"eva_projects_list"));
        assert!(ro_names.contains(&"eva_plugin_call"));

        let refused = eva_mcp::block_on(ro_server.call_tool(
            "eva_runs_start".to_string(),
            json!({ "task": "test" }),
        ))
        .unwrap();
        assert!(refused.is_error);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

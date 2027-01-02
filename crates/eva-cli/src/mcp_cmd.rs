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
#[cfg(feature = "full")]
use eva_control::{Api, CallError, LocalEva};
use eva_harness::{ToolContext, Workspace};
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
use eva_plugins::access::{App, Caller, Says, Who};
use eva_plugins::sort::surely_reads;
use eva_plugins::{AccountView, PluginStore, ServiceReach};
use eva_webtools::{PageCache, DEFAULT_CACHE_CAPACITY, DEFAULT_CACHE_TTL, SEARCH_OFF};
use serde_json::{json, Value};

use crate::plugins_cmd::CliProgramLookup;
use crate::settings_cmd::{load_settings, SettingsOverrides};
use crate::eva_data_dir;

mod add;
pub(crate) mod visuals;
pub(crate) use add::opened;
#[cfg(feature = "full")]
mod one_run;
#[cfg(feature = "full")]
mod planner;
#[cfg(feature = "full")]
mod plugins_only;

#[derive(Subcommand)]
pub(crate) enum McpAction {
    /// Connect a tool server from a link, a command, a README's JSON or a name.
    Add(add::McpAddArgs),
    /// Remove a tool server you added.
    Remove {
        /// Name, label or ID of the server.
        name: String,
    },
    #[cfg(feature = "full")]
    /// Prepare Work plans for review without accessing projects or accounts.
    Planner {
        /// Print the companion SKILL.md and exit instead of opening stdio.
        #[arg(long)]
        skill: bool,
    },
    #[cfg(feature = "full")]
    /// Serve browser checks for a local web app in an isolated Chromium profile.
    Browser,
    /// Serve read-only GitHub CLI checks for one saved login and repository.
    Github,
    /// Serve read-only inbox summaries for a single saved account.
    Inbox { provider: String },
    /// Serve read-only Notion CLI checks for one saved workspace and page.
    Notion,
    /// Run the installed NeptuneMemory server for one registered graph alias.
    Neptune,
    #[cfg(feature = "full")]
    /// Read public web pages with the Firecrawl Local adapter installed from Plugins.
    FirecrawlLocal,
    /// Give Eva's tools and connected plugins to another program over MCP (stdio).
    Serve(McpServeArgs),
    /// Serve local PNG and PDF creation, with optional AI images.
    Visuals {
        /// Offer AI images if the owner enabled an image provider for MCP.
        #[arg(long)]
        images: bool,
    },
}

#[derive(Args, Debug, Clone)]
pub(crate) struct McpServeArgs {
    /// Workspace directory to associate with MCP operations (defaults to current directory).
    #[arg(long)]
    pub(crate) workspace: Option<PathBuf>,

    /// Plugin accounts to federate (`all`, `none`, or one or more account IDs/names/services).
    #[arg(long = "plugins", value_name = "all|ID", num_args = 1.., value_delimiter = ',')]
    pub(crate) plugins: Vec<String>,

    #[cfg(feature = "full")]
    /// Serve only the tools explicitly shared with OMP Chat for one exact plugin account ID.
    #[arg(long, value_name = "ACCOUNT_ID", conflicts_with_all = ["plugins", "workspace"])]
    pub(crate) plugins_only: Option<String>,

    #[cfg(feature = "full")]
    /// Recheck automatic OMP sharing for this trusted launch folder on each call.
    #[arg(long, requires = "plugins_only", value_name = "FOLDER")]
    pub(crate) omp_folder: Option<PathBuf>,

    #[cfg(feature = "full")]
    /// Serve only the tools explicitly shared with native Pi Chat for one exact account ID.
    #[arg(long, value_name = "ACCOUNT_ID", conflicts_with_all = ["plugins", "workspace", "plugins_only"])]
    pub(crate) pi_plugins_only: Option<String>,

    #[cfg(feature = "full")]
    /// Serve one account's explicitly shared Codex Chat tools.
    #[arg(long, value_name = "ACCOUNT_ID", group = "scoped_chat", requires = "chat_tools",
        conflicts_with_all = ["plugins", "workspace", "plugins_only", "pi_plugins_only"])]
    pub(crate) codex_plugins_only: Option<String>,

    #[cfg(feature = "full")]
    /// Serve one account's explicitly shared Claude Chat tools.
    #[arg(long, value_name = "ACCOUNT_ID", group = "scoped_chat", requires = "chat_tools",
        conflicts_with_all = ["plugins", "workspace", "plugins_only", "pi_plugins_only"])]
    pub(crate) claude_plugins_only: Option<String>,

    #[cfg(feature = "full")]
    /// Exact saved tool list at launch, sorted and comma-separated.
    #[arg(long, value_name = "NAMES", requires = "scoped_chat")]
    pub(crate) chat_tools: Option<String>,

    #[cfg(feature = "full")]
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

#[derive(PartialEq)]
enum Connection {
    Account(Option<String>),
    Custom(Box<CustomMcpServer>),
}

const CHANGED: &str = "The connection changed. Load its tools again.";

struct LoadedFederated {
    connection: Connection,
    label: String,
    client: Arc<McpClient>,
    defs: BTreeMap<String, McpToolDef>,
}

/// Pure-Rust MCP server backing `eva mcp serve`.
pub(crate) struct EvaMcpServer {
    data_dir: PathBuf,
    workspace: PathBuf,
    plugin_filter: PluginFilter,
    read_only: bool,
    cache_dir: PathBuf,
    pages: Arc<PageCache>,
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
            pages: Arc::new(PageCache::new(DEFAULT_CACHE_TTL, DEFAULT_CACHE_CAPACITY)),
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
            eva_mcp::visuals::definition(),
            #[cfg(feature = "full")]
            planner::definition(),
            #[cfg(feature = "full")]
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
            #[cfg(feature = "full")]
            tool_def(
                "eva_runs_list",
                "List active, waiting, and recent Eva Workbench runs. A run that waits comes with its plan or question. Read it before you reply.",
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
                            "maximum": 100,
                            "description": "Maximum number of runs to return."
                        }
                    },
                    "additionalProperties": false
                }),
                true,
                false,
                false,
            ),
            #[cfg(feature = "full")]
            tool_def(
                "eva_runs_start",
                "Start a Workbench run through the running Eva: another coding agent works in a copy of the repository. The answer has its run_id. The usual workflow writes a plan first and waits for a yes (eva_runs_reply with execute). Look at it with eva_runs_show.",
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
                            "description": "Which agent works: freehand, claude-cli, codex-cli, agy-cli or another profile of the workbench. Leave it out for the one that this Eva uses for runs."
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
            #[cfg(feature = "full")]
            tool_def(
                "eva_runs_show",
                "One Eva Workbench run: whether it works, waits, is done or failed, its branch, what its check found, and its plan or question.",
                json!({
                    "type": "object",
                    "properties": {
                        "run_id": {
                            "type": "string",
                            "description": "Workbench run identifier."
                        },
                        "wait_secs": {
                            "type": "integer",
                            "minimum": 0,
                            "maximum": one_run::WAIT_MAX,
                            "description": "Answer only when the run stops working, or after so many seconds. Call it again to wait longer."
                        }
                    },
                    "required": ["run_id"],
                    "additionalProperties": false
                }),
                true,
                false,
                false,
            ),
            #[cfg(feature = "full")]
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
            #[cfg(feature = "full")]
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
            #[cfg(feature = "full")]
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
                            "description": "Value or summary to remember, at most 240 characters."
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
            #[cfg(feature = "full")]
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
                "Search the web and get titles, addresses, dates and short summaries. No key or account is needed. Read a result with eva_web_read.",
                json!({
                    "type": "object",
                    "properties": {
                        "query": {
                            "type": "string",
                            "description": "Search query."
                        },
                        "recent": {
                            "type": "boolean",
                            "description": "True for news: only pages of about the past week."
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

        if !self.read_only && eva_images::enabled(&self.data_dir, eva_images::Audience::Mcp) {
            tools.push(eva_mcp::visuals::image_definition());
        }
        if self.read_only {
            tools.retain(|t| t.is_reads_only_hint());
        }
        tools
    }

    #[cfg(feature = "full")]
    fn call_daemon(&self, method: &str, path: &str, body: Option<&Value>) -> ServerToolResult {
        let api = LocalEva::new(&self.data_dir);
        match api.call(method, path, body) {
            Ok((status, val)) if (200..300).contains(&status) => {
                match ServerToolResult::json(&val) {
                    Ok(res) => self.materialize(res),
                    Err(err) => ServerToolResult::error_text(err.message),
                }
            }
            Ok((401, _)) => ServerToolResult::error_text(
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
        let Ok(settings) = load_settings(&SettingsOverrides::default()) else {
            return ServerToolResult::error_text(
                "Eva could not load web settings. Check settings.toml with `eva settings show`.",
            );
        };
        // Built for every call, so a changed setting counts at once. The pages stay in the cache.
        let config = crate::web_search_cmd::web_config(&settings);
        let wanted = if is_search { "search_web" } else { "read_page" };
        let built = eva_webtools::build_tools_with_cache(config, Arc::clone(&self.pages));
        let Some(tool) = built.into_iter().find(|tool| tool.name() == wanted) else {
            return ServerToolResult::error_text(SEARCH_OFF);
        };

        let ws = match Workspace::new(&self.workspace) {
            Ok(w) => w,
            Err(err) => {
                return ServerToolResult::error_text(format!("Invalid workspace folder: {err}"));
            }
        };
        let cancel = AtomicBool::new(false);
        let ctx = ToolContext { command_timeout_max: Duration::from_secs(30), output_limit: 64 * 1024, ..ToolContext::new(&ws, &cancel) };
        let output = tool.run(args, &ctx);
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
            for asset in own_skills() {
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
            if let Some(asset) = own_skills()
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
                        // Eva cannot tell which agent asks here, so an app of some agents is left out.
                        if !self.plugin_filter.matches_account(&acc) || !acc.open_to_programs() {
                            continue;
                        }
                        let entry = acc.entry(store.catalog());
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

    // A name can be reused after a disconnect. Never reuse the previous process
    // or send a pending call to a different account behind the same name.
    fn cached_tools(&self, key: &str, connection: &Connection, label: &str, app: Option<&App>) -> Result<Option<Value>, String> {
        let mut guard = self.federated.lock().map_err(|_| "Plugin state lock poisoned.".to_string())?;
        let Some(existing) = guard.get(key) else { return Ok(None) };
        if &existing.connection == connection {
            return Ok(Some(format_federated_tools(label, app, &existing.defs)));
        }
        let old = guard.remove(key);
        drop(guard);
        if let Some(old) = old {
            let _ = old.client.shutdown();
        }
        Err(CHANGED.to_string())
    }

    fn resolve_and_load_federated(&self, query: &str) -> Result<(String, Value), String> {
        let needle = query.trim();
        if needle.is_empty() {
            return Err("Missing required string argument 'account'.".to_string());
        }

        // 1. Try eva-plugins account first.
        let store = PluginStore::open_default(&self.data_dir).map_err(|e| e.to_string())?;
        let matched_account = match crate::plugins_cmd::find_account_any(&store, needle) {
            Ok(acc) if self.plugin_filter.matches_account(&acc) && acc.open_to_programs() => Some(acc),
            _ => None,
        };

        if let Some(acc) = matched_account {
            let key = format!("plugin:{}", acc.id);
            let app = store.app(&acc.id).map_err(|e| e.to_string())?;
            if !app.account.open_to_programs() || app.account.native_revision != acc.native_revision {
                return Err(CHANGED.to_string());
            }
            let connection = Connection::Account(acc.native_revision);
            if let Some(tools) = self.cached_tools(&key, &connection, &acc.name, Some(&app))? {
                return Ok((key, tools));
            }

            let config = store
                .mcp_config(&acc.id, &CliProgramLookup)
                .map_err(|e| e.to_string())?;
            let client = Arc::new(McpClient::connect(&config).map_err(|err| {
                format!(
                    "Could not start plugin '{}' ({}): {}",
                    acc.name, acc.service_label, err.about(&acc.service_label)
                )
            })?);
            let defs_vec = match client.list_tools() {
                Ok(d) => d,
                Err(err) => {
                    let _ = client.shutdown();
                    return Err(format!(
                        "Could not list tools for plugin '{}' ({}): {}",
                        acc.name, acc.service_label, err.about(&acc.service_label)
                    ));
                }
            };
            let app = store.saw_tools(&acc.id, &defs_vec).map_err(|e| {
                let _ = client.shutdown();
                e.to_string()
            })?;
            if !app.account.open_to_programs() || connection != Connection::Account(app.account.native_revision.clone()) {
                let _ = client.shutdown();
                return Err(CHANGED.to_string());
            }
            let defs = defs_vec.into_iter().map(|def| (def.name.clone(), def)).collect();
            let payload = format_federated_tools(&acc.name, Some(&app), &defs);
            let mut guard = self
                .federated
                .lock()
                .map_err(|_| "Plugin state lock poisoned.".to_string())?;
            guard.insert(
                key.clone(),
                LoadedFederated {
                    connection,
                    label: acc.name,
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
        let connection = Connection::Custom(Box::new(srv.clone()));
        if let Some(tools) = self.cached_tools(&key, &connection, &srv.id, None)? {
            return Ok((key, tools));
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
        let payload = format_federated_tools(&srv.id, None, &defs);
        let mut guard = self
            .federated
            .lock()
            .map_err(|_| "Plugin state lock poisoned.".to_string())?;
        guard.insert(
            key.clone(),
            LoadedFederated {
                connection,
                label: srv.id,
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

    /// Why this call may not run. What the person chose is read again for every call. A server from
    /// the older list of own MCP servers has no such choice.
    fn refuses(&self, key: &str, loaded: &LoadedFederated, def: &McpToolDef, arguments: &Value) -> Option<String> {
        let label = &loaded.label;
        let app = match key.strip_prefix("plugin:") {
            Some(id) => match PluginStore::open_default(&self.data_dir).and_then(|store| store.app(id)) {
                Ok(app) if loaded.connection == Connection::Account(app.account.native_revision.clone()) => Some(app),
                Ok(_) => return Some(CHANGED.into()),
                Err(err) => return Some(err.to_string()),
            },
            None => {
                let Connection::Custom(saved) = &loaded.connection else { return Some(CHANGED.into()) };
                if !CustomMcpStore::new(&self.data_dir).list().is_ok_and(|servers| servers.contains(saved)) {
                    return Some(CHANGED.into());
                }
                None
            }
        };
        if self.read_only && !surely_reads(service_of(app.as_ref()), def) {
            return Some(format!("Refused in read-only mode: '{}' of plugin '{label}' may do more than read.", def.name));
        }
        let answer = app?.decide(def, arguments, &self.workspace, &Caller { who: Who::Outside, only_reads: self.read_only });
        (answer.says != Says::Allow).then_some(answer.why)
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
            if let Some(reason) = self.refuses(&key, loaded, def, &tool_args) {
                return ServerToolResult::error_text(reason);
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
            "Use eva_create_visual for charts, pictures and PDFs. Use eva_plugins_list to discover shared connections even outside this folder, then eva_plugin_load and eva_plugin_call. Credentials stay in Eva.{mode}"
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
        for asset in own_skills() {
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
            if let Some(asset) = own_skills()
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
        #[cfg(feature = "full")]
        let mutating = matches!(
            name,
            "eva_runs_start" | "eva_runs_reply" | "eva_memory_remember" | "eva_spaces_save"
        );
        #[cfg(feature = "full")]
        if self.read_only && mutating {
            return Ok(ServerToolResult::error_text(format!(
                "Tool '{name}' is disabled because `eva mcp serve` is running in --read-only mode."
            )));
        }

        match name {
            #[cfg(feature = "full")]
            "eva_work_plan" => Ok(planner::plan(args)),
            #[cfg(feature = "full")]
            "eva_projects_list" => Ok(self.call_daemon("GET", "/api/local/projects", None)),
            #[cfg(feature = "full")]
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
            #[cfg(feature = "full")]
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
                    // Eva knows which agent her runs use.
                    .unwrap_or_default();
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
            #[cfg(feature = "full")]
            "eva_runs_show" => Ok(one_run::show(self, &args)),
            #[cfg(feature = "full")]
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
            #[cfg(feature = "full")]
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
            #[cfg(feature = "full")]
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
                    "connected": true,
                });
                Ok(self.call_daemon("POST", "/api/memory/patch", Some(&body)))
            }
            #[cfg(feature = "full")]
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
            eva_images::NAME if !self.read_only => Ok(eva_mcp::visuals::image_reply(&self.data_dir, &args)),
            eva_mcp::visuals::NAME => Ok(eva_mcp::visuals::reply(&args)),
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

pub(crate) fn run_mcp(action: McpAction, json: bool) -> io::Result<ExitCode> {
    match action {
        #[cfg(feature = "full")]
        McpAction::Planner { skill: false } => planner::serve(),
        #[cfg(feature = "full")]
        McpAction::Planner { skill: true } => {
            io::stdout().lock().write_all(eva_kits::brief::GUIDE.as_bytes())?;
            Ok(ExitCode::SUCCESS)
        }
        McpAction::Add(args) => add::run(args, json),
        McpAction::Remove { name } => add::remove(&name, json),
        McpAction::Serve(args) => run_mcp_serve(args),
        McpAction::Visuals { images } => visuals::serve(images),
        #[cfg(feature = "full")]
        McpAction::Browser => crate::browser_mcp::serve(),
        McpAction::Inbox { provider } => crate::vendor_mcp::inbox(&provider),
        McpAction::Github => crate::vendor_mcp::github(),
        McpAction::Notion => crate::vendor_mcp::notion(),
        McpAction::Neptune => eva_plugins::neptune::serve(),
        #[cfg(feature = "full")]
        McpAction::FirecrawlLocal => crate::vendor_mcp::firecrawl_local(),
    }
}

/// Eva's own skills for other programs.
#[cfg(feature = "full")]
fn own_skills() -> &'static [eva_kits::FreehandBatteryAsset] {
    eva_kits::all_freehand_assets()
}

/// They are about the page, the runs and the memory, so the agent alone has none.
#[cfg(not(feature = "full"))]
fn own_skills() -> &'static [eva_kits::FreehandBatteryAsset] {
    &[]
}

#[cfg(feature = "full")]
/// The tools of one account for one chat of another program, when that is asked for.
fn of_one_chat(args: &McpServeArgs) -> Option<io::Result<ExitCode>> {
    use plugins_only::Engine;
    let asked = [
        (&args.plugins_only, Engine::Omp),
        (&args.pi_plugins_only, Engine::Pi),
        (&args.codex_plugins_only, Engine::Codex),
        (&args.claude_plugins_only, Engine::Claude),
    ];
    asked.into_iter().find_map(|(id, engine)| Some(plugins_only::serve(eva_data_dir(), id.as_ref()?, args, engine)))
}

fn run_mcp_serve(args: McpServeArgs) -> io::Result<ExitCode> {
    #[cfg(feature = "full")]
    if let Some(code) = of_one_chat(&args) {
        return code;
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

fn service_of(app: Option<&App>) -> &str {
    app.map_or("", |app| &app.account.service)
}

/// The tools of a plugin, without those that are off. A server from the older list has no `app`.
fn format_federated_tools(account: &str, app: Option<&App>, defs: &BTreeMap<String, McpToolDef>) -> Value {
    let tools: Vec<Value> = defs
        .values()
        .filter(|d| app.is_none_or(|app| app.shows(d)))
        .map(|d| {
            json!({
                "name": d.name,
                "title": d.title,
                "description": d.description,
                "read_only": surely_reads(service_of(app), d),
                "input_schema": d.input_schema,
            })
        })
        .collect();
    json!({
        "account": account,
        "source": if app.is_some() { "plugin" } else { "custom_mcp" },
        "read_only": app.is_some_and(|app| app.account.read_only),
        "tools": tools,
    })
}

pub(crate) fn custom_server_to_plugin_config(srv: &CustomMcpServer) -> Result<PluginConfig, String> {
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
        timeouts: Timeouts::default(),
        limits: Limits::default(),
        hidden: Vec::new(),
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

#[cfg(feature = "full")]
fn is_safe_path_segment(s: &str) -> bool {
    !s.is_empty()
        && !s.contains('/')
        && !s.contains('\\')
        && !s.contains("..")
        && !s.chars().any(char::is_whitespace)
}

#[cfg(feature = "full")]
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
    fn image_calls_require_a_current_mcp_grant_and_a_writable_server() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().to_path_buf();
        let server = EvaMcpServer::new(dir.clone(), dir.clone(), &[], false);
        let read_only = EvaMcpServer::new(dir.clone(), dir.clone(), &[], true);
        let listed = |s: &EvaMcpServer| eva_mcp::block_on(s.list_tools()).unwrap()
            .into_iter().any(|t| t.name == eva_images::NAME);
        assert!(!listed(&server));
        let grant = eva_images::Choice {
            model: eva_images::Model::Automatic, mcp: true, ..Default::default()
        };
        let mut saved = eva_images::save(&dir, grant, None, None).unwrap();
        assert!(listed(&server));
        assert!(!listed(&read_only));
        let args = json!({"prompt":"A pear"});
        assert!(read_only.dispatch_tool(eva_images::NAME, args.clone()).is_err());
        saved.mcp = false;
        eva_images::save(&dir, saved, None, None).unwrap();
        assert!(!listed(&server));
        assert!(server.dispatch_tool(eva_images::NAME, args).unwrap().is_error);
        assert!(!dir.join("image-usage").exists());
    }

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
        #[cfg(feature = "full")]
        let expected_tools = [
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
        ];
        #[cfg(not(feature = "full"))]
        let expected_tools = [
            "eva_web_read",
            "eva_web_search",
            "eva_skills_list",
            "eva_skills_read",
            "eva_plugins_list",
            "eva_plugin_load",
            "eva_plugin_call",
        ];
        for expected in expected_tools {
            assert!(
                names.contains(&expected),
                "missing tool '{expected}' in {names:?}"
            );
        }
        assert!(names.contains(&eva_mcp::visuals::NAME));

        let skills_resp: Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(skills_resp["result"]["isError"], false);
        let skills_arr = skills_resp["result"]["structuredContent"]["skills"]
            .as_array()
            .unwrap();
        #[cfg(feature = "full")]
        assert_eq!(skills_arr.len(), 6);
        #[cfg(not(feature = "full"))]
        assert!(skills_arr.is_empty(), "{skills_arr:?}");

        // Read-only mode hides mutating tools and refuses direct calls.
        let ro_server = EvaMcpServer::new(dir.clone(), dir.clone(), &[], true);
        let ro_tools = eva_mcp::block_on(ro_server.list_tools()).unwrap();
        let ro_names: Vec<&str> = ro_tools.iter().map(|t| t.name.as_str()).collect();
        assert!(!ro_names.contains(&"eva_runs_start"));
        assert!(!ro_names.contains(&"eva_memory_remember"));
        #[cfg(feature = "full")]
        assert!(ro_names.contains(&"eva_projects_list"));
        assert!(ro_names.contains(&"eva_plugin_call"));

        #[cfg(feature = "full")]
        let refused = eva_mcp::block_on(ro_server.call_tool(
            "eva_runs_start".to_string(),
            json!({ "task": "test" }),
        ))
        .unwrap();
        #[cfg(feature = "full")]
        assert!(refused.is_error);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

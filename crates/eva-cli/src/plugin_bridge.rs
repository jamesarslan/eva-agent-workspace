//! Lazy MCP plugin bridge for `eva chat` and `eva run`.
//!
//! Selected plugins are advertised to the model as one catalogue line each and are
//! only started when the model calls `load_plugin`. Started plugin processes are
//! always shut down on exit, Drop, or Ctrl-C.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use eva_mcp::{McpClient, McpTool, McpToolDef};
use eva_plugins::{AccountView, PluginStore, ServiceReach, SystemVault};
use serde_json::{json, Value};

use crate::plugins_cmd::{find_account_any, CliProgramLookup};

/// Harness tool name for lazily connecting a plugin and reading its tool definitions.
pub(crate) const LOAD_PLUGIN_TOOL: &str = "load_plugin";

/// Harness tool name for invoking one tool on a loaded plugin.
pub(crate) const CALL_PLUGIN_TOOL: &str = "call_plugin";

#[derive(Clone, Debug)]
struct SelectedPlugin {
    account: AccountView,
    summary: String,
}

struct LoadedAccount {
    client: Arc<McpClient>,
    tools: BTreeMap<String, McpTool>,
    defs: BTreeMap<String, McpToolDef>,
}

/// Shared state for selected plugins during one `eva chat` or `eva run` command.
pub(crate) struct PluginBridge {
    data_dir: PathBuf,
    selected: Vec<SelectedPlugin>,
    /// Allowed tools per `account_id` (loaded from store + `--allow-tool` + session "always").
    allowed: Mutex<BTreeMap<String, BTreeSet<String>>>,
    /// Started MCP clients keyed by `account_id`.
    loaded: Mutex<BTreeMap<String, LoadedAccount>>,
}

/// Resolved metadata for a `call_plugin` invocation (never includes tool arguments).
#[derive(Debug, Clone)]
pub(crate) struct ResolvedPluginCall {
    pub(crate) account_id: String,
    pub(crate) account_name: String,
    pub(crate) plugin_label: String,
    pub(crate) tool_name: String,
    pub(crate) tool_title: String,
}

impl PluginBridge {
    /// Build a bridge for `--plugin <account>` / `--plugins` and `--allow-tool <account>:<tool>`.
    ///
    /// Returns `Ok(None)` when neither `--plugin` nor `--plugins` was requested.
    pub(crate) fn from_cli(
        data_dir: PathBuf,
        plugin_args: &[String],
        all_plugins: bool,
        allow_tool_args: &[String],
    ) -> Result<Option<Arc<Self>>, String> {
        if !all_plugins && plugin_args.is_empty() {
            return Ok(None);
        }

        let store = PluginStore::with_default_catalog(&data_dir, SystemVault::new())
            .map_err(|e| e.to_string())?;

        let mut selected = Vec::new();
        let mut seen_ids = BTreeSet::new();

        if all_plugins {
            let accounts = store.list_accounts(None).map_err(|e| e.to_string())?;
            for acc in accounts {
                let Some(entry) = store.catalog().get(&acc.service) else {
                    continue;
                };
                if matches!(entry.reach(acc.read_only), ServiceReach::NotAToolServer) {
                    continue;
                }
                if seen_ids.insert(acc.id.clone()) {
                    selected.push(SelectedPlugin {
                        summary: entry.summary.clone(),
                        account: acc,
                    });
                }
            }
        }

        for raw in plugin_args {
            let acc = find_account_any(&store, raw)?;
            let Some(entry) = store.catalog().get(&acc.service) else {
                return Err(format!(
                    "Plugin '{}' refers to unknown service '{}'.",
                    acc.name, acc.service
                ));
            };
            if matches!(entry.reach(acc.read_only), ServiceReach::NotAToolServer) {
                return Err(format!(
                    "{} is not a tool server and cannot be used as a plugin.",
                    entry.label
                ));
            }
            if seen_ids.insert(acc.id.clone()) {
                selected.push(SelectedPlugin {
                    summary: entry.summary.clone(),
                    account: acc,
                });
            }
        }

        let mut allowed_map: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for item in &selected {
            let set: BTreeSet<String> = item.account.allowed_tools.iter().cloned().collect();
            allowed_map.insert(item.account.id.clone(), set);
        }

        for raw in allow_tool_args {
            let (account_ref, tool_name) = parse_allow_tool_arg(raw)?;
            let acc = find_account_any(&store, &account_ref)?;
            allowed_map
                .entry(acc.id)
                .or_default()
                .insert(tool_name);
        }

        Ok(Some(Arc::new(Self {
            data_dir,
            selected,
            allowed: Mutex::new(allowed_map),
            loaded: Mutex::new(BTreeMap::new()),
        })))
    }

    /// Format the model-facing system prompt section: one catalogue line per selected plugin.
    pub(crate) fn catalogue_prompt_section(&self) -> Option<String> {
        if self.selected.is_empty() {
            return None;
        }
        let mut lines = Vec::with_capacity(self.selected.len() + 2);
        lines.push(
            "Available plugins (none are started yet; call `load_plugin` with a plugin name to load its tools, then `call_plugin` to run one):"
                .to_string(),
        );
        for item in &self.selected {
            let summary = item.summary.trim();
            if summary.is_empty() {
                lines.push(format!(
                    "- {} ({})",
                    item.account.name, item.account.service_label
                ));
            } else {
                lines.push(format!(
                    "- {} ({}): {}",
                    item.account.name, item.account.service_label, summary
                ));
            }
        }
        Some(lines.join("\n"))
    }

    /// Build the two harness tools (`load_plugin` and `call_plugin`) backed by this bridge.
    pub(crate) fn harness_tools(self: &Arc<Self>) -> Vec<Box<dyn Tool>> {
        vec![
            Box::new(LoadPluginTool {
                bridge: Arc::clone(self),
            }),
            Box::new(CallPluginTool {
                bridge: Arc::clone(self),
            }),
        ]
    }

    fn find_selected(&self, query: &str) -> Result<&SelectedPlugin, String> {
        let needle = query.trim();
        if needle.is_empty() {
            return Err("Plugin name cannot be empty.".to_string());
        }
        if let Some(exact) = self
            .selected
            .iter()
            .find(|p| p.account.id == needle || p.account.name.eq_ignore_ascii_case(needle))
        {
            return Ok(exact);
        }
        let matches: Vec<&SelectedPlugin> = self
            .selected
            .iter()
            .filter(|p| {
                p.account.label.eq_ignore_ascii_case(needle)
                    || p.account.service.eq_ignore_ascii_case(needle)
                    || p.account.service_label.eq_ignore_ascii_case(needle)
            })
            .collect();
        match matches.len() {
            0 => Err(format!("Plugin '{needle}' is not enabled for this run.")),
            1 => Ok(matches[0]),
            _ => {
                let names: Vec<&str> = matches.iter().map(|p| p.account.name.as_str()).collect();
                Err(format!(
                    "More than one enabled plugin matches '{needle}': {}.",
                    names.join(", ")
                ))
            }
        }
    }

    /// Resolve display metadata for a `call_plugin` request (without inspecting tool arguments).
    pub(crate) fn resolve_call(&self, args: &Value) -> Option<ResolvedPluginCall> {
        let plugin_query = args.get("plugin").and_then(Value::as_str)?;
        let tool_name = args.get("tool").and_then(Value::as_str)?;
        let selected = self.find_selected(plugin_query).ok()?;
        let tool_title = self
            .loaded
            .lock()
            .ok()
            .and_then(|map| {
                map.get(&selected.account.id)
                    .and_then(|acc| acc.defs.get(tool_name))
                    .and_then(|def| {
                        def.title
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    })
            })
            .unwrap_or_else(|| tool_name.to_string());

        Some(ResolvedPluginCall {
            account_id: selected.account.id.clone(),
            account_name: selected.account.name.clone(),
            plugin_label: selected.account.service_label.clone(),
            tool_name: tool_name.to_string(),
            tool_title,
        })
    }

    /// Return `true` when `tool_name` on `account_id` may run without asking.
    pub(crate) fn is_tool_allowed(&self, account_id: &str, tool_name: &str) -> bool {
        self.allowed
            .lock()
            .ok()
            .is_some_and(|map| map.get(account_id).is_some_and(|set| set.contains(tool_name)))
    }

    /// Persist "always allow" for `(account_id, tool_name)` in `integrations.json` and in memory.
    pub(crate) fn allow_tool_always(&self, account_id: &str, tool_name: &str) -> Result<(), String> {
        if let Ok(mut map) = self.allowed.lock() {
            map.entry(account_id.to_string())
                .or_default()
                .insert(tool_name.to_string());
        }
        let store = PluginStore::with_default_catalog(&self.data_dir, SystemVault::new())
            .map_err(|e| e.to_string())?;
        store
            .allow_tool(account_id, tool_name)
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Connect to a selected plugin on demand (or reuse the existing connection) and return
    /// a compact JSON description of its tools for the model.
    fn ensure_loaded(&self, plugin_query: &str) -> Result<(String, Value), String> {
        let selected = self.find_selected(plugin_query)?;
        let account_id = selected.account.id.clone();
        let plugin_label = selected.account.service_label.clone();

        {
            let guard = self
                .loaded
                .lock()
                .map_err(|_| "Plugin state lock poisoned.".to_string())?;
            if let Some(existing) = guard.get(&account_id) {
                return Ok((
                    plugin_label,
                    format_loaded_tools_json(&selected.account.name, &existing.defs),
                ));
            }
        }

        let store = PluginStore::with_default_catalog(&self.data_dir, SystemVault::new())
            .map_err(|e| e.to_string())?;
        let config = store
            .mcp_config(&account_id, &CliProgramLookup)
            .map_err(|e| e.to_string())?;

        let client = Arc::new(McpClient::connect(&config).map_err(|err| {
            format!(
                "Could not start plugin '{}' ({}): {err}",
                selected.account.name, selected.account.service_label
            )
        })?);

        let defs_vec = match client.list_tools() {
            Ok(d) => d,
            Err(err) => {
                let _ = client.shutdown();
                return Err(format!(
                    "Could not list tools for plugin '{}' ({}): {err}",
                    selected.account.name, selected.account.service_label
                ));
            }
        };

        let mut tools = BTreeMap::new();
        let mut defs = BTreeMap::new();
        for def in defs_vec {
            let name = def.name.clone();
            if let Ok(tool) = McpTool::from_def(Arc::clone(&client), def.clone(), &config) {
                tools.insert(name.clone(), tool);
                defs.insert(name, def);
            }
        }

        let response = format_loaded_tools_json(&selected.account.name, &defs);
        let mut guard = self
            .loaded
            .lock()
            .map_err(|_| "Plugin state lock poisoned.".to_string())?;
        guard.insert(
            account_id,
            LoadedAccount {
                client,
                tools,
                defs,
            },
        );
        Ok((plugin_label, response))
    }

    fn execute_tool(
        &self,
        plugin_query: &str,
        tool_name: &str,
        tool_args: Value,
        ctx: &ToolContext<'_>,
    ) -> ToolOutput {
        let selected = match self.find_selected(plugin_query) {
            Ok(s) => s,
            Err(msg) => return ToolOutput::err(msg),
        };
        let plugin_label = selected.account.service_label.clone();

        let guard = match self.loaded.lock() {
            Ok(g) => g,
            Err(_) => return ToolOutput::err("Plugin state lock poisoned."),
        };
        let Some(loaded) = guard.get(&selected.account.id) else {
            return ToolOutput::err(format!(
                "Plugin '{}' is not loaded yet. Call `load_plugin` first.",
                selected.account.name
            ));
        };
        let Some(tool) = loaded.tools.get(tool_name) else {
            return ToolOutput::err(format!(
                "Plugin '{}' does not have a tool named '{tool_name}'.",
                selected.account.name
            ));
        };
        let tool_title = loaded
            .defs
            .get(tool_name)
            .and_then(|d| d.title.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(tool_name)
            .to_string();

        let mut output = tool.run(tool_args, ctx);
        output.summary = format!("{plugin_label}: {tool_title}");
        output
    }

    /// Cleanly shut down every started plugin process or HTTP session.
    pub(crate) fn shutdown_all(&self) {
        if let Ok(mut guard) = self.loaded.lock() {
            let drained: Vec<LoadedAccount> = std::mem::take(&mut *guard).into_values().collect();
            for acc in drained {
                let _ = acc.client.shutdown();
            }
        }
    }
}

impl Drop for PluginBridge {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}

fn format_loaded_tools_json(plugin_name: &str, defs: &BTreeMap<String, McpToolDef>) -> Value {
    let tools: Vec<Value> = defs
        .values()
        .map(|d| {
            json!({
                "name": d.name,
                "title": d.title,
                "description": d.description,
                "input_schema": d.input_schema,
            })
        })
        .collect();
    json!({
        "plugin": plugin_name,
        "tools": tools,
    })
}

pub(crate) fn parse_allow_tool_arg(raw: &str) -> Result<(String, String), String> {
    let Some((account, tool)) = raw.split_once(':') else {
        return Err(format!(
            "Invalid --allow-tool value '{raw}'. Use <account>:<tool>."
        ));
    };
    let account = account.trim();
    let tool = tool.trim();
    if account.is_empty() || tool.is_empty() {
        return Err(format!(
            "Invalid --allow-tool value '{raw}'. Use <account>:<tool>."
        ));
    }
    Ok((account.to_string(), tool.to_string()))
}

struct LoadPluginTool {
    bridge: Arc<PluginBridge>,
}

impl Tool for LoadPluginTool {
    fn name(&self) -> &str {
        LOAD_PLUGIN_TOOL
    }

    fn description(&self) -> &str {
        "Start a listed plugin on demand and return the tools it provides."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "plugin": {
                    "type": "string",
                    "description": "Plugin account name from the available plugins list."
                }
            },
            "required": ["plugin"]
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        let label = args
            .get("plugin")
            .and_then(Value::as_str)
            .and_then(|q| self.bridge.find_selected(q).ok())
            .map(|s| s.account.service_label.as_str())
            .unwrap_or("plugin");
        format!("{label}: Load tools")
    }

    fn run(&self, args: Value, _ctx: &ToolContext<'_>) -> ToolOutput {
        let Some(plugin) = args.get("plugin").and_then(Value::as_str) else {
            return ToolOutput::err("Missing required string argument 'plugin'.");
        };
        match self.bridge.ensure_loaded(plugin) {
            Ok((label, payload)) => {
                let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
                ToolOutput::ok(text, format!("{label}: Load tools"))
            }
            Err(msg) => ToolOutput::err(msg),
        }
    }
}

struct CallPluginTool {
    bridge: Arc<PluginBridge>,
}

impl Tool for CallPluginTool {
    fn name(&self) -> &str {
        CALL_PLUGIN_TOOL
    }

    fn description(&self) -> &str {
        "Run a tool from a plugin that has been loaded with load_plugin."
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "plugin": {
                    "type": "string",
                    "description": "Plugin account name."
                },
                "tool": {
                    "type": "string",
                    "description": "Tool name returned by load_plugin."
                },
                "arguments": {
                    "type": "object",
                    "description": "JSON arguments for the plugin tool."
                }
            },
            "required": ["plugin", "tool"]
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Command
    }

    fn summarize(&self, args: &Value) -> String {
        if let Some(resolved) = self.bridge.resolve_call(args) {
            return format!("{}: {}", resolved.plugin_label, resolved.tool_title);
        }
        let tool = args
            .get("tool")
            .and_then(Value::as_str)
            .unwrap_or("tool");
        format!("Plugin: {tool}")
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let Some(plugin) = args.get("plugin").and_then(Value::as_str) else {
            return ToolOutput::err("Missing required string argument 'plugin'.");
        };
        let Some(tool) = args.get("tool").and_then(Value::as_str) else {
            return ToolOutput::err("Missing required string argument 'tool'.");
        };
        let tool_args = args
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        self.bridge.execute_tool(plugin, tool, tool_args, ctx)
    }
}

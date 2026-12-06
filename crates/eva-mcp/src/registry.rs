//! Cheap plugin catalogue lines and on-demand plugin loading for `eva-harness`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use eva_harness::Tool;

use crate::client::McpClient;
use crate::config::PluginConfig;
use crate::error::McpError;
use crate::tool::McpTool;

/// Format one cheap catalogue line for a configured plugin without connecting to it.
///
/// Format: `<id>: <one-sentence summary> (<N> tools)` (or `(tools loaded on demand)` when unknown).
pub fn catalogue_line(config: &PluginConfig) -> String {
    let summary = single_line_summary(&config.summary);
    let count_note = match config.known_tool_count {
        Some(1) => "1 tool".to_string(),
        Some(n) => format!("{n} tools"),
        None => "tools loaded on demand".to_string(),
    };
    if summary.is_empty() {
        format!("{}: ({count_note})", config.id)
    } else {
        format!("{}: {summary} ({count_note})", config.id)
    }
}

/// Format catalogue lines for a slice of configured plugins.
pub fn catalogue_lines(configs: &[PluginConfig]) -> Vec<String> {
    configs.iter().map(catalogue_line).collect()
}

/// Result of connecting to one MCP plugin and adapting its tools for the harness.
pub struct LoadedPlugin {
    /// Plugin identifier.
    pub id: String,
    /// Connected MCP client shared by all adapted tools.
    pub client: Arc<McpClient>,
    /// Harness tools ready to register with `Harness::register_tool` or `Harness::register_listed_tool`.
    pub tools: Vec<Box<dyn Tool>>,
    /// Plain reasons for any individual tools skipped (for example, an oversized input schema).
    pub skipped_tools: Vec<String>,
}

/// Connect to one plugin on demand, list its tools, and adapt them for the harness.
pub fn load_plugin(config: &PluginConfig) -> Result<LoadedPlugin, McpError> {
    let client = Arc::new(McpClient::connect(config)?);
    let defs = match client.list_tools() {
        Ok(defs) => defs,
        Err(err) => {
            let _ = client.shutdown();
            return Err(err);
        }
    };

    let mut tools: Vec<Box<dyn Tool>> = Vec::with_capacity(defs.len());
    let mut skipped_tools = Vec::new();
    for def in defs {
        match McpTool::from_def(Arc::clone(&client), def, config) {
            Ok(tool) => tools.push(Box::new(tool)),
            Err(err @ McpError::SchemaTooLarge { .. }) => {
                skipped_tools.push(err.to_string());
            }
            Err(err) => {
                let _ = client.shutdown();
                return Err(err);
            }
        }
    }

    Ok(LoadedPlugin {
        id: config.id.clone(),
        client,
        tools,
        skipped_tools,
    })
}

/// Holds configured plugins without starting any of them until requested on demand.
pub struct McpRegistry {
    configs: BTreeMap<String, PluginConfig>,
    clients: Mutex<BTreeMap<String, Arc<McpClient>>>,
}

impl McpRegistry {
    /// Create a registry from plugin configurations. No server is started here.
    pub fn new(configs: Vec<PluginConfig>) -> Self {
        let mut map = BTreeMap::new();
        for cfg in configs {
            map.insert(cfg.id.clone(), cfg);
        }
        Self {
            configs: map,
            clients: Mutex::new(BTreeMap::new()),
        }
    }

    /// Return cheap one-line summaries for every configured plugin without connecting.
    pub fn catalogue(&self) -> Vec<String> {
        self.configs.values().map(catalogue_line).collect()
    }

    /// Look up a configured plugin by identifier.
    pub fn get_config(&self, plugin_id: &str) -> Option<&PluginConfig> {
        self.configs.get(plugin_id)
    }

    /// Connect to one plugin by identifier and return its harness tools.
    ///
    /// If the plugin fails to start, returns a plain `McpError` without affecting other plugins.
    pub fn load_plugin(&self, plugin_id: &str) -> Result<LoadedPlugin, McpError> {
        let config = self
            .configs
            .get(plugin_id)
            .ok_or_else(|| McpError::PluginNotFound(plugin_id.to_string()))?;

        let loaded = load_plugin(config)?;
        if let Ok(mut guard) = self.clients.lock() {
            if let Some(old) = guard.insert(plugin_id.to_string(), Arc::clone(&loaded.client)) {
                let _ = old.shutdown();
            }
        }
        Ok(loaded)
    }

    /// Connect to one plugin and return `(tools, error_or_warning)` so a failed plugin never breaks a turn.
    pub fn try_load_plugin_tools(&self, plugin_id: &str) -> (Vec<Box<dyn Tool>>, Option<String>) {
        match self.load_plugin(plugin_id) {
            Ok(loaded) => {
                let note = if loaded.skipped_tools.is_empty() {
                    None
                } else {
                    Some(loaded.skipped_tools.join("; "))
                };
                (loaded.tools, note)
            }
            Err(err) => (
                Vec::new(),
                Some(format!("Could not start plugin '{plugin_id}': {err}")),
            ),
        }
    }

    /// Shut down every connected plugin client.
    pub fn shutdown_all(&self) {
        let clients: Vec<Arc<McpClient>> = match self.clients.lock() {
            Ok(guard) => guard.values().cloned().collect::<Vec<_>>(),
            Err(_) => Vec::new(),
        };
        if let Ok(mut guard) = self.clients.lock() {
            guard.clear();
        }
        for client in clients {
            let _ = client.shutdown();
        }
    }
}

impl Drop for McpRegistry {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}

fn single_line_summary(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Limits, Timeouts, TransportConfig};

    fn sample_config(id: &str, summary: &str, count: Option<usize>) -> PluginConfig {
        PluginConfig {
            id: id.to_string(),
            summary: summary.to_string(),
            known_tool_count: count,
            transport: TransportConfig::Http {
                url: "http://127.0.0.1:9999/mcp".to_string(),
                headers: BTreeMap::new(),
                secret_headers: BTreeMap::new(),
            },
            allowed_without_asking: Vec::new(),
            timeouts: Timeouts::default(),
            limits: Limits::default(),
        }
    }

    #[test]
    fn catalogue_line_formats_counts_cleanly() {
        let one = sample_config("notes", "Read and search personal notes.", Some(1));
        assert_eq!(
            catalogue_line(&one),
            "notes: Read and search personal notes. (1 tool)"
        );

        let many = sample_config("calendar", "Manage\nevents.", Some(4));
        assert_eq!(catalogue_line(&many), "calendar: Manage events. (4 tools)");

        let unknown = sample_config("docs", "Search project docs.", None);
        assert_eq!(
            catalogue_line(&unknown),
            "docs: Search project docs. (tools loaded on demand)"
        );
    }

    #[test]
    fn registry_try_load_reports_plain_reason_for_missing_plugin() {
        let reg = McpRegistry::new(Vec::new());
        let (tools, err) = reg.try_load_plugin_tools("missing");
        assert!(tools.is_empty());
        let msg = err.expect("plain error");
        assert!(msg.contains("missing"));
        assert!(msg.contains("Could not start plugin"));
    }
}

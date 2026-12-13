//! Plain configuration types, secret redaction, URL safety, and minimal subprocess env.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use url::{Host, Url};

use crate::error::McpError;

/// A secret value supplied by the caller for an environment variable or HTTP header.
///
/// `Debug` prints `[redacted]`, and `Display` / `Serialize` are intentionally omitted
/// so secret values are never accidentally logged or serialized.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretValue(String);

impl SecretValue {
    /// Wrap a caller-provided secret string.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Explicitly access the secret value (e.g. when populating a private subprocess pipe or header).
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Per-operation timeouts for an MCP server connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Timeouts {
    /// Maximum wait for the `initialize` handshake.
    pub initialize: Duration,
    /// Maximum wait for each `tools/list` page.
    pub list_tools: Duration,
    /// Maximum wait for a single `tools/call` invocation.
    pub call_tool: Duration,
    /// Maximum wait for graceful subprocess exit or HTTP `DELETE` before forcing close.
    pub shutdown: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Self {
            initialize: Duration::from_secs(15),
            list_tools: Duration::from_secs(15),
            call_tool: Duration::from_secs(60),
            shutdown: Duration::from_secs(3),
        }
    }
}

/// Size and paging limits applied to tool metadata and server output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Maximum character length for a tool description before truncation with a note.
    pub max_description_chars: usize,
    /// Maximum serialized byte size for a tool's `inputSchema` before refusing the tool.
    pub max_schema_bytes: usize,
    /// Maximum number of pages fetched during `tools/list`.
    pub max_list_pages: usize,
    /// Maximum number of bytes retained from a subprocess's `stderr` log.
    pub max_stderr_bytes: usize,
    /// Maximum number of bytes read from a single HTTP response body.
    pub max_response_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_description_chars: 2048,
            max_schema_bytes: 32 * 1024,
            max_list_pages: 64,
            max_stderr_bytes: 64 * 1024,
            max_response_bytes: 4 * 1024 * 1024,
        }
    }
}

/// How to reach an MCP plugin server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportConfig {
    /// Local subprocess speaking newline-delimited JSON-RPC over `stdin`/`stdout`.
    Stdio {
        /// Executable name or path.
        command: String,
        /// Arguments passed to the command.
        args: Vec<String>,
        /// Non-secret environment variables passed to the subprocess.
        env: BTreeMap<String, String>,
        /// Secret environment variables passed to the subprocess (never logged).
        secret_env: BTreeMap<String, SecretValue>,
    },
    /// Remote or loopback Streamable HTTP endpoint.
    Http {
        /// Endpoint URL. Must use `https` unless the host is loopback.
        url: String,
        /// Non-secret HTTP headers sent on every request.
        headers: BTreeMap<String, String>,
        /// Secret HTTP headers sent on every request (never logged).
        secret_headers: BTreeMap<String, SecretValue>,
    },
}

/// Plain configuration for one MCP plugin server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginConfig {
    /// Short unique identifier used to prefix tool names (`<id>__<tool_name>`).
    pub id: String,
    /// One-sentence description shown in the cheap plugin catalogue.
    pub summary: String,
    /// Optional known tool count shown in the catalogue before connecting.
    pub known_tool_count: Option<usize>,
    /// Transport settings for connecting to the plugin server.
    pub transport: TransportConfig,
    /// Tool names (raw server name or `<id>__<tool_name>`) allowed without user approval.
    pub allowed_without_asking: Vec<String>,
    /// Per-step timeouts.
    pub timeouts: Timeouts,
    /// Size and paging limits.
    pub limits: Limits,
}

impl PluginConfig {
    /// Validate identifier and transport settings before connecting.
    pub fn validate(&self) -> Result<(), McpError> {
        validate_plugin_id(&self.id)?;
        match &self.transport {
            TransportConfig::Stdio { command, .. } => {
                if command.trim().is_empty() {
                    return Err(McpError::InvalidConfig(format!(
                        "plugin '{}' has an empty stdio command",
                        self.id
                    )));
                }
            }
            TransportConfig::Http { url, .. } => {
                validate_http_url(url)?;
            }
        }
        Ok(())
    }

    /// Return `true` if `tool_name` is listed as allowed without asking.
    ///
    /// Matches either the raw server tool name (e.g. `search`) or the prefixed harness name
    /// (e.g. `demo__search`).
    pub fn is_allowed_without_asking(&self, tool_name: &str) -> bool {
        let prefixed = prefixed_tool_name(&self.id, tool_name);
        self.allowed_without_asking
            .iter()
            .any(|entry| entry == tool_name || entry == &prefixed)
    }

    /// Collect all non-empty secret values configured for this plugin (for log/error scrubbing).
    pub(crate) fn secrets(&self) -> Vec<String> {
        let mut out = Vec::new();
        match &self.transport {
            TransportConfig::Stdio { secret_env, .. } => {
                for v in secret_env.values() {
                    if !v.expose().is_empty() {
                        out.push(v.expose().to_string());
                    }
                }
            }
            TransportConfig::Http { secret_headers, .. } => {
                for v in secret_headers.values() {
                    if !v.expose().is_empty() {
                        out.push(v.expose().to_string());
                    }
                }
            }
        }
        out
    }
}

/// Format the harness tool name for a plugin tool: `<plugin_id>__<tool_name>`.
pub fn prefixed_tool_name(plugin_id: &str, tool_name: &str) -> String {
    format!("{plugin_id}__{tool_name}")
}

/// Validate a plugin identifier (non-empty ASCII letters, digits, `-`, or `_`).
pub fn validate_plugin_id(id: &str) -> Result<(), McpError> {
    if id.is_empty() {
        return Err(McpError::InvalidConfig(
            "plugin id must not be empty".to_string(),
        ));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(McpError::InvalidConfig(format!(
            "plugin id '{id}' may contain only ASCII letters, digits, '-' and '_'"
        )));
    }
    Ok(())
}

/// Validate an HTTP plugin URL: `https` is always allowed; `http` is allowed only on loopback.
pub fn validate_http_url(raw: &str) -> Result<Url, McpError> {
    let parsed = Url::parse(raw).map_err(|e| McpError::InsecureUrl(format!("invalid URL: {e}")))?;
    match parsed.scheme() {
        "https" => {
            if parsed.host().is_none() {
                return Err(McpError::InsecureUrl(
                    "URL must include a host".to_string(),
                ));
            }
            Ok(parsed)
        }
        "http" => {
            let is_loopback = match parsed.host() {
                Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
                Some(Host::Ipv4(addr)) => addr.is_loopback(),
                Some(Host::Ipv6(addr)) => addr.is_loopback(),
                None => false,
            };
            if is_loopback {
                Ok(parsed)
            } else {
                Err(McpError::InsecureUrl(format!(
                    "plain http is only allowed for loopback hosts, not '{}'",
                    parsed.host_str().unwrap_or("")
                )))
            }
        }
        other => Err(McpError::InsecureUrl(format!(
            "unsupported URL scheme '{other}'; use https (or http on loopback)"
        ))),
    }
}

/// Minimal base environment variables inherited by a stdio plugin subprocess.
const BASE_ENV_KEYS: &[&str] = &[
    "PATH",
    "HOME",
    "USERPROFILE",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TERM",
];

// Windows runtimes need the system directory, executable lookup and writable
// per-user cache and temp folders. Keep other host settings out of the child.
const WINDOWS_ENV_KEYS: &[&str] = &[
    "SYSTEMROOT",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "COMSPEC",
    "PATHEXT",
    "LOCALAPPDATA",
    "APPDATA",
    "TEMP",
    "TMP",
];

fn subprocess_base_env(
    windows: bool,
    lookup: impl Fn(&str) -> Option<String>,
) -> BTreeMap<String, String> {
    let extra = if windows { WINDOWS_ENV_KEYS } else { &[] };
    BASE_ENV_KEYS
        .iter()
        .chain(extra)
        .filter_map(|&key| lookup(key).map(|value| (key.to_string(), value)))
        .collect()
}

/// Build the exact environment passed to a stdio plugin subprocess.
///
/// Starts from an empty environment, copies only the minimal base variables that exist
/// in the current process, then overlays configured `env` and `secret_env`.
pub(crate) fn build_subprocess_env(
    env: &BTreeMap<String, String>,
    secret_env: &BTreeMap<String, SecretValue>,
) -> BTreeMap<String, String> {
    let mut result = subprocess_base_env(cfg!(windows), |key| std::env::var(key).ok());
    for (k, v) in env {
        result.insert(k.clone(), v.clone());
    }
    for (k, v) in secret_env {
        result.insert(k.clone(), v.expose().to_string());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdio_passes_only_the_windows_runtime_paths_on_windows() {
        let lookup = |key: &str| Some(format!("mock-{key}"));
        let windows = subprocess_base_env(true, lookup);
        let unix = subprocess_base_env(false, lookup);
        for key in [
            "SYSTEMROOT",
            "PROGRAMFILES",
            "PROGRAMFILES(X86)",
            "COMSPEC",
            "PATHEXT",
            "LOCALAPPDATA",
            "APPDATA",
            "TEMP",
            "TMP",
        ] {
            assert_eq!(windows[key], format!("mock-{key}"));
            assert!(!unix.contains_key(key));
        }
        for env in [&windows, &unix] {
            assert_eq!(env["PATH"], "mock-PATH");
            assert!(!env.contains_key("EVA_TOKEN"));
            assert!(!env.contains_key("PYTHONPATH"));
            assert!(!env.contains_key("UV_INDEX_URL"));
        }
    }

    #[test]
    fn secret_value_debug_is_redacted() {
        let secret = SecretValue::new("demo-secret-value-42");
        let debug = format!("{secret:?}");
        assert_eq!(debug, "[redacted]");
        assert!(!debug.contains("demo-secret-value-42"));
    }

    #[test]
    fn http_url_allows_https_and_loopback_only() {
        assert!(validate_http_url("https://example.com/mcp").is_ok());
        assert!(validate_http_url("http://127.0.0.1:8080/mcp").is_ok());
        assert!(validate_http_url("http://localhost:8080/mcp").is_ok());
        assert!(validate_http_url("http://[::1]:8080/mcp").is_ok());

        assert!(matches!(
            validate_http_url("http://example.com/mcp"),
            Err(McpError::InsecureUrl(_))
        ));
        assert!(matches!(
            validate_http_url("http://192.0.2.10:8080/mcp"),
            Err(McpError::InsecureUrl(_))
        ));
        assert!(matches!(
            validate_http_url("ftp://example.com/mcp"),
            Err(McpError::InsecureUrl(_))
        ));
    }

    #[test]
    fn plugin_id_validation() {
        assert!(validate_plugin_id("demo_plugin-1").is_ok());
        assert!(validate_plugin_id("").is_err());
        assert!(validate_plugin_id("bad id").is_err());
        assert!(validate_plugin_id("bad/id").is_err());
    }

    #[test]
    fn allowed_without_asking_matches_raw_or_prefixed() {
        let cfg = PluginConfig {
            id: "demo".to_string(),
            summary: "Demo plugin".to_string(),
            known_tool_count: Some(2),
            transport: TransportConfig::Http {
                url: "http://127.0.0.1:9000/mcp".to_string(),
                headers: BTreeMap::new(),
                secret_headers: BTreeMap::new(),
            },
            allowed_without_asking: vec!["read_item".to_string(), "demo__list_items".to_string()],
            timeouts: Timeouts::default(),
            limits: Limits::default(),
        };
        assert!(cfg.is_allowed_without_asking("read_item"));
        assert!(cfg.is_allowed_without_asking("list_items"));
        assert!(!cfg.is_allowed_without_asking("delete_item"));
    }
}

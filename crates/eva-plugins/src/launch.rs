//! Launch delivery planning: MCP server entries, Codex overrides, and redacted child-process secrets.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::catalog::{
    bearer_slot, clean_text, expand_local_path, is_native_script, placeholder_slot, FieldKind,
    FieldSpec, Harness, ServerTemplate, ServiceEntry, Transport,
};
use crate::own_services;
use crate::store::{canonical_dir, find_account, missing_slots, on_project, AccountRecord, PluginStore};
use crate::vault::Vault;
use crate::Error;

const RESERVED_ENV: &[&str] = &[
    "WORKBENCH_SESSION_KEY",
    "WORKBENCH_API_KEY",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "FREEHAND_HOME",
    "PI_CODING_AGENT_DIR",
    "PATH",
    "HOME",
    "USERPROFILE",
];

// ---------------------------------------------------------------------------
// Secret-holding types (NOT Serialize, NOT Display, redacted Debug)
// ---------------------------------------------------------------------------

/// A single secret string that never reveals its contents in `Debug` output
/// and intentionally does not implement `Serialize`, `Deserialize`, or `Display`.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    /// Wrap a secret value.
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Explicitly access the secret value (e.g. when populating a child process environment).
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Byte length of the underlying secret.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// True if empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

/// Child-process environment variables carrying secret values.
///
/// Intentionally does not implement `Serialize`, `Deserialize`, or `Display`,
/// and its `Debug` implementation redacts every value.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct LaunchSecrets(BTreeMap<String, SecretString>);

impl LaunchSecrets {
    /// Create an empty secret environment map.
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Insert a variable name and secret value.
    pub fn insert(&mut self, key: String, value: SecretString) {
        self.0.insert(key, value);
    }

    /// Look up one secret by environment variable name.
    pub fn get(&self, key: &str) -> Option<&SecretString> {
        self.0.get(key)
    }

    /// Number of secret environment variables.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// True if no secret environment variables are present.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Iterate over variable names (not secret).
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Iterate over `(var_name, &SecretString)` pairs.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &SecretString)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Merge another [`LaunchSecrets`] into this one (later entries overwrite earlier ones).
    pub fn extend_from(&mut self, other: LaunchSecrets) {
        self.0.extend(other.0);
    }
}

impl fmt::Debug for LaunchSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut map = f.debug_map();
        for key in self.0.keys() {
            map.entry(key, &"[redacted]");
        }
        map.finish()
    }
}

// ---------------------------------------------------------------------------
// Serializable server & planning types (NEVER contain secret values)
// ---------------------------------------------------------------------------

/// Neutral MCP server specification; secrets appear only as environment variable names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerSpec {
    pub name: String,
    pub origin: String,
    pub transport: Transport,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: String,
    pub env: BTreeMap<String, String>,
    pub env_from: Vec<String>,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub header_env: BTreeMap<String, String>,
    pub bearer_env: String,
    pub enabled: bool,
    pub env_ref: BTreeMap<String, String>,
    pub account: String,
    pub service: String,
    pub read_only: bool,
    /// Map of `AW_I_<ACCOUNT>_<SLOT>` -> `slot` needed from the vault at launch.
    pub needs: BTreeMap<String, String>,
}

/// Delivery status of one account for a launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RowStatus {
    Sent,
    Off,
    Skipped,
}

/// One launch-review row (contains no secret values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchRow {
    pub server: ServerSpec,
    pub status: RowStatus,
    pub reason: String,
    pub blanket: bool,
}

/// One skipped server entry with its plain-language reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedServer {
    pub name: String,
    pub reason: String,
}

/// JSON MCP config dialect for Claude Code, OMP, Pi, or FreeHand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpDialect {
    Claude,
    Omp,
    Pi,
    FreehandAcp,
    FreehandConfig,
}

/// One `{ "name": ..., "value": ... }` pair used in FreeHand ACP `env` and `headers` lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreehandNameValue {
    pub name: String,
    pub value: String,
}

/// One MCP server entry formatted for FreeHand ACP `session/new` / `session/load` `mcpServers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum FreehandAcpServer {
    Stdio {
        name: String,
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: Vec<FreehandNameValue>,
    },
    Http {
        name: String,
        url: String,
        #[serde(default)]
        headers: Vec<FreehandNameValue>,
    },
}

/// One MCP server entry formatted for `mcpServers` JSON (`claude`, `omp`, `pi`).
/// Secrets appear only as `${VAR}` references.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerEntry {
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub transport: Option<Transport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
}

/// Complete launch plan for one harness and project folder.
///
/// Intentionally does not implement `Serialize` because `env` holds child-process secrets.
/// Its `Debug` output redacts all secret values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    pub harness: Harness,
    pub servers: Vec<String>,
    /// `mcpServers` / `mcp_servers` entries for Claude Code, OMP, Pi, and FreeHand (empty for Codex/Hermes/opencode).
    pub mcp_servers: BTreeMap<String, McpServerEntry>,
    /// Extra CLI arguments (Codex `-c mcp_servers.<name>.<key>=<toml>` overrides).
    pub argv: Vec<String>,
    /// Child-process environment variables carrying secret values.
    pub env: LaunchSecrets,
    /// Accounts skipped for this launch with reasons.
    pub skipped: Vec<SkippedServer>,
    /// Full review rows (`sent`, `off`, `skipped`).
    pub rows: Vec<LaunchRow>,
}

impl LaunchPlan {
    /// Render sent servers as FreeHand ACP `mcpServers` entries using `${VAR}` placeholders
    /// (contains no raw secret values).
    pub fn freehand_acp_servers(&self) -> Vec<FreehandAcpServer> {
        let sent: Vec<ServerSpec> = self
            .rows
            .iter()
            .filter(|r| r.status == RowStatus::Sent)
            .map(|r| r.server.clone())
            .collect();
        render_freehand_acp(&sent).0
    }

    /// Render sent servers as FreeHand ACP `mcpServers` entries with secret placeholders
    /// resolved from `self.env` for private in-memory ACP stdio piping (never write to disk or logs).
    pub fn freehand_acp_servers_resolved(&self) -> Vec<FreehandAcpServer> {
        let sent: Vec<ServerSpec> = self
            .rows
            .iter()
            .filter(|r| r.status == RowStatus::Sent)
            .map(|r| r.server.clone())
            .collect();
        render_freehand_acp_resolved(&sent, &self.env).0
    }

    /// Render sent servers as a FreeHand `config.json` fragment (`{ "mcp_servers": { ... } }`)
    /// using `${VAR}` placeholders (contains no raw secret values).
    pub fn freehand_config_json(&self) -> serde_json::Value {
        serde_json::json!({ "mcp_servers": self.mcp_servers })
    }
}

/// Environment variable name referencing one account secret slot: `AW_I_<ID>_<SLOT>`.
pub fn secret_env_var(account_id: &str, slot: &str) -> String {
    format!("AW_I_{}_{}", account_id.to_uppercase(), slot.to_uppercase())
}

// ---------------------------------------------------------------------------
// Neutral server builder & JSON/Codex renderers
// ---------------------------------------------------------------------------

fn build_server_spec(
    record: &AccountRecord,
    entry: &ServiceEntry,
    native_root: Option<&Path>,
) -> ServerSpec {
    let option = entry.active_option(record.reads_only_elsewhere());
    let fields: BTreeMap<&str, &FieldSpec> = entry
        .fields
        .iter()
        .map(|f| (f.slot.as_str(), f))
        .collect();
    let mut needs = BTreeMap::new();

    let mut reference = |slot: &str| -> String {
        if record.has.get(slot).copied() != Some(true) {
            return String::new();
        }
        let var = secret_env_var(&record.id, slot);
        needs.insert(var.clone(), slot.to_string());
        var
    };

    let field_value = |slot: &str| -> String {
        let text = record.fields.get(slot).map(String::as_str).unwrap_or("");
        if text.is_empty() {
            return String::new();
        }
        if fields.get(slot).is_some_and(|f| f.kind == FieldKind::Path) {
            expand_local_path(text, &|k| std::env::var(k).ok(), None).unwrap_or_default()
        } else {
            text.to_string()
        }
    };

    let mut spec = ServerSpec {
        name: record.name.clone(),
        origin: "integration".to_string(),
        transport: entry.transport,
        command: String::new(),
        args: Vec::new(),
        cwd: String::new(),
        env: BTreeMap::new(),
        env_from: Vec::new(),
        url: String::new(),
        headers: BTreeMap::new(),
        header_env: BTreeMap::new(),
        bearer_env: String::new(),
        enabled: true,
        env_ref: BTreeMap::new(),
        account: record.id.clone(),
        service: entry.id.clone(),
        read_only: record.reads_only_elsewhere(),
        needs: BTreeMap::new(),
    };

    match &entry.server {
        Some(ServerTemplate::Stdio { command, args, env }) => {
            let mut merged_env = env.clone();
            if let Some(opt_env) = option.and_then(|o| o.env.as_ref()) {
                for (k, v) in opt_env {
                    merged_env.insert(k.clone(), v.clone());
                }
            }
            let mut out_env = BTreeMap::new();
            let mut out_refs = BTreeMap::new();
            for (k, text) in merged_env {
                if let Some(slot) = placeholder_slot(&text) {
                    if fields.get(slot).is_some_and(|f| f.secret) {
                        let var = reference(slot);
                        if !var.is_empty() {
                            out_refs.insert(k, var);
                        }
                    } else {
                        let val = field_value(slot);
                        if !val.is_empty() {
                            out_env.insert(k, val);
                        }
                    }
                } else {
                    out_env.insert(k, text);
                }
            }
            let mut raw_args = args.clone();
            if let Some(opt_args) = option.and_then(|o| o.args.as_ref()) {
                raw_args.extend(opt_args.iter().cloned());
            }
            let cmd = crate::catalog::bundled_command(command);
            if cmd == "python"
                && raw_args.first().is_some_and(|a| is_native_script(a))
            {
                if let Some(root) = native_root {
                    if let Ok(resolved) = root.join(&raw_args[0]).canonicalize() {
                        raw_args[0] = resolved.to_string_lossy().into_owned();
                    }
                }
            }
            spec.command = cmd;
            spec.args = raw_args;
            spec.env = out_env;
            spec.env_ref = out_refs;
        }
        Some(ServerTemplate::Http { url, headers }) => {
            let mut merged_headers = headers.clone();
            if let Some(opt_headers) = option.and_then(|o| o.headers.as_ref()) {
                for (k, v) in opt_headers {
                    merged_headers.insert(k.clone(), v.clone());
                }
            }
            let mut out_headers = BTreeMap::new();
            let mut out_header_env = BTreeMap::new();
            let mut out_bearer = String::new();
            for (header, text) in merged_headers {
                let b_slot = if header == "Authorization" {
                    bearer_slot(&text)
                } else {
                    None
                };
                let whole = placeholder_slot(&text);
                if let Some(slot) = b_slot {
                    let var = reference(slot);
                    if !var.is_empty() {
                        out_bearer = var;
                    }
                } else if let Some(slot) = whole {
                    if fields.get(slot).is_some_and(|f| f.secret) {
                        let var = reference(slot);
                        if !var.is_empty() {
                            out_header_env.insert(header, var);
                        }
                    } else {
                        let val = field_value(slot);
                        if !val.is_empty() {
                            out_headers.insert(header, val);
                        }
                    }
                } else {
                    out_headers.insert(header, text);
                }
            }
            spec.url = option
                .and_then(|o| o.url.as_ref())
                .unwrap_or(url)
                .clone();
            spec.headers = out_headers;
            spec.header_env = out_header_env;
            spec.bearer_env = out_bearer;
        }
        None => {}
    }

    if own_services::is_own_service(&entry.id) {
        let plain = |text: &str| {
            own_services::fill(text, |slot| fields.get(slot).filter(|f| !f.secret).map(|_| field_value(slot).into()))
        };
        spec.args = spec.args.iter().map(|arg| plain(arg)).collect();
        spec.url = plain(&spec.url);
    }
    spec.needs = needs;
    spec
}

/// Render neutral servers into `mcpServers` / `mcp_servers` entries for Claude Code, OMP, Pi,
/// or FreeHand config.
pub fn render_mcp_json(
    servers: &[ServerSpec],
    dialect: McpDialect,
) -> (BTreeMap<String, McpServerEntry>, Vec<SkippedServer>) {
    let mut entries = BTreeMap::new();
    let skipped = Vec::new();
    for server in servers {
        let transport = if matches!(dialect, McpDialect::Pi | McpDialect::FreehandConfig) {
            None
        } else {
            Some(server.transport)
        };
        let entry = if server.transport == Transport::Stdio {
            let mut env = server.env.clone();
            for key in &server.env_from {
                env.insert(key.clone(), format!("${{{key}}}"));
            }
            for (key, var) in &server.env_ref {
                env.insert(key.clone(), format!("${{{var}}}"));
            }
            McpServerEntry {
                transport,
                command: Some(server.command.clone()),
                args: server.args.clone(),
                env,
                cwd: if server.cwd.is_empty() {
                    None
                } else {
                    Some(server.cwd.clone())
                },
                url: None,
                headers: BTreeMap::new(),
            }
        } else {
            let mut headers = server.headers.clone();
            for (header, var) in &server.header_env {
                headers.insert(header.clone(), format!("${{{var}}}"));
            }
            if !server.bearer_env.is_empty() {
                headers.insert(
                    "Authorization".to_string(),
                    format!("Bearer ${{{}}}", server.bearer_env),
                );
            }
            McpServerEntry {
                transport,
                command: None,
                args: Vec::new(),
                env: BTreeMap::new(),
                cwd: None,
                url: Some(server.url.clone()),
                headers,
            }
        };
        entries.insert(server.name.clone(), entry);
    }
    (entries, skipped)
}

/// Render neutral servers into FreeHand `~/.freehand/config.json` `mcp_servers` entries
/// using `${VAR}` placeholders (never raw secrets).
pub fn render_freehand_config(
    servers: &[ServerSpec],
) -> (BTreeMap<String, McpServerEntry>, Vec<SkippedServer>) {
    render_mcp_json(servers, McpDialect::FreehandConfig)
}

/// Render neutral servers into FreeHand ACP `mcpServers` JSON entries using `${VAR}` placeholders
/// (safe to inspect or log; contains no raw secrets).
pub fn render_freehand_acp(servers: &[ServerSpec]) -> (Vec<FreehandAcpServer>, Vec<SkippedServer>) {
    render_freehand_acp_internal(servers, None)
}

/// Render neutral servers into FreeHand ACP `mcpServers` JSON entries with secret placeholders
/// resolved from `secrets` for private in-memory ACP stdio piping (never persist or log).
pub fn render_freehand_acp_resolved(
    servers: &[ServerSpec],
    secrets: &LaunchSecrets,
) -> (Vec<FreehandAcpServer>, Vec<SkippedServer>) {
    render_freehand_acp_internal(servers, Some(secrets))
}

fn render_freehand_acp_internal(
    servers: &[ServerSpec],
    secrets: Option<&LaunchSecrets>,
) -> (Vec<FreehandAcpServer>, Vec<SkippedServer>) {
    let mut sorted: Vec<&ServerSpec> = servers.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));

    let mut out = Vec::new();
    let mut skipped = Vec::new();

    for server in sorted {
        match server.transport {
            Transport::Stdio => {
                let mut env_map = server.env.clone();
                let mut missing_secret = false;
                for key in &server.env_from {
                    let val = match secrets.and_then(|s| s.get(key)) {
                        Some(secret) => secret.expose().to_string(),
                        None if secrets.is_some() => {
                            missing_secret = true;
                            break;
                        }
                        None => format!("${{{key}}}"),
                    };
                    env_map.insert(key.clone(), val);
                }
                if !missing_secret {
                    for (key, var) in &server.env_ref {
                        let val = match secrets.and_then(|s| s.get(var)) {
                            Some(secret) => secret.expose().to_string(),
                            None if secrets.is_some() => {
                                missing_secret = true;
                                break;
                            }
                            None => format!("${{{var}}}"),
                        };
                        env_map.insert(key.clone(), val);
                    }
                }
                if missing_secret {
                    skipped.push(SkippedServer {
                        name: server.name.clone(),
                        reason: format!(
                            "FreeHand cannot start {} because a required secret was not resolved.",
                            clean_text(&server.name, 48)
                        ),
                    });
                    continue;
                }
                let env = env_map
                    .into_iter()
                    .map(|(name, value)| FreehandNameValue { name, value })
                    .collect();
                out.push(FreehandAcpServer::Stdio {
                    name: server.name.clone(),
                    command: server.command.clone(),
                    args: server.args.clone(),
                    env,
                });
            }
            Transport::Http => {
                let mut header_map = server.headers.clone();
                let mut missing_secret = false;
                for (header, var) in &server.header_env {
                    let val = match secrets.and_then(|s| s.get(var)) {
                        Some(secret) => secret.expose().to_string(),
                        None if secrets.is_some() => {
                            missing_secret = true;
                            break;
                        }
                        None => format!("${{{var}}}"),
                    };
                    header_map.insert(header.clone(), val);
                }
                if !missing_secret && !server.bearer_env.is_empty() {
                    let val = match secrets.and_then(|s| s.get(&server.bearer_env)) {
                        Some(secret) => format!("Bearer {}", secret.expose()),
                        None if secrets.is_some() => {
                            missing_secret = true;
                            String::new()
                        }
                        None => format!("Bearer ${{{}}}", server.bearer_env),
                    };
                    if !missing_secret {
                        header_map.insert("Authorization".to_string(), val);
                    }
                }
                if missing_secret {
                    skipped.push(SkippedServer {
                        name: server.name.clone(),
                        reason: format!(
                            "FreeHand cannot connect to {} because a required secret was not resolved.",
                            clean_text(&server.name, 48)
                        ),
                    });
                    continue;
                }
                let headers = header_map
                    .into_iter()
                    .map(|(name, value)| FreehandNameValue { name, value })
                    .collect();
                out.push(FreehandAcpServer::Http {
                    name: server.name.clone(),
                    url: server.url.clone(),
                    headers,
                });
            }
            Transport::None => {
                skipped.push(SkippedServer {
                    name: server.name.clone(),
                    reason: format!(
                        "{} is not an MCP tool server.",
                        clean_text(&server.name, 48)
                    ),
                });
            }
        }
    }

    (out, skipped)
}

/// Render neutral servers into the dialect-native JSON shape using `${VAR}` placeholders
/// (contains no raw secrets):
/// - `Claude` / `Omp` / `Pi`: `{ "mcpServers": { "<name>": { ... } } }`
/// - `FreehandConfig`: `{ "mcp_servers": { "<name>": { ... } } }`
/// - `FreehandAcp`: `{ "mcpServers": [ { "name": ..., "type": "stdio"|"http", ... } ] }`
pub fn render_mcp_dialect_json(
    servers: &[ServerSpec],
    dialect: McpDialect,
) -> (serde_json::Value, Vec<SkippedServer>) {
    match dialect {
        McpDialect::FreehandAcp => {
            let (entries, skipped) = render_freehand_acp(servers);
            (serde_json::json!({ "mcpServers": entries }), skipped)
        }
        McpDialect::FreehandConfig => {
            let (entries, skipped) = render_freehand_config(servers);
            (serde_json::json!({ "mcp_servers": entries }), skipped)
        }
        McpDialect::Claude | McpDialect::Omp | McpDialect::Pi => {
            let (entries, skipped) = render_mcp_json(servers, dialect);
            (serde_json::json!({ "mcpServers": entries }), skipped)
        }
    }
}

fn is_bare_key(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_ident_key(s: &str) -> bool {
    let bytes = s.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn is_codex_header(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn toml_string(value: &str) -> String {
    serde_json::to_string(value)
        .unwrap_or_default()
        .replace('\x7f', "\\u007f")
}

fn toml_string_list(values: &[String]) -> String {
    serde_json::to_string(values)
        .unwrap_or_default()
        .replace('\x7f', "\\u007f")
}

fn url_has_secret(url: &str) -> bool {
    match Url::parse(url) {
        Ok(u) => !u.username().is_empty() || u.password().is_some() || u.query().is_some(),
        Err(_) => true,
    }
}

enum TomlVal {
    Str(String),
    List(Vec<String>),
}

impl TomlVal {
    fn encode(&self) -> String {
        match self {
            TomlVal::Str(s) => toml_string(s),
            TomlVal::List(v) => toml_string_list(v),
        }
    }
}

fn codex_pairs(
    server: &ServerSpec,
    env: &LaunchSecrets,
    header_count: usize,
) -> Result<(Vec<(String, TomlVal)>, LaunchSecrets), String> {
    let name = &server.name;
    let clash = |key: &str| {
        format!(
            "Codex cannot receive {name} because its variable {} conflicts with this session.",
            clean_text(key, 64)
        )
    };
    let mut pairs: Vec<(String, TomlVal)> = Vec::new();
    let mut more = LaunchSecrets::new();

    if server.transport == Transport::Stdio {
        pairs.push(("command".to_string(), TomlVal::Str(server.command.clone())));
        if !server.args.is_empty() {
            pairs.push(("args".to_string(), TomlVal::List(server.args.clone())));
        }
        if !server.cwd.is_empty() {
            pairs.push(("cwd".to_string(), TomlVal::Str(server.cwd.clone())));
        }
        let mut passed: Vec<String> = server.env_from.clone();
        for (key, value) in &server.env {
            if !is_bare_key(key) {
                return Err(clash(key));
            }
            pairs.push((format!("env.{key}"), TomlVal::Str(value.clone())));
        }
        // Codex cannot rename a variable, so a Plugins secret travels under the server's own name.
        for (key, ref_var) in &server.env_ref {
            let value = env
                .get(ref_var)
                .map(SecretString::expose)
                .unwrap_or("");
            let existing = env.get(key).map(SecretString::expose);
            if RESERVED_ENV.contains(&key.as_str())
                || !is_ident_key(key)
                || existing.is_some_and(|ex| ex != value)
            {
                return Err(clash(key));
            }
            more.insert(key.clone(), SecretString::new(value));
            if !passed.contains(key) {
                passed.push(key.clone());
            }
        }
        if !passed.is_empty() {
            pairs.push(("env_vars".to_string(), TomlVal::List(passed)));
        }
        return Ok((pairs, more));
    }

    if url_has_secret(&server.url) {
        return Err(format!(
            "Codex cannot receive {name} because its URL carries a password or query string; \
             move that value into a header and register {name} again."
        ));
    }
    pairs.push(("url".to_string(), TomlVal::Str(server.url.clone())));
    if !server.bearer_env.is_empty() {
        pairs.push((
            "bearer_token_env_var".to_string(),
            TomlVal::Str(server.bearer_env.clone()),
        ));
    }
    let mut refs: BTreeMap<String, String> = BTreeMap::new();
    for (idx, (header, value)) in server.headers.iter().enumerate() {
        let var = format!("AWB_MCP_H{}", header_count + idx);
        refs.insert(header.clone(), var.clone());
        more.insert(var, SecretString::new(value.clone()));
    }
    for (header, var) in &server.header_env {
        refs.insert(header.clone(), var.clone());
    }
    for (header, var) in refs {
        if !is_codex_header(&header) {
            return Err(format!(
                "Codex cannot receive {name} because of its header {}.",
                clean_text(&header, 64)
            ));
        }
        pairs.push((format!("env_http_headers.{header}"), TomlVal::Str(var)));
    }
    Ok((pairs, more))
}

/// Render neutral servers into Codex `-c mcp_servers.<name>.<key>=<toml>` overrides and extra env.
pub fn render_codex(
    servers: &[ServerSpec],
    held: &LaunchSecrets,
) -> (Vec<String>, LaunchSecrets, Vec<SkippedServer>) {
    let mut sorted: Vec<&ServerSpec> = servers.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));

    let mut argv = Vec::new();
    let mut added_env = LaunchSecrets::new();
    let mut skipped = Vec::new();
    let mut header_count = 0usize;

    for server in sorted {
        let name = &server.name;
        if !is_bare_key(name) {
            skipped.push(SkippedServer {
                name: name.clone(),
                reason: format!(
                    "Codex cannot receive {} because of its name.",
                    clean_text(name, 48)
                ),
            });
            continue;
        }
        let mut combined = held.clone();
        combined.extend_from(added_env.clone());
        match codex_pairs(server, &combined, header_count) {
            Err(reason) => {
                skipped.push(SkippedServer {
                    name: name.clone(),
                    reason,
                });
            }
            Ok((pairs, more)) => {
                let flags: Vec<String> = pairs
                    .iter()
                    .map(|(k, v)| format!("mcp_servers.{name}.{k}={}", v.encode()))
                    .collect();
                let has_nul = flags.iter().any(|f| f.contains('\0'))
                    || more.iter().any(|(_, v)| v.expose().contains('\0'));
                if has_nul {
                    skipped.push(SkippedServer {
                        name: name.clone(),
                        reason: format!(
                            "Codex cannot receive {name} because one of its values is not plain text; \
                             fix it and register {name} again."
                        ),
                    });
                    continue;
                }
                for flag in flags {
                    argv.push("-c".to_string());
                    argv.push(flag);
                }
                header_count += server.headers.len();
                added_env.extend_from(more);
            }
        }
    }
    (argv, added_env, skipped)
}

fn blanket_reason(harness: Harness, isolated_home: bool) -> Option<String> {
    match harness {
        Harness::Hermes => Some(
            "Hermes reads MCP servers only from its own settings. \
             Add this one with: hermes mcp add {name} …"
                .to_string(),
        ),
        Harness::Opencode => {
            Some("opencode receives servers through its own configuration.".to_string())
        }
        Harness::Omp | Harness::Pi if !isolated_home => Some(format!(
            "With an agent account, {} reads only your own MCP files.",
            harness.label()
        )),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// PluginStore launch methods
// ---------------------------------------------------------------------------

impl<V: Vault> PluginStore<V> {
    /// Launch review rows for `project` and `harness`; never reads the vault.
    pub fn rows(
        &self,
        project: &Path,
        harness: Harness,
        taken: &BTreeSet<String>,
    ) -> Result<Vec<LaunchRow>, Error> {
        let (rows, _) = self.rows_internal(project, harness, taken, false)?;
        Ok(rows)
    }

    /// Launch rows with vault secrets resolved into [`LaunchSecrets`].
    ///
    /// If a secret is missing from the vault, only that account is marked `Skipped`.
    pub fn rows_resolved(
        &self,
        project: &Path,
        harness: Harness,
        taken: &BTreeSet<String>,
    ) -> Result<(Vec<LaunchRow>, LaunchSecrets), Error> {
        self.rows_internal(project, harness, taken, true)
    }

    fn rows_internal(
        &self,
        project: &Path,
        harness: Harness,
        taken: &BTreeSet<String>,
        resolve: bool,
    ) -> Result<(Vec<LaunchRow>, LaunchSecrets), Error> {
        let Ok(root) = canonical_dir(project) else {
            return Ok((Vec::new(), LaunchSecrets::new()));
        };
        let accounts = self.load_accounts()?;
        let mut records: Vec<&AccountRecord> = accounts.values().collect();
        records.sort_by(|a, b| a.name.cmp(&b.name));

        let mut out_rows = Vec::new();
        let mut all_secrets = LaunchSecrets::new();
        for record in records {
            let Some(entry) = record.entry(self.catalog()) else {
                continue;
            };
            if entry.transport == Transport::None || crate::inbox::private_reader(&entry.id) || !on_project(record, &root) {
                continue;
            }
            let mut server = build_server_spec(record, entry, self.native_root());
            let adapter = self.adapter_state(entry);
            let configured = adapter.configure(&mut server.command, &mut server.args, &mut server.env, self.data_dir(), record.managed_browser);
            let mut row = LaunchRow {
                server,
                status: RowStatus::Sent,
                reason: String::new(),
                blanket: false,
            };
            let missing = missing_slots(record, entry);
            let name = &record.name;
            if record.enabled.harnesses.get(harness.id()).copied() != Some(true) || !record.enabled.open_to_all() {
                row.status = RowStatus::Off;
            } else if taken.contains(name) {
                row.status = RowStatus::Skipped;
                row.reason = format!(
                    "Your registered server {name} is used instead of the Plugins account of that name."
                );
            } else if let Some(issue) = adapter.issue().or_else(|| configured.err().map(|e| e.to_string())) {
                row.status = RowStatus::Skipped;
                row.reason = issue;
            } else if own_services::key_in_text(entry) {
                row.status = RowStatus::Skipped;
                row.reason = format!("{name} takes its key as part of its command or address. Eva does not write a key there for another program, so use it in Eva's chats.");
            } else if !missing.is_empty() {
                let label = entry
                    .fields
                    .iter()
                    .find(|f| f.slot == missing[0])
                    .map(|f| f.label.as_str())
                    .unwrap_or(missing[0].as_str());
                row.status = RowStatus::Skipped;
                row.reason = format!("Save the {label} of {name} in Plugins to use it.");
            } else if resolve && !row.server.needs.is_empty() {
                let mut row_secrets = LaunchSecrets::new();
                let mut failed_reason: Option<String> = None;
                for (var, slot) in &row.server.needs {
                    let Some(field) = entry.fields.iter().find(|f| &f.slot == slot) else {
                        failed_reason = Some(Error::no_account().to_string());
                        break;
                    };
                    match self.read_secret(record, field) {
                        Ok(secret) => row_secrets.insert(var.clone(), secret),
                        Err(err) => {
                            failed_reason = Some(err.to_string());
                            break;
                        }
                    }
                }
                if let Some(reason) = failed_reason {
                    row.status = RowStatus::Skipped;
                    row.reason = reason;
                } else {
                    all_secrets.extend_from(row_secrets);
                }
            }
            out_rows.push(row);
        }
        Ok((out_rows, all_secrets))
    }

    /// Map of `{account_name: ServerSpec}` for accounts delivered to `harness` in `project`.
    /// Never reads the vault.
    pub fn servers_for(
        &self,
        project: &Path,
        harness: Harness,
    ) -> Result<BTreeMap<String, ServerSpec>, Error> {
        let rows = self.rows(project, harness, &BTreeSet::new())?;
        Ok(rows
            .into_iter()
            .filter(|r| r.status == RowStatus::Sent)
            .map(|r| (r.server.name.clone(), r.server))
            .collect())
    }

    /// Read the child-process environment variables referenced by `servers` from the vault now.
    pub fn launch_env<'a, I>(&self, servers: I) -> Result<LaunchSecrets, Error>
    where
        I: IntoIterator<Item = &'a ServerSpec>,
    {
        let accounts = self.load_accounts()?;
        let mut env = LaunchSecrets::new();
        for server in servers {
            let record = find_account(&accounts, &server.account)?;
            let entry = record.entry(self.catalog());
            let fields: BTreeMap<&str, &FieldSpec> = entry
                .map(|e| e.fields.iter().map(|f| (f.slot.as_str(), f)).collect())
                .unwrap_or_default();
            for (var, slot) in &server.needs {
                let Some(field) = fields.get(slot.as_str()) else {
                    return Err(Error::no_account());
                };
                if var != &secret_env_var(&record.id, slot) {
                    return Err(Error::no_account());
                }
                let val = self.read_secret(record, field)?;
                env.insert(var.clone(), val);
            }
        }
        Ok(env)
    }

    /// `mcpServers` entries for an OMP session that `wb launch` starts. Each entry runs Eva's own
    /// server for one account, which offers only the tools shared with OMP Chat and checks them
    /// again on every call. The entries hold no key. `wanted` names accounts by ID, name or service.
    pub fn omp_launch_entries(
        &self,
        wanted: &[String],
        eva: &Path,
    ) -> Result<BTreeMap<String, McpServerEntry>, Error> {
        self.omp_entries(wanted, eva, None)
    }

    /// Normal interactive launch in an already trusted folder. Discover
    /// accounts in Eva's store even when the project has no MCP settings.
    pub fn omp_folder_entries(
        &self,
        project: &Path,
        eva: &Path,
    ) -> Result<BTreeMap<String, McpServerEntry>, Error> {
        let root = canonical_dir(project)?;
        self.omp_entries(&[], eva, Some(&root))
    }

    fn omp_entries(
        &self,
        wanted: &[String],
        eva: &Path,
        folder: Option<&Path>,
    ) -> Result<BTreeMap<String, McpServerEntry>, Error> {
        let mut shared = self.omp_chat_accounts()?;
        shared.retain(|account| account.enabled.open_to_all());
        let selected;
        let wanted = if let Some(folder) = folder {
            shared.retain(|account| account.automatic_omp(folder));
            selected = shared.iter().map(|a| a.id.clone()).collect::<Vec<_>>();
            &selected[..]
        } else {
            wanted
        };
        let mut entries = BTreeMap::new();
        let mut added = BTreeSet::new();
        for name in wanted {
            let same = |value: &str| value.eq_ignore_ascii_case(name.trim());
            let matches: Vec<&AccountRecord> = shared
                .iter()
                .filter(|a| a.id == name.trim() || folder.is_none() && (same(&a.name) || same(&a.label) || same(&a.service)))
                .collect();
            if matches.is_empty() {
                return Err(Error::not_shared(name));
            }
            for account in matches.into_iter().filter(|a| added.insert(a.id.clone())) {
                let mut key = account.service.clone();
                let mut number = 2;
                while entries.contains_key(&key) {
                    key = format!("{}_{number}", account.service);
                    number += 1;
                }
                // OMP can keep an old tool list for the same command and settings.
                let run = format!("{}-{}", std::process::id(), chrono::Utc::now().timestamp_micros());
                let mut env = BTreeMap::from([
                    ("EVA_HOME".to_string(), self.data_dir().to_string_lossy().into_owned()),
                    ("EVA_OMP_CHAT_RUN".to_string(), run),
                ]);
                env.extend(crate::vendor_cli::helper_profile(&account.service).map(|(k, v)| (k.to_string(), v)));
                let mut args = ["mcp", "serve", "--plugins-only", &account.id].map(str::to_string).to_vec();
                if let Some(folder) = folder {
                    args.push(format!("--omp-folder={}", folder.display()));
                    if account.reads_only_elsewhere() {
                        args.push("--read-only".into());
                    }
                }
                entries.insert(
                    key,
                    McpServerEntry {
                        transport: Some(Transport::Stdio),
                        command: Some(eva.to_string_lossy().into_owned()),
                        args,
                        env,
                        cwd: None,
                        url: None,
                        headers: BTreeMap::new(),
                    },
                );
            }
        }
        Ok(entries)
    }

    /// Build `mcp_servers` entries for FreeHand's `config.json` without reading the vault.
    pub fn freehand_config_entries(
        &self,
        project: &Path,
        taken: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, McpServerEntry>, Error> {
        let rows = self.rows(project, Harness::Freehand, taken)?;
        let sent: Vec<ServerSpec> = rows
            .into_iter()
            .filter(|r| r.status == RowStatus::Sent)
            .map(|r| r.server)
            .collect();
        Ok(render_freehand_config(&sent).0)
    }

    /// Build FreeHand ACP `mcpServers` template entries (`${VAR}` placeholders) without reading the vault.
    pub fn freehand_acp_entries(
        &self,
        project: &Path,
        taken: &BTreeSet<String>,
    ) -> Result<Vec<FreehandAcpServer>, Error> {
        let rows = self.rows(project, Harness::Freehand, taken)?;
        let sent: Vec<ServerSpec> = rows
            .into_iter()
            .filter(|r| r.status == RowStatus::Sent)
            .map(|r| r.server)
            .collect();
        Ok(render_freehand_acp(&sent).0)
    }

    /// Plan MCP delivery for one harness and project folder as pure data (never writes files).
    ///
    /// - `taken`: server names already claimed by registered servers (which win over plugin accounts).
    /// - `isolated_home`: whether the session has an isolated client home (required for OMP and Pi).
    pub fn plan_launch(
        &self,
        project: &Path,
        harness: Harness,
        taken: &BTreeSet<String>,
        isolated_home: bool,
    ) -> Result<LaunchPlan, Error> {
        let blanket = blanket_reason(harness, isolated_home);
        let should_resolve = blanket.is_none();
        let (mut rows, mut resolved_secrets) =
            self.rows_internal(project, harness, taken, should_resolve)?;

        let mut argv = Vec::new();
        let mut mcp_servers = BTreeMap::new();
        let mut env = LaunchSecrets::new();

        if let Some(reason_tpl) = blanket {
            for row in &mut rows {
                if row.status == RowStatus::Sent {
                    row.status = RowStatus::Skipped;
                    row.reason =
                        reason_tpl.replace("{name}", &clean_text(&row.server.name, 48));
                    row.blanket = true;
                }
            }
        } else {
            let sent: Vec<ServerSpec> = rows
                .iter()
                .filter(|r| r.status == RowStatus::Sent)
                .map(|r| r.server.clone())
                .collect();

            match harness {
                Harness::Claude | Harness::Omp | Harness::Pi | Harness::Freehand => {
                    let dialect = match harness {
                        Harness::Claude => McpDialect::Claude,
                        Harness::Omp => McpDialect::Omp,
                        Harness::Pi => McpDialect::Pi,
                        Harness::Freehand => McpDialect::FreehandConfig,
                        _ => unreachable!(),
                    };
                    let (entries, skipped_render) = render_mcp_json(&sent, dialect);
                    let refused: BTreeMap<String, String> = skipped_render
                        .into_iter()
                        .map(|s| (s.name, s.reason))
                        .collect();
                    for row in &mut rows {
                        if row.status == RowStatus::Sent {
                            if let Some(reason) = refused.get(&row.server.name) {
                                row.status = RowStatus::Skipped;
                                row.reason = reason.clone();
                            }
                        }
                    }
                    mcp_servers = entries;
                    env = collect_sent_secrets(&rows, &resolved_secrets);
                }
                Harness::Codex => {
                    let (codex_argv, codex_more, codex_skipped) =
                        render_codex(&sent, &resolved_secrets);
                    let refused: BTreeMap<String, String> = codex_skipped
                        .into_iter()
                        .map(|s| (s.name, s.reason))
                        .collect();
                    for row in &mut rows {
                        if row.status == RowStatus::Sent {
                            if let Some(reason) = refused.get(&row.server.name) {
                                row.status = RowStatus::Skipped;
                                row.reason = reason.clone();
                            }
                        }
                    }
                    env = collect_sent_secrets(&rows, &resolved_secrets);
                    env.extend_from(codex_more);
                    argv = codex_argv;
                }
                Harness::Hermes | Harness::Opencode => {
                    // Handled by `blanket` above.
                    resolved_secrets = LaunchSecrets::new();
                    let _ = resolved_secrets;
                }
            }
        }

        let servers: Vec<String> = rows
            .iter()
            .filter(|r| r.status == RowStatus::Sent)
            .map(|r| r.server.name.clone())
            .collect();
        let skipped: Vec<SkippedServer> = rows
            .iter()
            .filter(|r| r.status == RowStatus::Skipped)
            .map(|r| SkippedServer {
                name: r.server.name.clone(),
                reason: r.reason.clone(),
            })
            .collect();

        Ok(LaunchPlan {
            harness,
            servers,
            mcp_servers,
            argv,
            env,
            skipped,
            rows,
        })
    }
}

fn collect_sent_secrets(rows: &[LaunchRow], all: &LaunchSecrets) -> LaunchSecrets {
    let mut out = LaunchSecrets::new();
    for row in rows {
        if row.status != RowStatus::Sent {
            continue;
        }
        for var in row.server.needs.keys() {
            if let Some(secret) = all.get(var) {
                out.insert(var.clone(), secret.clone());
            }
        }
    }
    out
}

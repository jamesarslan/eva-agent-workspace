//! Persistent custom MCP server registry and sandboxed validation.
//!
//! Stores user-defined or maker-generated MCP servers in `<data_dir>/custom-mcp-servers.json`
//! using atomic temp-file writes. New servers default to `enabled: false` and cannot be
//! executed for validation until explicitly approved (`SandboxValidationOptions::command_approved`).

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::client::McpClient;
use crate::config::{validate_http_url, Limits, Timeouts};
use crate::error::McpError;
use crate::protocol::McpToolDef;
use crate::transport::http::HttpTransport;
use crate::transport::stdio::StdioTransport;

/// File name used inside `data_dir` for custom MCP server definitions.
pub const CUSTOM_SERVERS_FILE: &str = "custom-mcp-servers.json";

/// Shell metacharacters rejected in custom stdio `command` paths/names.
const FORBIDDEN_COMMAND_CHARS: &[char] = &[';', '|', '&', '`', '$', '>', '<', '\n', '\r', '\0'];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Transport definition for a custom MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CustomMcpTransport {
    /// Local command speaking newline-delimited JSON-RPC over stdin/stdout.
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env_keys: Vec<String>,
    },
    /// Remote or loopback Streamable HTTP / SSE endpoint.
    Http { url: String },
}

/// Persistent definition of one custom MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomMcpServer {
    pub id: String,
    pub name: String,
    pub transport: CustomMcpTransport,
    /// Disabled by default for newly created or maker-generated servers.
    #[serde(default)]
    pub enabled: bool,
    /// Whether the user has explicitly approved executing the configured command/endpoint.
    #[serde(default)]
    pub approved_command: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub notes: String,
}

impl CustomMcpServer {
    /// Construct a new disabled, unapproved stdio custom MCP server definition.
    pub fn new_stdio(
        id: impl Into<String>,
        name: impl Into<String>,
        command: impl Into<String>,
        args: Vec<String>,
        env_keys: Vec<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            transport: CustomMcpTransport::Stdio {
                command: command.into(),
                args,
                env_keys,
            },
            enabled: false,
            approved_command: false,
            created_at: String::new(),
            notes: String::new(),
        }
    }

    /// Construct a new disabled, unapproved HTTP custom MCP server definition.
    pub fn new_http(
        id: impl Into<String>,
        name: impl Into<String>,
        url: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            transport: CustomMcpTransport::Http { url: url.into() },
            enabled: false,
            approved_command: false,
            created_at: String::new(),
            notes: String::new(),
        }
    }
}

/// Errors returned by [`CustomMcpStore`] and [`validate_mcp_server_sandboxed`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CustomMcpError {
    /// Execution was refused because the caller has not approved the command.
    ApprovalRequired {
        command: String,
        args: Vec<String>,
    },
    /// A server with the given slug id already exists in the store.
    DuplicateId(String),
    /// No server with the given id exists in the store.
    NotFound(String),
    /// Server definition failed validation (bad slug, empty command, metacharacters, bad URL).
    InvalidServer(String),
    /// Filesystem read/write failure.
    Io(String),
    /// Persisted registry file is not valid JSON.
    Parse(String),
    /// Underlying MCP transport, protocol, or timeout failure.
    Mcp(McpError),
}

impl fmt::Display for CustomMcpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ApprovalRequired { command, args } => {
                if args.is_empty() {
                    write!(
                        f,
                        "explicit approval required before executing MCP server command: {command}"
                    )
                } else {
                    write!(
                        f,
                        "explicit approval required before executing MCP server command: {command} {}",
                        args.join(" ")
                    )
                }
            }
            Self::DuplicateId(id) => write!(f, "custom MCP server '{id}' already exists"),
            Self::NotFound(id) => write!(f, "custom MCP server '{id}' was not found"),
            Self::InvalidServer(msg) => write!(f, "invalid custom MCP server: {msg}"),
            Self::Io(msg) => write!(f, "custom MCP store I/O error: {msg}"),
            Self::Parse(msg) => write!(f, "custom MCP store file is corrupted: {msg}"),
            Self::Mcp(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for CustomMcpError {}

impl From<McpError> for CustomMcpError {
    fn from(err: McpError) -> Self {
        Self::Mcp(err)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RegistryFile {
    version: u32,
    servers: Vec<CustomMcpServer>,
}

impl RegistryFile {
    fn empty() -> Self {
        Self {
            version: 1,
            servers: Vec::new(),
        }
    }
}

/// Persistent JSON store for custom MCP servers inside `<data_dir>/custom-mcp-servers.json`.
#[derive(Debug, Clone)]
pub struct CustomMcpStore {
    data_dir: PathBuf,
}

/// One change to a reviewed server. A new endpoint cannot inherit an old approval.
pub enum ServerChange {
    Edit { name: String, transport: CustomMcpTransport },
    Enabled(bool),
    CommandApproval(bool),
    Remove,
}

impl CustomMcpStore {
    /// Create a store rooted at `data_dir`.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
        }
    }

    /// Full path to `custom-mcp-servers.json`.
    pub fn path(&self) -> PathBuf {
        self.data_dir.join(CUSTOM_SERVERS_FILE)
    }

    /// List all stored custom MCP servers. Returns an empty list if the file does not exist.
    pub fn list(&self) -> Result<Vec<CustomMcpServer>, CustomMcpError> {
        Ok(self.load_file()?.servers)
    }

    /// Look up one custom MCP server by slug id.
    pub fn get(&self, id: &str) -> Result<Option<CustomMcpServer>, CustomMcpError> {
        Ok(self.load_file()?.servers.into_iter().find(|s| s.id == id))
    }

    /// Validate and add a new custom MCP server, persisting atomically.
    pub fn add(&self, server: CustomMcpServer) -> Result<CustomMcpServer, CustomMcpError> {
        validate_server_definition(&server)?;
        let _lock = self.lock()?;
        let mut file = self.load_file()?;
        if file.servers.iter().any(|existing| existing.id == server.id) {
            return Err(CustomMcpError::DuplicateId(server.id));
        }
        file.servers.push(server.clone());
        self.save_file(&file)?;
        Ok(server)
    }

    /// Enable or disable an existing custom MCP server by id.
    pub fn set_enabled(&self, id: &str, enabled: bool) -> Result<CustomMcpServer, CustomMcpError> {
        self.change_if(id, |_| true, ServerChange::Enabled(enabled))?
            .ok_or_else(|| CustomMcpError::NotFound(id.into()))
    }

    /// Remove an existing custom MCP server by id and return the removed record.
    pub fn remove(&self, id: &str) -> Result<CustomMcpServer, CustomMcpError> {
        self.change_if(id, |_| true, ServerChange::Remove)?
            .ok_or_else(|| CustomMcpError::NotFound(id.into()))
    }

    /// Compare and write under the same lock. A stale page gets None and makes no change.
    pub fn change_if(
        &self,
        id: &str,
        reviewed: impl FnOnce(&CustomMcpServer) -> bool,
        change: ServerChange,
    ) -> Result<Option<CustomMcpServer>, CustomMcpError> {
        let _lock = self.lock()?;
        let mut file = self.load_file()?;
        let pos = file
            .servers
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| CustomMcpError::NotFound(id.to_string()))?;
        let current = &mut file.servers[pos];
        if !reviewed(current) {
            return Ok(None);
        }
        let changed = match change {
            ServerChange::Edit { name, transport } => {
                current.name = name;
                current.transport = transport;
                current.enabled = false;
                current.approved_command = false;
                validate_server_definition(current)?;
                current.clone()
            }
            ServerChange::Enabled(enabled) => {
                current.enabled = enabled;
                current.clone()
            }
            ServerChange::CommandApproval(approved) => {
                if !matches!(current.transport, CustomMcpTransport::Stdio { .. }) {
                    return Err(CustomMcpError::InvalidServer("Only a local command needs approval.".into()));
                }
                current.approved_command = approved;
                current.clone()
            }
            ServerChange::Remove => file.servers.remove(pos),
        };
        self.save_file(&file)?;
        Ok(Some(changed))
    }

    // The registry itself is replaced on every write. Lock a stable sibling.
    fn lock(&self) -> Result<File, CustomMcpError> {
        let failed = |_: std::io::Error| CustomMcpError::Io("Cannot lock the server list.".into());
        fs::create_dir_all(&self.data_dir).map_err(failed)?;
        let path = self.data_dir.join(".custom-mcp-servers.lock");
        if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Err(CustomMcpError::Io("Invalid server list lock.".into()));
        }
        let file = File::options().create(true).truncate(false).read(true).write(true)
            .open(path).map_err(failed)?;
        file.lock().map_err(failed)?;
        Ok(file)
    }

    fn load_file(&self) -> Result<RegistryFile, CustomMcpError> {
        let path = self.path();
        let raw = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(RegistryFile::empty());
            }
            Err(err) => {
                return Err(CustomMcpError::Io(format!(
                    "failed to read '{}': {err}",
                    path.display()
                )));
            }
        };
        serde_json::from_str::<RegistryFile>(&raw).map_err(|err| {
            CustomMcpError::Parse(format!(
                "could not parse '{}': {err}",
                CUSTOM_SERVERS_FILE
            ))
        })
    }

    fn save_file(&self, data: &RegistryFile) -> Result<(), CustomMcpError> {
        fs::create_dir_all(&self.data_dir).map_err(|err| {
            CustomMcpError::Io(format!(
                "failed to create data directory '{}': {err}",
                self.data_dir.display()
            ))
        })?;

        let serialized = serde_json::to_vec_pretty(data)
            .map_err(|err| CustomMcpError::Io(format!("failed to serialize registry: {err}")))?;

        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp_path = self.data_dir.join(format!(
            ".{CUSTOM_SERVERS_FILE}.tmp.{}.{}",
            std::process::id(),
            seq
        ));

        let write_result = (|| -> std::io::Result<()> {
            let mut file = File::create(&tmp_path)?;
            file.write_all(&serialized)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            Ok(())
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(CustomMcpError::Io(format!(
                "failed to write temporary file '{}': {err}",
                tmp_path.display()
            )));
        }

        let final_path = self.path();
        if let Err(err) = fs::rename(&tmp_path, &final_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(CustomMcpError::Io(format!(
                "failed to replace '{}': {err}",
                final_path.display()
            )));
        }
        Ok(())
    }
}

/// Options controlling sandboxed MCP server validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxValidationOptions {
    /// Must be `true` to permit spawning/connecting to the server.
    pub command_approved: bool,
    /// Per-request timeout for `initialize` and `tools/list`.
    pub timeout: Duration,
    /// Grace period for clean subprocess shutdown before force-kill.
    pub shutdown_timeout: Duration,
    /// Maximum stderr bytes captured during validation.
    pub max_stderr_bytes: usize,
    /// Protocol limits applied to tool schemas and responses.
    pub limits: Limits,
}

impl Default for SandboxValidationOptions {
    fn default() -> Self {
        Self {
            command_approved: false,
            timeout: Duration::from_secs(10),
            shutdown_timeout: Duration::from_secs(2),
            max_stderr_bytes: 32 * 1024,
            limits: Limits::default(),
        }
    }
}

/// Result of validating a custom MCP server in an isolated sandbox.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ValidationReport {
    pub ok: bool,
    pub server_name: Option<String>,
    pub tools: Vec<McpToolDef>,
    pub elapsed_ms: u64,
    pub warnings: Vec<String>,
}

/// Validate a custom MCP server in a scrubbed sandbox and return its discovered tools.
///
/// Refuses to execute unless `opts.command_approved == true`.
/// For `Stdio`, spawns inside a temporary working directory with `.env_clear()` plus only
/// a minimal `PATH` (no host secrets, API keys, or tokens), runs MCP `initialize` + `tools/list`
/// under `opts.timeout`, and terminates the child cleanly before returning.
pub fn validate_mcp_server_sandboxed(
    server: &CustomMcpServer,
    opts: &SandboxValidationOptions,
) -> Result<ValidationReport, CustomMcpError> {
    validate_server_definition(server)?;

    if !opts.command_approved {
        return match &server.transport {
            CustomMcpTransport::Stdio { command, args, .. } => {
                Err(CustomMcpError::ApprovalRequired {
                    command: command.clone(),
                    args: args.clone(),
                })
            }
            CustomMcpTransport::Http { url } => Err(CustomMcpError::ApprovalRequired {
                command: url.clone(),
                args: Vec::new(),
            }),
        };
    }

    let started = Instant::now();
    let mut warnings = Vec::new();
    let timeouts = Timeouts {
        initialize: opts.timeout,
        list_tools: opts.timeout,
        call_tool: opts.timeout,
        shutdown: opts.shutdown_timeout,
    };

    match &server.transport {
        CustomMcpTransport::Stdio {
            command,
            args,
            env_keys,
        } => {
            if !env_keys.is_empty() {
                warnings.push(format!(
                    "sandbox validation did not inject declared env_keys: {}",
                    env_keys.join(", ")
                ));
            }
            let scratch = ScratchDir::create("eva-mcp-sandbox")?;
            let env_map = minimal_sandbox_env();
            let transport = StdioTransport::spawn_in_dir(
                command,
                args,
                Some(scratch.path()),
                env_map,
                Vec::new(),
                opts.max_stderr_bytes,
                opts.shutdown_timeout,
            )?;

            let client = McpClient::from_transport(
                server.id.clone(),
                Box::new(transport),
                timeouts,
                opts.limits.clone(),
            )?;

            let server_name = client.server_info().map(|info| info.name.clone());
            let list_result = client.list_tools();
            let stderr = client.stderr_log();
            let _ = client.shutdown();

            let tools = list_result?;
            if !stderr.trim().is_empty() {
                warnings.push(format!("server wrote to stderr ({} bytes)", stderr.len()));
            }
            let elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
            Ok(ValidationReport {
                ok: true,
                server_name,
                tools,
                elapsed_ms,
                warnings,
            })
        }
        CustomMcpTransport::Http { url } => {
            validate_http_url(url)?;
            let transport = HttpTransport::new(
                url.clone(),
                BTreeMap::new(),
                BTreeMap::new(),
                Vec::new(),
                opts.limits.max_response_bytes,
                opts.shutdown_timeout,
            );
            let client = McpClient::from_transport(
                server.id.clone(),
                Box::new(transport),
                timeouts,
                opts.limits.clone(),
            )?;
            let server_name = client.server_info().map(|info| info.name.clone());
            let list_result = client.list_tools();
            let _ = client.shutdown();

            let tools = list_result?;
            let elapsed_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
            Ok(ValidationReport {
                ok: true,
                server_name,
                tools,
                elapsed_ms,
                warnings,
            })
        }
    }
}

/// Validate a custom MCP server definition before storing or executing it.
pub fn validate_server_definition(server: &CustomMcpServer) -> Result<(), CustomMcpError> {
    validate_slug_id(&server.id)?;
    if server.name.trim().is_empty() {
        return Err(CustomMcpError::InvalidServer(
            "server name cannot be empty".to_string(),
        ));
    }
    match &server.transport {
        CustomMcpTransport::Stdio {
            command,
            args,
            env_keys,
        } => {
            let trimmed = command.trim();
            if trimmed.is_empty() {
                return Err(CustomMcpError::InvalidServer(
                    "stdio command cannot be empty".to_string(),
                ));
            }
            if let Some(bad) = command.chars().find(|c| FORBIDDEN_COMMAND_CHARS.contains(c)) {
                return Err(CustomMcpError::InvalidServer(format!(
                    "stdio command contains forbidden shell metacharacter '{bad}'"
                )));
            }
            if args.iter().any(|arg| arg.contains('\0')) {
                return Err(CustomMcpError::InvalidServer("An argument contains a null character.".into()));
            }
            for key in env_keys {
                if key.trim().is_empty()
                    || key.contains('=')
                    || key.contains('\0')
                    || key.contains('\n')
                    || key.contains('\r')
                {
                    return Err(CustomMcpError::InvalidServer(format!(
                        "invalid env_key '{key}'"
                    )));
                }
            }
        }
        CustomMcpTransport::Http { url } => {
            if url.trim().is_empty() {
                return Err(CustomMcpError::InvalidServer(
                    "HTTP URL cannot be empty".to_string(),
                ));
            }
            validate_http_url(url).map_err(|err| CustomMcpError::InvalidServer(err.to_string()))?;
        }
    }
    Ok(())
}

fn validate_slug_id(id: &str) -> Result<(), CustomMcpError> {
    if id.is_empty() {
        return Err(CustomMcpError::InvalidServer(
            "server id cannot be empty".to_string(),
        ));
    }
    if id.len() > 64 {
        return Err(CustomMcpError::InvalidServer(format!(
            "server id '{id}' is too long (max 64 characters)"
        )));
    }
    let bytes = id.as_bytes();
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return Err(CustomMcpError::InvalidServer(format!(
            "server id '{id}' must start with a lowercase letter or digit"
        )));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
    {
        return Err(CustomMcpError::InvalidServer(format!(
            "server id '{id}' may contain only lowercase ASCII letters, digits, '-' or '_'"
        )));
    }
    Ok(())
}

/// Build the minimal sandbox environment: `PATH` only, zero host secrets or user vars.
fn minimal_sandbox_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    if let Ok(path) = std::env::var("PATH") {
        if !path.is_empty() {
            env.insert("PATH".to_string(), path);
            return env;
        }
    }
    #[cfg(unix)]
    env.insert("PATH".to_string(), "/usr/bin:/bin".to_string());
    env
}

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn create(prefix: &str) -> Result<Self, CustomMcpError> {
        let base = std::env::temp_dir();
        for _ in 0..32 {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!("{prefix}-{}-{seq}", std::process::id()));
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self { path: candidate }),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(CustomMcpError::Io(format!(
                        "failed to create sandbox temp dir '{}': {err}",
                        candidate.display()
                    )));
                }
            }
        }
        Err(CustomMcpError::Io(
            "failed to allocate unique sandbox temp dir".to_string(),
        ))
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> ScratchDir {
        ScratchDir::create(&format!("eva-mcp-test-{name}")).expect("create test dir")
    }

    #[test]
    fn concurrent_owners_keep_other_servers_and_only_one_review_wins() {
        let dir = test_dir("concurrent");
        let store = CustomMcpStore::new(dir.path());
        let initial = CustomMcpServer::new_http("demo", "Demo", "https://example.com/tools");
        store.add(initial.clone()).unwrap();
        let start = std::sync::Barrier::new(8);
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..8).map(|i| {
                let (store, start, initial) = (&store, &start, &initial);
                scope.spawn(move || {
                    start.wait();
                    let mut extra = initial.clone();
                    extra.id = format!("other-{i}");
                    store.add(extra).unwrap();
                    store.change_if("demo", |current| current == initial, ServerChange::Edit {
                        name: format!("Edited {i}"), transport: initial.transport.clone(),
                    }).unwrap().is_some()
                })
            }).collect();
            let accepted = workers.into_iter().map(|worker| worker.join().unwrap()).filter(|ok| *ok).count();
            assert_eq!(accepted, 1);
        });
        assert_eq!(store.list().unwrap().len(), 9);
    }

    #[test]
    fn empty_store_returns_empty_list() {
        let dir = test_dir("empty");
        let store = CustomMcpStore::new(dir.path());
        assert!(store.list().expect("list").is_empty());
        assert!(store.get("demo").expect("get").is_none());
    }

    #[test]
    fn crud_persistence_and_atomic_write() {
        let dir = test_dir("crud");
        let store = CustomMcpStore::new(dir.path());

        let server = CustomMcpServer::new_stdio(
            "demo-tool",
            "Demo Tool",
            "demo-mcp-bin",
            vec!["--stdio".to_string()],
            vec!["DEMO_API_KEY".to_string()],
        );
        assert!(!server.enabled, "new servers must default to enabled=false");
        assert!(!server.approved_command);

        let added = store.add(server.clone()).expect("add");
        assert_eq!(added, server);

        // Reload from a fresh store instance pointing at the same dir.
        let reloaded = CustomMcpStore::new(dir.path());
        let listed = reloaded.list().expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], server);

        // The empty lock must stay at the same path across atomic renames.
        // Nothing else, including a temporary registry, should remain.
        let check_files = || {
            let mut entries: Vec<_> = fs::read_dir(dir.path())
                .expect("read_dir")
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            entries.sort();
            assert_eq!(entries, [".custom-mcp-servers.lock", CUSTOM_SERVERS_FILE]);
            let lock = fs::symlink_metadata(dir.path().join(".custom-mcp-servers.lock")).unwrap();
            assert!(lock.is_file() && lock.len() == 0);
        };
        check_files();

        // Toggle enabled on and off.
        let enabled = reloaded.set_enabled("demo-tool", true).expect("enable");
        assert!(enabled.enabled);
        assert!(reloaded.get("demo-tool").expect("get").unwrap().enabled);

        let disabled = reloaded.set_enabled("demo-tool", false).expect("disable");
        assert!(!disabled.enabled);

        // Remove.
        let removed = reloaded.remove("demo-tool").expect("remove");
        assert_eq!(removed.id, "demo-tool");
        assert!(reloaded.list().expect("list after remove").is_empty());
        assert!(matches!(
            reloaded.remove("demo-tool"),
            Err(CustomMcpError::NotFound(_))
        ));
        check_files();
    }

    #[test]
    fn duplicate_id_and_invalid_definitions_are_rejected() {
        let dir = test_dir("invalid");
        let store = CustomMcpStore::new(dir.path());

        let ok_server = CustomMcpServer::new_http("local-mcp", "Local MCP", "http://127.0.0.1:8080/mcp");
        store.add(ok_server.clone()).expect("first add");
        assert!(matches!(
            store.add(ok_server),
            Err(CustomMcpError::DuplicateId(id)) if id == "local-mcp"
        ));

        // Uppercase slug rejected.
        let bad_slug = CustomMcpServer::new_stdio("BadSlug", "Bad", "echo", vec![], vec![]);
        assert!(matches!(
            store.add(bad_slug),
            Err(CustomMcpError::InvalidServer(_))
        ));

        // Empty command rejected.
        let empty_cmd = CustomMcpServer::new_stdio("empty-cmd", "Empty", "   ", vec![], vec![]);
        assert!(matches!(
            store.add(empty_cmd),
            Err(CustomMcpError::InvalidServer(_))
        ));

        // Shell metacharacters in command rejected.
        for bad in ["sh; rm -rf /", "cmd | cat", "cmd && id", "$(whoami)", "a`b`"] {
            let s = CustomMcpServer::new_stdio("meta-cmd", "Meta", bad, vec![], vec![]);
            assert!(
                matches!(store.add(s), Err(CustomMcpError::InvalidServer(_))),
                "command '{bad}' should have been rejected"
            );
        }

        // Plain HTTP on non-loopback rejected.
        let bad_http = CustomMcpServer::new_http("remote-http", "Remote", "http://example.com/mcp");
        assert!(matches!(
            store.add(bad_http),
            Err(CustomMcpError::InvalidServer(_))
        ));
    }

    #[test]
    fn corrupted_store_returns_plain_parse_error() {
        let dir = test_dir("corrupt");
        let store = CustomMcpStore::new(dir.path());
        fs::write(store.path(), "{not valid json").expect("write corrupt");

        let err = store.list().expect_err("corrupt file must fail");
        assert!(matches!(err, CustomMcpError::Parse(_)));
        assert!(err.to_string().contains(CUSTOM_SERVERS_FILE));
    }

    #[test]
    fn validation_refuses_without_explicit_approval() {
        let server = CustomMcpServer::new_stdio(
            "unapproved",
            "Unapproved",
            "demo-bin",
            vec!["--flag".to_string(), "value".to_string()],
            vec![],
        );
        let opts = SandboxValidationOptions::default();
        assert!(!opts.command_approved);

        let err = validate_mcp_server_sandboxed(&server, &opts)
            .expect_err("must refuse when command_approved is false");
        assert_eq!(
            err,
            CustomMcpError::ApprovalRequired {
                command: "demo-bin".to_string(),
                args: vec!["--flag".to_string(), "value".to_string()],
            }
        );
        let msg = err.to_string();
        assert!(msg.contains("demo-bin"));
        assert!(msg.contains("--flag value"));
    }
}

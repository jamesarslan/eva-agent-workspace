//! Service catalogue loading, schema validation, and harness definitions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::connect::sign_in;
use crate::{Error, ErrorKind};

#[cfg(any(target_os = "linux", test))]
pub(crate) mod linux_browsers;

/// The shipped service catalogue JSON embedded in this crate.
pub const DEFAULT_CATALOG_JSON: &str = include_str!("../assets/integrations_catalog.json");

/// Create a prefilled app on Slack's own domain. No connection or account
/// values are part of the link. The user reviews and installs it in Slack.
pub fn slack_manifest_url() -> Option<String> {
    let manifest = serde_json::json!({
        "display_information": {"name": "Eva Reader"},
        "features": {"bot_user": {"display_name": "Eva Reader", "always_online": false}},
        "oauth_config": {"scopes": {"bot": [
            "channels:history", "channels:read", "groups:history", "groups:read", "users:read"
        ]}}
    });
    let mut url = Url::parse("https://api.slack.com/apps").ok()?;
    url.query_pairs_mut()
        .append_pair("new_app", "1")
        .append_pair("manifest_json", &manifest.to_string());
    Some(url.into())
}

const PROGRAMS: &[&str] = &["npx", "uvx", "docker", "python"];
const TRANSPORTS: &[&str] = &["stdio", "http", "none"];
const AUTHS: &[&str] = &["token", "none", "server-login"];
const REQUIRES: &[&str] = &["node", "uv", "docker", "python", "git", "gh", "ntn", "neptune-memory", "cargo", "rustc", "cc"];
const FIELD_KINDS: &[&str] = &["text", "url", "email", "host", "number", "path"];
const LOOPBACK: &[&str] = &["localhost", "127.0.0.1", "::1"];
const LOCAL_VARS: &[&str] = &["LOCALAPPDATA", "APPDATA", "USERPROFILE"];

const ENTRY_KEYS: &[&str] = &[
    "id",
    "label",
    "category",
    "publisher",
    "summary",
    "transport",
    "auth",
    "server",
    "fields",
    "setup",
    "scopes_note",
    "read_only_option",
    "docs_url",
    "licence",
    "version",
    "requires",
    "network",
    "warning",
    "triggers",
];
const OPTIONAL_KEYS: &[&str] = &["write_option", "login", "sign_in", "key_check"];
const FIELD_KEYS: &[&str] = &[
    "slot",
    "label",
    "secret",
    "required",
    "kind",
    "help",
    "placeholder",
];
const OPTION_KEYS: &[&str] = &["args", "url", "env", "headers", "note"];

/// Supported agent CLIs (harnesses).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Harness {
    Claude,
    Codex,
    Omp,
    Opencode,
    Pi,
    Hermes,
    Freehand,
}

impl Harness {
    /// All supported harnesses in canonical order.
    pub const ALL: [Harness; 7] = [
        Harness::Claude,
        Harness::Codex,
        Harness::Omp,
        Harness::Opencode,
        Harness::Pi,
        Harness::Hermes,
        Harness::Freehand,
    ];

    /// Parse either the machine ID (e.g. `"claude"`) or display label (e.g. `"Claude Code"`).
    pub fn parse(value: &str) -> Result<Self, Error> {
        match value {
            "claude" | "Claude Code" => Ok(Harness::Claude),
            "codex" | "Codex" => Ok(Harness::Codex),
            "omp" | "OMP" => Ok(Harness::Omp),
            "opencode" => Ok(Harness::Opencode),
            "pi" | "Pi" => Ok(Harness::Pi),
            "hermes" | "Hermes" => Ok(Harness::Hermes),
            "freehand" | "FreeHand" | "Freehand" => Ok(Harness::Freehand),
            _ => Err(Error::bad_agent()),
        }
    }

    /// Machine identifier stored on disk.
    pub fn id(self) -> &'static str {
        match self {
            Harness::Claude => "claude",
            Harness::Codex => "codex",
            Harness::Omp => "omp",
            Harness::Opencode => "opencode",
            Harness::Pi => "pi",
            Harness::Hermes => "hermes",
            Harness::Freehand => "freehand",
        }
    }

    /// Human-readable label.
    pub fn label(self) -> &'static str {
        match self {
            Harness::Claude => "Claude Code",
            Harness::Codex => "Codex",
            Harness::Omp => "OMP",
            Harness::Opencode => "opencode",
            Harness::Pi => "Pi",
            Harness::Hermes => "Hermes",
            Harness::Freehand => "FreeHand",
        }
    }

    /// Whether Eva can deliver MCP servers to this agent at launch.
    pub fn delivers(self) -> bool {
        !matches!(self, Harness::Hermes | Harness::Opencode)
    }

    /// Plain-language delivery description.
    pub fn note(self) -> &'static str {
        match self {
            Harness::Omp => "`wb launch --profile omp --plugin <name>` starts OMP with the tools you shared with OMP Chat.",
            Harness::Pi => "Workbench writes these servers to the Pi settings folder it creates for the session.",
            Harness::Claude => "Workbench passes these servers to Claude Code with --mcp-config when it starts the session.",
            Harness::Codex => "Workbench passes these servers to Codex as configuration overrides when it starts the session.",
            Harness::Hermes => "Hermes reads MCP servers only from its own settings, so Workbench sends none.",
            Harness::Opencode => "opencode receives servers through its own configuration.",
            Harness::Freehand => "Workbench passes these servers to FreeHand via ACP session config or its MCP settings when it starts the session.",
        }
    }
}

/// Summary of one supported agent CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessInfo {
    pub id: Harness,
    pub label: String,
    pub delivers: bool,
    pub note: String,
}

/// List every supported harness and whether it receives MCP servers.
pub fn harnesses() -> Vec<HarnessInfo> {
    Harness::ALL
        .iter()
        .map(|&h| HarnessInfo {
            id: h,
            label: h.label().to_string(),
            delivers: h.delivers(),
            note: h.note().to_string(),
        })
        .collect()
}

/// Transport kind of a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    Stdio,
    Http,
    None,
}

/// Authentication mechanism of a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthKind {
    Token,
    None,
    ServerLogin,
}

/// Validation kind of an account field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    Text,
    Url,
    Email,
    Host,
    Number,
    Path,
}

/// Definition of a single setting or secret slot for a service.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSpec {
    pub slot: String,
    pub label: String,
    pub secret: bool,
    pub required: bool,
    pub kind: FieldKind,
    pub help: String,
    pub placeholder: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// Server launch template in the catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ServerTemplate {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: BTreeMap<String, String>,
    },
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
    },
}

/// How a catalogue service is reached by an MCP client.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ServiceReach {
    /// A hosted MCP server reached over HTTP/HTTPS, with headers (carrying any key placeholder).
    Hosted {
        url: String,
        headers: BTreeMap<String, String>,
    },
    /// A local MCP server command started over stdio, with environment variables and needed programs.
    Local {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
        needs: Vec<String>,
    },
    /// An account entry for another feature (such as an IMAP mailbox), not an MCP tool server.
    NotAToolServer,
}

/// Overrides applied in read-only or write mode.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeOption {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One small read that shows whether a key is good. For servers that list their tools without
/// looking at the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyCheck {
    pub tool: String,
    pub args: serde_json::Value,
}

/// A validated service entry from the catalogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceEntry {
    pub id: String,
    pub label: String,
    pub category: String,
    pub publisher: String,
    pub summary: String,
    pub transport: Transport,
    pub auth: AuthKind,
    pub server: Option<ServerTemplate>,
    pub fields: Vec<FieldSpec>,
    pub setup: Vec<String>,
    pub scopes_note: String,
    pub read_only_option: Option<ModeOption>,
    #[serde(default)]
    pub write_option: Option<ModeOption>,
    #[serde(default)]
    pub login: Vec<String>,
    pub docs_url: String,
    pub licence: String,
    pub version: String,
    pub requires: Vec<String>,
    pub network: String,
    pub warning: String,
    pub triggers: bool,
    /// The hosted address of this app at which a person can sign in with the browser instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_check: Option<KeyCheck>,
}

impl ServiceEntry {
    /// The same app for an account with a sign-in in the browser: the hosted server, no key, and
    /// nothing to install.
    pub(crate) fn signed_in(&self) -> Option<Self> {
        let url = self.sign_in.clone()?;
        let host = Url::parse(&url).ok()?.host_str()?.to_string();
        Some(Self {
            transport: Transport::Http,
            auth: AuthKind::Token,
            server: Some(ServerTemplate::Http { url, headers: BTreeMap::from([sign_in::header(sign_in::SLOT)]) }),
            fields: vec![sign_in::field()],
            setup: vec![format!("If the sign-in ended, open Plugins, choose Test on the row of {}, then Sign in again.", self.label)],
            scopes_note: String::new(),
            read_only_option: None,
            write_option: None,
            key_check: None,
            login: Vec::new(),
            licence: "Hosted service".into(),
            version: "hosted".into(),
            requires: Vec::new(),
            network: format!("{host}."),
            // The one of a downloaded program is about that program.
            warning: if self.transport == Transport::Http { self.warning.clone() } else { String::new() },
            ..self.clone()
        })
    }

    /// True when the read-only switch changes how the server starts, in either direction.
    pub fn read_only_enforced(&self) -> bool {
        let has_change = |opt: &Option<ModeOption>| {
            opt.as_ref().is_some_and(|o| {
                o.args.is_some() || o.url.is_some() || o.env.is_some() || o.headers.is_some()
            })
        };
        has_change(&self.read_only_option) || has_change(&self.write_option)
    }

    /// Whether a new account starts the server so that it lists only what reads. Eva asks before
    /// each change, so apps for code, tickets and mail list everything. A database or a cloud
    /// account starts closed, because one tool can do both there, and so does Slack, whose setup
    /// asks only for permissions to read.
    pub fn reads_only_at_first(&self) -> bool {
        let lists_all = ["github", "gitlab", "linear", "atlassian", "microsoft-365", "microsoft-365-org", "google-workspace"];
        self.read_only_enforced() && !lists_all.contains(&self.id.as_str())
    }

    /// Active mode option for the given `read_only` flag.
    pub fn active_option(&self, read_only: bool) -> Option<&ModeOption> {
        if read_only {
            self.read_only_option.as_ref()
        } else {
            self.write_option.as_ref()
        }
    }

    /// What a connection starts or contacts, as plain text for review.
    pub fn runs(&self, read_only: bool) -> String {
        if self.transport == Transport::None {
            return String::new();
        }
        let option = self.active_option(read_only);
        match &self.server {
            Some(ServerTemplate::Stdio { command, args, .. }) => {
                let mut parts = Vec::with_capacity(1 + args.len());
                parts.push(command.as_str());
                for a in args {
                    parts.push(a.as_str());
                }
                if let Some(opt_args) = option.and_then(|o| o.args.as_ref()) {
                    for a in opt_args {
                        parts.push(a.as_str());
                    }
                }
                parts.join(" ")
            }
            Some(ServerTemplate::Http { url, .. }) => option
                .and_then(|o| o.url.as_ref())
                .unwrap_or(url)
                .clone(),
            None => String::new(),
        }
    }

    /// Slot names of every secret field on this service.
    pub fn secret_slots(&self) -> Vec<String> {
        self.fields
            .iter()
            .filter(|f| f.secret)
            .map(|f| f.slot.clone())
            .collect()
    }

    /// Local programs required on this computer to run this service (e.g. `["node"]`, `["uv"]`, `["python"]`).
    pub fn needs(&self) -> &[String] {
        &self.requires
    }

    /// How this service is reached for the given `read_only` flag.
    pub fn reach(&self, read_only: bool) -> ServiceReach {
        if self.transport == Transport::None {
            return ServiceReach::NotAToolServer;
        }
        let option = self.active_option(read_only);
        match &self.server {
            Some(ServerTemplate::Http { url, headers }) => {
                let mut merged_headers = headers.clone();
                if let Some(opt_headers) = option.and_then(|o| o.headers.as_ref()) {
                    for (k, v) in opt_headers {
                        merged_headers.insert(k.clone(), v.clone());
                    }
                }
                let final_url = option
                    .and_then(|o| o.url.as_ref())
                    .unwrap_or(url)
                    .clone();
                ServiceReach::Hosted {
                    url: final_url,
                    headers: merged_headers,
                }
            }
            Some(ServerTemplate::Stdio { command, args, env }) => {
                let mut merged_args = args.clone();
                if let Some(opt_args) = option.and_then(|o| o.args.as_ref()) {
                    merged_args.extend(opt_args.iter().cloned());
                }
                let mut merged_env = env.clone();
                if let Some(opt_env) = option.and_then(|o| o.env.as_ref()) {
                    for (k, v) in opt_env {
                        merged_env.insert(k.clone(), v.clone());
                    }
                }
                ServiceReach::Local {
                    command: command.clone(),
                    args: merged_args,
                    env: merged_env,
                    needs: self.requires.clone(),
                }
            }
            None => ServiceReach::NotAToolServer,
        }
    }

    /// Build the user-facing view of this service.
    pub fn view(&self) -> ServiceView {
        ServiceView {
            entry: self.clone(),
            read_only_enforced: self.read_only_enforced(),
            secret_slots: self.secret_slots(),
            runs: self.runs(true),
        }
    }
}

/// Service entry enriched with computed fields (`read_only_enforced`, `secret_slots`, `runs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceView {
    #[serde(flatten)]
    pub entry: ServiceEntry,
    pub read_only_enforced: bool,
    pub secret_slots: Vec<String>,
    pub runs: String,
}

/// A validated plugin service catalogue.
#[derive(Debug, Clone)]
pub struct Catalog {
    entries: Vec<ServiceEntry>,
    by_id: BTreeMap<String, usize>,
    /// How the same services are reached with a sign-in in the browser.
    signed_in: BTreeMap<String, ServiceEntry>,
}

impl Catalog {
    /// Load and validate the embedded default catalogue.
    pub fn default_shipped() -> Result<Self, Error> {
        let catalog = Self::from_json_str(DEFAULT_CATALOG_JSON)?;
        // Keep custom server definitions and other platforms untouched.
        #[cfg(target_os = "linux")]
        let catalog = linux_browsers::configure(catalog, linux_browsers::installed);
        let mut catalog = catalog;
        if let Some(blender) = catalog.entries.iter_mut().find(|e| e.id == "blender") {
            if !crate::adapter::MANAGED_BLENDER {
                blender.setup[0] = "Install uv and Git on this Intel Mac. For scene tools, install Blender 5.1 or newer.".into();
                blender.setup[2] = "Choose Save & Connect. On Intel Macs, uvx downloads and starts the server. Check uvx --version and git --version if the tools fail to load.".into();
            } else if crate::adapter::WINDOWS_ARM {
                blender.setup[0] = "Install uv, Git and Python 3.12 or newer on Windows ARM64. For scene tools, install Blender 5.1 or newer.".into();
            }
        }
        Ok(catalog)
    }

    /// Load and validate a catalogue from a JSON string.
    pub fn from_json_str(raw: &str) -> Result<Self, Error> {
        Self::from_json_str_with_native_root(raw, None)
    }

    /// Load and validate a catalogue from a JSON string, optionally checking
    /// that any `command == "python"` native script exists under `native_root/native_plugins`.
    pub fn from_json_str_with_native_root(
        raw: &str,
        native_root: Option<&Path>,
    ) -> Result<Self, Error> {
        let data: Value = serde_json::from_str(raw).map_err(|_| Error::bad_catalog())?;
        let obj = data.as_object().ok_or_else(Error::bad_catalog)?;
        let schema = obj
            .get("schema")
            .and_then(|v| v.as_i64())
            .ok_or_else(Error::bad_catalog)?;
        need(schema == 1)?;
        let services = obj
            .get("services")
            .and_then(|v| v.as_array())
            .ok_or_else(Error::bad_catalog)?;

        let mut entries = Vec::with_capacity(services.len());
        let mut by_id = BTreeMap::new();
        for raw_entry in services {
            check_entry(raw_entry, native_root)?;
            let entry: ServiceEntry =
                serde_json::from_value(raw_entry.clone()).map_err(|_| Error::bad_catalog())?;
            need(!by_id.contains_key(&entry.id))?;
            by_id.insert(entry.id.clone(), entries.len());
            entries.push(entry);
        }
        let signed_in = entries.iter().filter_map(|e| Some((e.id.clone(), e.signed_in()?))).collect();
        Ok(Self { entries, by_id, signed_in })
    }

    /// Add the servers the person set up. A shipped plugin always wins over one with the same id.
    pub(crate) fn with_own(mut self, services: Vec<ServiceEntry>) -> Self {
        for entry in services {
            if !self.by_id.contains_key(&entry.id) {
                self.by_id.insert(entry.id.clone(), self.entries.len());
                self.entries.push(entry);
            }
        }
        self
    }

    /// Load and validate a catalogue from a JSON file on disk.
    pub fn from_file(path: &Path) -> Result<Self, Error> {
        let raw = std::fs::read_to_string(path).map_err(|_| Error::bad_catalog())?;
        Self::from_json_str(&raw)
    }

    /// All services in catalogue order as user-facing views.
    pub fn services(&self) -> Vec<ServiceView> {
        self.entries.iter().map(ServiceEntry::view).collect()
    }

    /// All validated service entries in catalogue order.
    pub fn entries(&self) -> &[ServiceEntry] {
        &self.entries
    }

    /// Look up one service by ID.
    pub fn get(&self, id: &str) -> Option<&ServiceEntry> {
        self.by_id.get(id).map(|&idx| &self.entries[idx])
    }

    /// The entry an account works with. One with a sign-in in the browser has no key and no
    /// program to start, so read an account's server, fields and needs from here.
    pub fn for_account(&self, service: &str, signed_in: bool) -> Option<&ServiceEntry> {
        self.signed_in.get(service).filter(|_| signed_in).or_else(|| self.get(service))
    }
}

// ---------------------------------------------------------------------------
// Validation helpers (1:1 port of integrations.py checks)
// ---------------------------------------------------------------------------

fn need(ok: bool) -> Result<(), Error> {
    if ok {
        Ok(())
    } else {
        Err(Error::bad_catalog())
    }
}

/// True for Unicode General Category `C` (Cc control, Cf format, Co private use).
pub(crate) fn is_unicode_control(c: char) -> bool {
    if c.is_control() {
        return true;
    }
    let cp = c as u32;
    matches!(
        cp,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0xE000..=0xF8FF
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
            | 0xF0000..=0xFFFFD
            | 0x100000..=0x10FFFD
    )
}

/// Strip Unicode category `C` characters and truncate to `limit` Unicode scalar values.
pub(crate) fn clean_text(value: &str, limit: usize) -> String {
    value
        .chars()
        .filter(|&c| !is_unicode_control(c))
        .take(limit)
        .collect()
}

fn check_text(value: Option<&Value>, limit: usize, allow_empty: bool) -> Result<(), Error> {
    let s = value.and_then(Value::as_str).ok_or_else(Error::bad_catalog)?;
    let count = s.chars().count();
    need(count <= limit && (allow_empty || !s.trim().is_empty()))?;
    need(!s.chars().any(is_unicode_control))
}

pub(crate) fn is_service_id(s: &str) -> bool {
    if s.is_empty() || s.len() > 32 {
        return false;
    }
    s.split('-')
        .all(|seg| !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

pub(crate) fn is_account_id(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(crate) fn is_slot(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return false;
    }
    bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub(crate) fn is_env_key(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    bytes[0].is_ascii_uppercase()
        && bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

pub(crate) fn is_header_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The plugin may run from a project folder with an unrelated Eva on PATH.
/// Use only the companion CLI installed beside this executable.
pub(crate) fn bundled_command(command: &str) -> String {
    if command != "eva" {
        return command.to_owned();
    }
    let exe = format!("eva{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .map(|path| path.with_file_name(exe).to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(crate) fn is_native_script(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("native_plugins/") else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".py") else {
        return false;
    };
    !stem.is_empty()
        && stem
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn is_abs_command(cmd: &str) -> bool {
    if Path::new(cmd).is_absolute() {
        return true;
    }
    // Also recognise Windows drive-letter paths (e.g. C:\...) on POSIX.
    let bytes = cmd.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/')
}

pub(crate) fn is_host(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 253 {
        return false;
    }
    if bytes.len() == 1 {
        return bytes[0].is_ascii_alphanumeric();
    }
    bytes[0].is_ascii_alphanumeric()
        && bytes[bytes.len() - 1].is_ascii_alphanumeric()
        && bytes[1..bytes.len() - 1]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

pub(crate) fn is_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if local.is_empty() || local.len() > 64 {
        return false;
    }
    if !local
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-'))
    {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    labels.iter().all(|lbl| {
        !lbl.is_empty()
            && lbl.len() <= 63
            && lbl.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

pub(crate) fn is_text_value(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b' ' | b'_'
                        | b'.'
                        | b','
                        | b':'
                        | b'/'
                        | b'@'
                        | b'='
                        | b'+'
                        | b'#'
                        | b'~'
                        | b'['
                        | b']'
                        | b'-'
                )
        })
}

pub(crate) fn is_port_number(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || bytes.len() > 6 {
        return false;
    }
    if !(b'1'..=b'9').contains(&bytes[0]) || !bytes[1..].iter().all(|b| b.is_ascii_digit()) {
        return false;
    }
    s.parse::<u32>().is_ok_and(|n| (1..=65535).contains(&n))
}

/// A full path to an installed program or file, with no `..` segment.
pub fn is_local_path(value: &str) -> bool {
    let rest = if let Some(r) = value.strip_prefix('/') {
        r
    } else if let Some(r) = value.strip_prefix("~/") {
        r
    } else if value.len() >= 3
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value.as_bytes()[1] == b':'
        && value.as_bytes()[2] == b'\\'
    {
        &value[3..]
    } else {
        let mut matched = None;
        for var in LOCAL_VARS {
            let prefix = format!("%{var}%\\");
            if let Some(r) = value.strip_prefix(&prefix) {
                matched = Some(r);
                break;
            }
        }
        match matched {
            Some(r) => r,
            None => return false,
        }
    };
    if rest.is_empty() || rest.len() > 250 {
        return false;
    }
    if !rest.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(b, b' ' | b'_' | b'.' | b'+' | b'\\' | b'/' | b'-')
    }) {
        return false;
    }
    !value.split(['/', '\\']).any(|seg| seg == "..")
}

/// Expand `~/` or `%LOCALAPPDATA%\`-style prefix without invoking a shell.
pub fn expand_local_path(
    value: &str,
    env_lookup: &dyn Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Option<String> {
    if !is_local_path(value) {
        return None;
    }
    if let Some(rest) = value.strip_prefix("~/") {
        let base = home
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| env_lookup("HOME"))
            .or_else(|| env_lookup("USERPROFILE"))?;
        let trimmed = base.trim_end_matches(['/', '\\']);
        return Some(format!("{trimmed}/{rest}"));
    }
    for var in LOCAL_VARS {
        let prefix = format!("%{var}%\\");
        if let Some(rest) = value.strip_prefix(&prefix) {
            let base = env_lookup(var)?;
            if base.is_empty()
                || base
                    .bytes()
                    .any(|b| matches!(b, 0 | b'\r' | b'\n' | b'%' | b'"'))
            {
                return None;
            }
            let trimmed = base.trim_end_matches('\\');
            return Some(format!("{trimmed}\\{rest}"));
        }
    }
    Some(value.to_string())
}

pub(crate) fn url_ok(url: &str) -> bool {
    if url.is_empty() || url.len() > 300 {
        return false;
    }
    if !url.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'.' | b'_' | b'~' | b':' | b'/' | b'@' | b'=' | b'+' | b',' | b'%' | b'-'
            )
    }) {
        return false;
    }
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    let host = parsed.host_str().unwrap_or("");
    let scheme_ok = parsed.scheme() == "https"
        || (parsed.scheme() == "http" && LOOPBACK.contains(&host));
    scheme_ok
        && is_host(host)
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.query().is_none()
        && parsed.fragment().is_none()
}

pub(crate) fn placeholder_slot(text: &str) -> Option<&str> {
    let inner = text.strip_prefix('{')?.strip_suffix('}')?;
    if is_slot(inner) {
        Some(inner)
    } else {
        None
    }
}

pub(crate) fn bearer_slot(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("Bearer ")?;
    placeholder_slot(rest)
}

pub(crate) fn field_ok(kind: FieldKind, value: &str) -> bool {
    if value.chars().count() > 300 {
        return false;
    }
    match kind {
        FieldKind::Url => url_ok(value),
        FieldKind::Path => is_local_path(value),
        FieldKind::Text => is_text_value(value),
        FieldKind::Email => is_email(value),
        FieldKind::Host => is_host(value),
        FieldKind::Number => is_port_number(value),
    }
}

pub(crate) fn secret_ok(value: &str) -> bool {
    let len = value.chars().count();
    (4..=crate::MAX_SECRET).contains(&len)
        && !value.chars().any(|c| (c as u32) < 32 || (c as u32) == 127)
        && !value.starts_with(crate::SPLIT_MARK)
}

fn check_option(
    option: &Value,
    transport: &str,
    writing: bool,
) -> Result<(), Error> {
    if option.is_null() {
        return need(!writing);
    }
    let obj = option.as_object().ok_or_else(Error::bad_catalog)?;
    let option_keys: BTreeSet<&str> = OPTION_KEYS.iter().copied().collect();
    need(obj.keys().all(|k| option_keys.contains(k.as_str())))?;
    need(writing || obj.contains_key("note"))?;
    if let Some(note) = obj.get("note") {
        check_text(Some(note), 240, false)?;
    }
    let stdio = transport == "stdio";
    need(stdio || (!obj.contains_key("args") && !obj.contains_key("env")))?;
    need(!stdio || (!obj.contains_key("url") && !obj.contains_key("headers")))?;
    if let Some(args) = obj.get("args") {
        let arr = args.as_array().ok_or_else(Error::bad_catalog)?;
        for arg in arr {
            check_text(Some(arg), 200, false)?;
        }
    }
    if let Some(url) = obj.get("url") {
        let s = url.as_str().ok_or_else(Error::bad_catalog)?;
        need(url_ok(s))?;
    }
    for (table, is_env) in [("env", true), ("headers", false)] {
        if let Some(values) = obj.get(table) {
            let map = values.as_object().ok_or_else(Error::bad_catalog)?;
            for (k, v) in map {
                need(if is_env { is_env_key(k) } else { is_header_name(k) })?;
                check_text(Some(v), 200, false)?;
                let s = v.as_str().ok_or_else(Error::bad_catalog)?;
                need(!s.contains('{'))?;
            }
        }
    }
    Ok(())
}

fn check_server(
    entry: &serde_json::Map<String, Value>,
    transport: &str,
    slots: &BTreeMap<String, bool>,
    native_root: Option<&Path>,
) -> Result<(), Error> {
    let server = entry.get("server").ok_or_else(Error::bad_catalog)?;
    if transport == "none" {
        return need(server.is_null());
    }
    let obj = server.as_object().ok_or_else(Error::bad_catalog)?;
    let mut used = BTreeSet::new();
    if transport == "stdio" {
        need(
            obj.keys()
                .all(|k| matches!(k.as_str(), "command" | "args" | "env")),
        )?;
        let command = obj
            .get("command")
            .and_then(Value::as_str)
            .ok_or_else(Error::bad_catalog)?;
        if command == "eva" {
            let args = obj.get("args");
            let github = entry.get("id").and_then(Value::as_str) == Some("github-cli")
                && args == Some(&serde_json::json!(["mcp", "github"]))
                && obj.get("env") == Some(&serde_json::json!({
                    "EVA_GITHUB_LOGIN": "{login}", "EVA_GITHUB_REPOSITORY": "{repository}"
                }));
            let notion = entry.get("id").and_then(Value::as_str) == Some("notion-cli")
                && args == Some(&serde_json::json!(["mcp", "notion"]))
                && obj.get("env") == Some(&serde_json::json!({
                    "EVA_NOTION_WORKSPACE": "{workspace_id}",
                    "EVA_NOTION_CONNECTION": "{connection_id}",
                    "EVA_NOTION_PAGE": "{page_id}"
                }));
            let neptune = entry.get("id").and_then(Value::as_str) == Some("neptune-memory")
                && args == Some(&serde_json::json!(["mcp", "neptune"]))
                && obj.get("env") == Some(&serde_json::json!({"EVA_NEPTUNE_GRAPH":"{graph}"}));
            let firecrawl = entry.get("id").and_then(Value::as_str) == Some("firecrawl-local")
                && args == Some(&serde_json::json!(["mcp", "firecrawl-local"]))
                && obj.get("env") == Some(&serde_json::json!({}));
            let inbox = entry.get("id").and_then(Value::as_str).is_some_and(|id| {
                let env = match id {
                    "gmail-read" | "outlook-read" => serde_json::json!({"EVA_INBOX_SECRET":"{grant}"}),
                    "gmail-imap-read" | "icloud-read" => serde_json::json!({"EVA_INBOX_USER":"{username}","EVA_INBOX_SECRET":"{password}"}),
                    _ => return false,
                };
                args == Some(&serde_json::json!(["mcp","inbox",id])) && obj.get("env") == Some(&env)
            });
            need(github || notion || neptune || firecrawl || inbox || args == Some(&serde_json::json!(["mcp", "browser"])))?;
        } else {
            need(PROGRAMS.contains(&command) || is_abs_command(command))?;
        }
        let args = match obj.get("args") {
            Some(v) => v.as_array().ok_or_else(Error::bad_catalog)?.as_slice(),
            None => &[],
        };
        need(args.len() <= 32)?;
        if command == "python" {
            let first = args
                .first()
                .and_then(Value::as_str)
                .ok_or_else(Error::bad_catalog)?;
            need(is_native_script(first))?;
            if let Some(root) = native_root {
                let expected_dir = root
                    .join("native_plugins")
                    .canonicalize()
                    .map_err(|_| Error::bad_catalog())?;
                let script = root
                    .join(first)
                    .canonicalize()
                    .map_err(|_| Error::bad_catalog())?;
                need(script.parent() == Some(expected_dir.as_path()) && script.is_file())?;
            }
        }
        for arg in args {
            check_text(Some(arg), 300, false)?;
            let s = arg.as_str().ok_or_else(Error::bad_catalog)?;
            need(!s.contains('{'))?;
        }
        if let Some(values) = obj.get("env") {
            let map = values.as_object().ok_or_else(Error::bad_catalog)?;
            need(map.len() <= 24)?;
            for (k, v) in map {
                need(is_env_key(k))?;
                let s = v.as_str().ok_or_else(Error::bad_catalog)?;
                if let Some(slot) = placeholder_slot(s) {
                    need(slots.contains_key(slot))?;
                    used.insert(slot.to_string());
                } else {
                    check_text(Some(v), 300, false)?;
                    need(!s.contains('{'))?;
                }
            }
        }
    } else {
        need(obj.keys().all(|k| matches!(k.as_str(), "url" | "headers")))?;
        let url = obj
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(Error::bad_catalog)?;
        // Only this preset may use a fixed query to limit Exa to web search.
        if entry.get("id").and_then(Value::as_str) == Some("free-search") {
            need(url == "https://mcp.exa.ai/mcp?tools=web_search_exa")?;
        } else {
            need(url_ok(url))?;
        }
        if let Some(values) = obj.get("headers") {
            let map = values.as_object().ok_or_else(Error::bad_catalog)?;
            need(map.len() <= 8)?;
            for (header, v) in map {
                need(is_header_name(header))?;
                let s = v.as_str().ok_or_else(Error::bad_catalog)?;
                let slot = if header == "Authorization" {
                    bearer_slot(s).or_else(|| placeholder_slot(s))
                } else {
                    placeholder_slot(s)
                };
                if let Some(slot) = slot {
                    need(slots.get(slot).copied() == Some(true))?;
                    used.insert(slot.to_string());
                } else {
                    check_text(Some(v), 300, false)?;
                    need(!s.contains('{'))?;
                }
            }
        }
    }
    let expected: BTreeSet<String> = slots.keys().cloned().collect();
    need(used == expected)
}

fn check_entry(raw: &Value, native_root: Option<&Path>) -> Result<(), Error> {
    let obj = raw.as_object().ok_or_else(Error::bad_catalog)?;
    let required_keys: BTreeSet<&str> = ENTRY_KEYS.iter().copied().collect();
    let allowed_keys: BTreeSet<&str> = ENTRY_KEYS
        .iter()
        .chain(OPTIONAL_KEYS.iter())
        .copied()
        .collect();
    need(required_keys.iter().all(|k| obj.contains_key(*k)))?;
    need(obj.keys().all(|k| allowed_keys.contains(k.as_str())))?;

    let ident = obj
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(Error::bad_catalog)?;
    need(is_service_id(ident))?;

    for (key, limit) in [
        ("label", 60),
        ("category", 24),
        ("publisher", 60),
        ("summary", 200),
    ] {
        check_text(obj.get(key), limit, false)?;
    }
    for (key, limit) in [("scopes_note", 240), ("network", 200), ("warning", 200)] {
        check_text(obj.get(key), limit, true)?;
    }
    check_text(obj.get("licence"), 60, false)?;
    check_text(obj.get("version"), 40, false)?;

    let transport = obj
        .get("transport")
        .and_then(Value::as_str)
        .ok_or_else(Error::bad_catalog)?;
    let auth = obj
        .get("auth")
        .and_then(Value::as_str)
        .ok_or_else(Error::bad_catalog)?;
    need(TRANSPORTS.contains(&transport) && AUTHS.contains(&auth))?;
    need(obj.get("triggers").and_then(Value::as_bool).is_some())?;
    let docs_url = obj
        .get("docs_url")
        .and_then(Value::as_str)
        .ok_or_else(Error::bad_catalog)?;
    need(url_ok(docs_url))?;

    let requires = obj
        .get("requires")
        .and_then(Value::as_array)
        .ok_or_else(Error::bad_catalog)?;
    for req in requires {
        let s = req.as_str().ok_or_else(Error::bad_catalog)?;
        need(REQUIRES.contains(&s))?;
    }

    let setup = obj
        .get("setup")
        .and_then(Value::as_array)
        .ok_or_else(Error::bad_catalog)?;
    need((1..=8).contains(&setup.len()))?;
    for step in setup {
        check_text(Some(step), 300, false)?;
    }

    let fields = obj
        .get("fields")
        .and_then(Value::as_array)
        .ok_or_else(Error::bad_catalog)?;
    need(fields.len() <= 12)?;
    let field_req: BTreeSet<&str> = FIELD_KEYS.iter().copied().collect();
    let mut slots: BTreeMap<String, bool> = BTreeMap::new();
    for raw_field in fields {
        let fobj = raw_field.as_object().ok_or_else(Error::bad_catalog)?;
        need(field_req.iter().all(|k| fobj.contains_key(*k)))?;
        need(
            fobj.keys()
                .all(|k| field_req.contains(k.as_str()) || k == "default"),
        )?;
        let slot = fobj
            .get("slot")
            .and_then(Value::as_str)
            .ok_or_else(Error::bad_catalog)?;
        need(is_slot(slot) && !slots.contains_key(slot))?;
        let secret = fobj
            .get("secret")
            .and_then(Value::as_bool)
            .ok_or_else(Error::bad_catalog)?;
        need(fobj.get("required").and_then(Value::as_bool).is_some())?;
        let kind_str = fobj
            .get("kind")
            .and_then(Value::as_str)
            .ok_or_else(Error::bad_catalog)?;
        need(FIELD_KINDS.contains(&kind_str) && (!secret || kind_str == "text"))?;
        check_text(fobj.get("label"), 60, false)?;
        check_text(fobj.get("help"), 200, false)?;
        check_text(fobj.get("placeholder"), 80, true)?;
        if let Some(default) = fobj.get("default") {
            let def_str = default.as_str().ok_or_else(Error::bad_catalog)?;
            let kind: FieldKind =
                serde_json::from_value(Value::String(kind_str.to_string()))
                    .map_err(|_| Error::bad_catalog())?;
            need(!secret && field_ok(kind, def_str))?;
        }
        slots.insert(slot.to_string(), secret);
    }

    let empty_slots = BTreeMap::new();
    let server_slots = if transport != "none" {
        &slots
    } else {
        &empty_slots
    };
    check_server(obj, transport, server_slots, native_root)?;

    let ro = obj.get("read_only_option").ok_or_else(Error::bad_catalog)?;
    check_option(ro, transport, false)?;

    if let Some(wo) = obj.get("write_option") {
        check_option(wo, transport, true)?;
        if let Some(wobj) = wo.as_object() {
            need(!wobj.contains_key("note"))?;
        }
    }

    if let Some(address) = obj.get("sign_in") {
        need(transport != "none" && address.as_str().is_some_and(url_ok))?;
    }

    if let Some(login) = obj.get("login") {
        let arr = login.as_array().ok_or_else(Error::bad_catalog)?;
        let first = arr
            .first()
            .and_then(Value::as_str)
            .ok_or_else(Error::bad_catalog)?;
        need(PROGRAMS.contains(&first))?;
        for part in arr {
            check_text(Some(part), 200, false)?;
        }
    }
    Ok(())
}

/// Helper used by tests / internal code to inspect ErrorKind.
#[allow(dead_code)]
fn _assert_error_kind(_: ErrorKind) {}

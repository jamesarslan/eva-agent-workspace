//! What this computer has, as one JSON shape per answer for every interface.
//!
//! # JSON response shapes for `/api/local/*`
//!
//! Every report carries a UTC RFC 3339 `checked_at` timestamp and uses `snake_case` field names.
//!
//! ## `GET /api/local/machines` ([`MachinesReport`])
//!
//! Attached machines from `eva-machines` (`Machines::list`). Each machine carries its optional
//! SSH `port` when one is set, and `last_check` comes from the persisted `LastCheck` stored in
//! `machine-systems.json` so it survives daemon restarts.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "add_command": "eva machines add <name> <user@host>",
//!   "machines": [
//!     {
//!       "name": "gpu-box",
//!       "target": "user@192.0.2.10",
//!       "address": "192.0.2.10",
//!       "user": "user",
//!       "port": 2222,
//!       "require_pq_kex": true,
//!       "pair_command": "eva machines pair gpu-box",
//!       "last_check": {
//!         "checked_at": "2026-12-04T00:00:00Z",
//!         "reachable": true,
//!         "kex_algorithm": "mlkem768x25519-sha256",
//!         "pq_kex": true
//!       },
//!       "system": "Fedora Linux 43",
//!       "os": "posix",
//!       "eva_version": "0.24.1"
//!     }
//!   ]
//! }
//! ```
//!
//! A failed check carries `error` and, when ssh gave one, a `cause` such as `no_answer`,
//! `ssh_off`, `name_not_found`, `sign_in`, `new_key`, `changed_key` or `paused`.
//!
//! ## `POST /api/local/machines/{name}/check` ([`MachineCheckReport`])
//!
//! Runs a live SSH check for one attached machine, persists its result via `eva-machines`, and
//! returns its fresh entry.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "machine": {
//!     "name": "gpu-box",
//!     "target": "user@192.0.2.10",
//!     "address": "192.0.2.10",
//!     "user": "user",
//!     "port": 2222,
//!     "require_pq_kex": true,
//!     "pair_command": "eva machines pair gpu-box",
//!     "last_check": {
//!       "checked_at": "2026-12-04T00:00:00Z",
//!       "reachable": true,
//!       "kex_algorithm": "mlkem768x25519-sha256",
//!       "pq_kex": true
//!     }
//!   }
//! }
//! ```
//!
//! ## `GET /api/local/plugins` ([`PluginsReport`])
//!
//! Plugin catalogue from `eva-plugins` (`PluginStore::list_plugins`) backed by the system
//! credential vault. Secret values are never read into the response; `key_state` reports
//! `"not_required"`, `"ready"`, `"needed"`, or `"unknown"` (when the vault cannot be reached).
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "plugins": [
//!     {
//!       "id": "github",
//!       "label": "GitHub",
//!       "category": "Code",
//!       "summary": "Read and work with repositories, issues and pull requests.",
//!       "added": true,
//!       "needs_key": false,
//!       "key_state": "ready"
//!     }
//!   ]
//! }
//! ```
//!
//! ## `GET /api/local/kits` ([`KitsReport`])
//!
//! Bundled starter kits from `eva-kits`, including each kit's skills and one-line descriptions.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "kits": [
//!     {
//!       "id": "general",
//!       "name": "General",
//!       "summary": "A plain starting setup for everyday coding.",
//!       "skills": [
//!         {
//!           "name": "review",
//!           "description": "Review a change before it lands."
//!         }
//!       ]
//!     }
//!   ]
//! }
//! ```
//!
//! ## `GET /api/local/kits/suggest?folder=<path>` ([`KitSuggestionReport`])
//!
//! Starter kit suggestion for an existing folder on disk.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "folder": "/home/user/demo-repo",
//!   "suggested": "web",
//!   "alternatives": ["general"],
//!   "evidence": {
//!     "web": ["package.json"]
//!   },
//!   "scanned": 12,
//!   "truncated": false
//! }
//! ```
//!
//! ## `GET /api/local/sessions?folder=<path>&limit=<n>` ([`SessionsReport`])
//!
//! Recent sessions of other coding tools for an existing folder from `eva-sessions`.
//! Titles and turn counts only; message text is never included.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "folder": "/home/user/demo-repo",
//!   "sessions": [
//!     {
//!       "id": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
//!       "tool": "Claude Code",
//!       "title": "Fix build script",
//!       "when": "2026-12-04T00:00:00Z",
//!       "turns": 6
//!     }
//!   ]
//! }
//! ```
//!
//! ## `POST /api/local/sessions/carry` ([`CarrySessionReport`])
//!
//! Carries an earlier session listed by `GET /api/local/sessions` over into an Eva session using
//! `eva-sessions`. Calling it twice for the same session returns the same Eva session.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "id": "carry-0123456789abcdef0123456789abcdef",
//!   "source_tool": "Claude Code",
//!   "source_id": "sess-123",
//!   "source_title": "Fix build script",
//!   "folder": "/home/user/demo-repo",
//!   "message_count": 3,
//!   "continue_command": "eva chat --session carry-0123456789abcdef0123456789abcdef"
//! }
//! ```
//!
//! ## `GET /api/local/lanes` ([`LanesReport`])
//!
//! Configured model lanes in failover order with a quick reachability check each, cached like
//! the other local reports. Keys, tokens, and full remote server addresses are never included;
//! for remote HTTP servers only the host is shown.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "lanes": [
//!     {
//!       "id": "local_gpu",
//!       "label": "Local GPU",
//!       "kind": "OpenAI-compatible server",
//!       "enabled": true,
//!       "read_only": false,
//!       "host": "127.0.0.1",
//!       "reachable": true,
//!       "needs_reauth": false,
//!       "detail": "reachable"
//!     }
//!   ]
//! }
//! ```
//!
//! ## `GET /api/local/packs` ([`PacksReport`])
//!
//! Built-in use-case packs from `eva-packs` with plain-language needs, current installation
//! state on this computer (`"not_set_up"`, `"partly_set_up"` with `missing` sentences, or
//! `"ready"`), and download size before setting up. Never fetches from the network.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "packs": [
//!     {
//!       "id": "coding-helper",
//!       "name": "Coding helper",
//!       "summary": "Help with reading code, writing changes, and checking tests in your software projects. Eva sets up a local model suited to code along with web and Python starter helpers, and suggests optional developer connections.",
//!       "needs": [
//!         "About 6 GB of disk",
//!         "A graphics card with 8 GB of memory or more",
//!         "Node.js for the suggested plugins"
//!       ],
//!       "status": { "state": "not_set_up" },
//!       "download_bytes": 4800000000,
//!       "disk_bytes": 5200000000,
//!       "local_model": {
//!         "status": "selected",
//!         "pick_id": "qwen2.5-coder-7b-q4",
//!         "label": "Qwen 2.5 Coder 7B",
//!         "reason": "Fits comfortably in this computer's memory."
//!       }
//!     }
//!   ]
//! }
//! ```
//!
//! ## `GET /api/local/packs/{id}/plan` ([`PackPlanReport`])
//!
//! Hardware-aware setup plan for one pack (`?without_local_model=1` skips local model steps when
//! allowed). Lists each step in plain words with download and disk sizes, total download and disk
//! needed, and either the chosen model and one-sentence reason (`"selected"`) or the plain reason
//! nothing fits (`"no_fit"`). Never fetches from the network.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "pack_id": "coding-helper",
//!   "pack_name": "Coding helper",
//!   "steps": [
//!     {
//!       "id": "engine",
//!       "description": "Download and install the local model runner for this computer.",
//!       "download_bytes": 45000000,
//!       "disk_bytes": 135000000,
//!       "done": false
//!     },
//!     {
//!       "id": "model:qwen2.5-coder-7b-q4",
//!       "description": "Download local model Qwen 2.5 Coder 7B and verify its files.",
//!       "download_bytes": 4700000000,
//!       "disk_bytes": 4700000000,
//!       "done": false
//!     }
//!   ],
//!   "total_download_bytes": 4745000000,
//!   "total_disk_bytes": 4835000000,
//!   "free_disk_bytes": 120000000000,
//!   "local_model": {
//!     "status": "selected",
//!     "pick_id": "qwen2.5-coder-7b-q4",
//!     "label": "Qwen 2.5 Coder 7B",
//!     "reason": "Fits comfortably in this computer's memory."
//!   },
//!   "can_apply": true,
//!   "suggested_plugins": ["github", "context7"],
//!   "optional_services": []
//! }
//! ```
//!
//! ## `POST /api/local/packs/{id}/setup` ([`PackJobReport`], `202 Accepted`)
//!
//! Starts applying the pack's plan in the background (optional JSON body
//! `{"without_local_model": false}`) and returns the job identifier immediately. Only one setup
//! job runs at a time; starting a second while one is active returns `409 Conflict` with a plain
//! sentence. Downloads go through `eva-packs`' verified download paths only.
//!
//! ## `GET /api/local/packs/jobs/{job}` ([`PackJobReport`])
//!
//! Polls an in-memory setup job. `state` is `"waiting"`, `"running"`, `"done"`, `"stopped"`, or
//! `"failed"`. After a daemon restart, in-memory jobs are gone (`404 Not Found`) and
//! `GET /api/local/packs` shows any half-finished pack as `"partly_set_up"`.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "job_id": "pack-job-1",
//!   "pack_id": "coding-helper",
//!   "pack_name": "Coding helper",
//!   "state": "running",
//!   "cancel_requested": false,
//!   "current_step": "Download local model Qwen 2.5 Coder 7B and verify its files.",
//!   "step_index": 2,
//!   "step_count": 4,
//!   "phase": "downloading",
//!   "message": "Downloading model file",
//!   "current_done_bytes": 1200000000,
//!   "current_total_bytes": 4700000000,
//!   "overall_done_bytes": 1245000000,
//!   "overall_total_bytes": 4745000000,
//!   "progress_text": "Downloading the model: 1.2 GB of 4.7 GB",
//!   "seconds_left": 140
//! }
//! ```
//!
//! ## `POST /api/local/packs/jobs/{job}/stop` ([`PackJobReport`])
//!
//! Requests a clean stop for a running setup job and returns its current snapshot. Once stopped,
//! calling `POST /api/local/packs/{id}/setup` again continues from where it stopped.
//!
//! ## `DELETE /api/local/packs/{id}` ([`PackRemoveReport`])
//!
//! Removes a pack from `packs.json`, deleting only files no other installed pack still needs, and
//! reports both removed files and files kept because another pack needs them.
//!
//! ```json
//! {
//!   "checked_at": "2026-12-04T00:00:00Z",
//!   "pack_id": "coding-helper",
//!   "was_installed": true,
//!   "removed_files": ["/home/user/.eva/kits/web/AGENTS.md"],
//!   "kept_shared_files": ["/home/user/.eva/models/example--model/model.gguf"],
//!   "kept_shared": [
//!     {
//!       "file": "/home/user/.eva/models/example--model/model.gguf",
//!       "used_by": [{ "id": "private-chat", "name": "Private chat on this computer" }]
//!     }
//!   ]
//! }
//! ```
#![forbid(unsafe_code)]

pub mod packs;
pub mod presets;
pub mod sandbox;
pub mod server_models;
pub mod windows_install;
#[cfg(windows)]
pub mod windows_projects;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

pub use eva_packs::{ExistingLocalModel, PackHost, PackOptions, RealPackHost};
pub use eva_plugins::{
    ChainedVault as ChainedPluginsVault, FileVault as FilePluginsVault,
    UnavailableVault as UnavailablePluginsVault, Vault as PluginsVault,
    VaultError as PluginsVaultError,
};
pub use eva_sessions::Env as SessionsEnv;
pub use packs::{
    pack_plan_with, packs_with, plain_pack_needs, remove_pack_with, LocalKeptSharedFile,
    LocalPack, LocalPackModel, LocalPackRef, LocalPackStatus, LocalPackStep, PackJobManager,
    PackJobReport, PackJobState, PackPlanReport, PackRemoveReport, PackSetupContext, PacksReport,
};
pub use presets::{
    build_presets_report, discover_presets, inspect_freehand_presets,
    parse_freehand_config_metadata, parse_omp_capabilities, parse_omp_preset_names,
    parse_omp_presets, probe_omp_capabilities, FreehandConnectionMeta, FreehandPresetsInfo,
    HarnessPreset, OmpCapabilities, OmpPreset, PresetsReport,
};
pub use sandbox::{
    build_sandbox_argv, build_seatbelt_profile, detect_sandbox_backend, detect_sandbox_backend_for,
    wrap_command_in_sandbox, wrap_command_in_sandbox_for, SandboxBackend, SandboxStatus,
    WINDOWS_UNAVAILABLE_REASON,
};

/// Default time-to-live for cached slow local probes (`doctor`, `servers`, `machines`, `plugins`, `kits`, `lanes`).
pub const DEFAULT_CACHE_TTL: Duration = Duration::from_secs(30);

/// One-line terminal command shown to attach a new machine.
pub const ADD_MACHINE_COMMAND: &str = "eva machines add <name> <user@host>";

/// Default maximum number of earlier sessions returned by [`sessions`].
pub const DEFAULT_SESSIONS_LIMIT: usize = 20;

/// Hard upper bound on the `limit` accepted by [`sessions`].
pub const MAX_SESSIONS_LIMIT: usize = 100;

/// Error returned by fallible `eva-local` inspections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalError {
    Doctor(eva_doctor::DoctorError),
    Catalog(eva_catalog::CatalogError),
    Machine(eva_machines::MachineError),
    Plugins(eva_plugins::Error),
    Kits(eva_kits::KitError),
    Sessions(eva_sessions::SessionError),
    Packs(eva_packs::PackError),
    NotFound(String),
    BadRequest(String),
    Conflict(String),
}

impl fmt::Display for LocalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Doctor(err) => err.fmt(f),
            Self::Catalog(err) => err.fmt(f),
            Self::Machine(err) => err.fmt(f),
            Self::Plugins(err) => err.fmt(f),
            Self::Kits(err) => err.fmt(f),
            Self::Sessions(err) => err.fmt(f),
            Self::Packs(err) => err.fmt(f),
            Self::NotFound(msg) | Self::BadRequest(msg) | Self::Conflict(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for LocalError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Doctor(err) => Some(err),
            Self::Catalog(err) => Some(err),
            Self::Machine(err) => Some(err),
            Self::Plugins(err) => Some(err),
            Self::Kits(err) => Some(err),
            Self::Sessions(err) => Some(err),
            Self::Packs(err) => Some(err),
            Self::NotFound(_) | Self::BadRequest(_) | Self::Conflict(_) => None,
        }
    }
}

impl From<eva_packs::PackError> for LocalError {
    fn from(err: eva_packs::PackError) -> Self {
        match err {
            eva_packs::PackError::UnknownPack(id) => {
                Self::NotFound(format!("Unknown pack '{id}'."))
            }
            eva_packs::PackError::Refused(msg) => Self::BadRequest(msg),
            other => Self::Packs(other),
        }
    }
}

impl From<eva_sessions::SessionError> for LocalError {
    fn from(err: eva_sessions::SessionError) -> Self {
        Self::Sessions(err)
    }
}

impl From<eva_doctor::DoctorError> for LocalError {
    fn from(err: eva_doctor::DoctorError) -> Self {
        Self::Doctor(err)
    }
}

impl From<eva_catalog::CatalogError> for LocalError {
    fn from(err: eva_catalog::CatalogError) -> Self {
        Self::Catalog(err)
    }
}

impl From<eva_machines::MachineError> for LocalError {
    fn from(err: eva_machines::MachineError) -> Self {
        Self::Machine(err)
    }
}

impl From<eva_plugins::Error> for LocalError {
    fn from(err: eva_plugins::Error) -> Self {
        Self::Plugins(err)
    }
}

impl From<eva_kits::KitError> for LocalError {
    fn from(err: eva_kits::KitError) -> Self {
        Self::Kits(err)
    }
}

/// Canonical JSON answer for environment health checks (`eva-doctor`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DoctorReport {
    pub checked_at: String,
    pub rows: Vec<eva_doctor::Row>,
    pub counts: eva_doctor::Counts,
}

/// Canonical JSON answer for detected local hardware (`eva-hardware`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HardwareReport {
    pub checked_at: String,
    pub hardware: eva_hardware::HardwareInfo,
}

/// Canonical JSON answer for running local model servers (`eva-endpoints`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServersReport {
    pub checked_at: String,
    pub endpoints: Vec<eva_endpoints::DescribedEndpoint>,
    pub hints: Vec<eva_endpoints::Hint>,
}

/// One built-in catalog entry paired with its on-disk installation state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalModel {
    #[serde(flatten)]
    pub entry: eva_catalog::CatalogEntry,
    pub installed: bool,
    pub model_path: String,
    pub have_bytes: u64,
    pub total_bytes: u64,
}

/// Canonical JSON answer for the built-in model catalog and on-disk status (`eva-catalog`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelsReport {
    pub checked_at: String,
    pub library: String,
    pub meta: eva_catalog::CatalogMeta,
    pub models: Vec<LocalModel>,
}

/// Canonical JSON answer for the recommended catalog model (`eva-recommend`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecommendationReport {
    pub checked_at: String,
    pub hardware: eva_recommend::Hardware,
    pub recommendation: eva_recommend::Recommendation,
    /// Per-variant estimates for the library, including entries outside the shortlist.
    #[serde(default)]
    pub fits: std::collections::BTreeMap<String, eva_recommend::Fit>,
}

/// Last known connection-check result for an attached machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineCheck {
    pub checked_at: String,
    pub reachable: Option<bool>,
    pub kex_algorithm: Option<String>,
    pub pq_kex: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why it failed, when ssh said so. A refused sign-in is not a computer that is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<eva_machines::Cause>,
}

/// One attached machine entry returned by `/api/local/machines`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineEntry {
    pub name: String,
    pub target: String,
    pub address: String,
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub require_pq_kex: bool,
    pub pair_command: String,
    pub last_check: Option<MachineCheck>,
    /// What the computer calls its system: "Fedora Linux 43".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// `posix` or `windows`, once known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<eva_machines::RemoteOs>,
    /// The version of the Eva there, when one was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eva_version: Option<String>,
    /// Where it answers now, when that is not where it was saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub now_at: Option<String>,
    /// What is wrong with it after its last check, and what to do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<eva_machines::Repair>,
}

/// Canonical JSON answer for attached machines (`eva-machines`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachinesReport {
    pub checked_at: String,
    pub add_command: String,
    pub machines: Vec<MachineEntry>,
}

/// Canonical JSON answer for `POST /api/local/machines/{name}/check`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineCheckReport {
    pub checked_at: String,
    pub machine: MachineEntry,
}

/// Vault key availability state for a plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKeyState {
    NotRequired,
    Ready,
    Needed,
    Unknown,
}

/// One catalog setting or secret slot advertised by a plugin service (never holds secret values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalPluginField {
    pub key: String,
    pub label: String,
    pub secret: bool,
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
}

/// One saved local account belonging to a plugin service (never holds secret values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalPluginAccount {
    pub id: String,
    /// Eligible for the one-time Native engine choice, before agent policy.
    #[serde(default)]
    pub can_add_native: bool,
    pub label: String,
    pub name: String,
    pub ready: bool,
    pub needs_key: bool,
    pub key_state: PluginKeyState,
    #[serde(default)]
    pub managed_browser: bool,
    pub read_only: bool,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    /// Explicitly shared subset of the saved approvals for the OMP Chat bridge.
    #[serde(default)]
    pub omp_chat_tools: Vec<String>,
    /// OMP discovery by Workbench in every trusted folder on this computer.
    #[serde(default)]
    pub omp_all_folders: bool,
    /// Separate, explicitly shared subset for the native Pi Chat bridge.
    #[serde(default)]
    pub pi_chat_tools: Vec<String>,
    #[serde(default)]
    pub codex_chat_tools: Vec<String>,
    #[serde(default)]
    pub claude_chat_tools: Vec<String>,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default)]
    pub enabled_harnesses: Vec<String>,
    /// Inherited FreeHand chat access does not enable project delivery.
    #[serde(default)]
    pub freehand_chat_only: bool,
    /// Filled by the daemon when the main assistant's plugin policy is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eva_allowed_by_config: Option<bool>,
    #[serde(default)]
    pub enabled_projects: Vec<String>,
    /// Switched off for every agent.
    #[serde(default)]
    pub paused: bool,
    /// The only agents or the only chat that may use it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_for: Option<eva_plugins::OnlyFor>,
    /// The last check, with the number of tools it listed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tested: Option<eva_plugins::TestedInfo>,
    /// The command or address behind it. A key in it shows as the name of its field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<String>,
    /// Connected with a sign-in in the browser, so it has no key to edit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub signed_in: bool,
}

/// Public setup information only. Never include a resolved command, headers or environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalPluginSetup {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub browser: Option<eva_plugins::BrowserSetup>,
    pub publisher: String,
    pub version: String,
    pub auth: eva_plugins::AuthKind,
    pub docs_url: String,
    pub network: String,
    pub scopes_note: String,
    pub warning: String,
    pub launcher: Option<String>,
    /// An owner can request a private, version-pinned adapter on account creation.
    #[serde(default)]
    pub installable: bool,
    /// A matching adapter was installed in this Eva home. No connection implied.
    #[serde(default)]
    pub installed: bool,
    pub missing_launcher: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launcher_docs_url: Option<String>,
    /// Application download or account dashboard. Always a fixed public URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_url: Option<String>,
    /// The browser viewing Eva may be running on a different device.
    #[serde(default)]
    pub host_os: String,
    pub login: Vec<String>,
}

/// The daemon applies this account policy before each engine’s own sharing choices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginAgentAccess {
    pub id: String,
    pub name: String,
    pub engine: String,
    pub enabled: bool,
    #[serde(default)]
    pub omp_read_only: bool,
    #[serde(default)]
    pub pi_read_only: bool,
    #[serde(default)]
    pub codex_read_only: bool,
    #[serde(default)]
    pub claude_read_only: bool,
    /// Eligibility outside Plan mode and sandboxed projects, before account policy.
    #[serde(default)]
    pub freehand_server_access: bool,
    pub policy_accounts: Vec<String>,
}

/// One plugin catalogue entry paired with its local account state (`eva-plugins`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalPlugin {
    pub id: String,
    pub label: String,
    pub category: String,
    pub summary: String,
    pub added: bool,
    pub needs_key: bool,
    pub key_state: PluginKeyState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default)]
    pub accounts: Vec<LocalPluginAccount>,
    #[serde(default)]
    pub fields: Vec<LocalPluginField>,
    #[serde(default)]
    pub setup_steps: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<LocalPluginSetup>,
    #[serde(default)]
    pub read_only_enforced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only_note: Option<String>,
    #[serde(default)]
    pub transport: String,
    /// The address at which a new account can sign in with the browser instead of a key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in: Option<String>,
}

/// Canonical JSON answer for the plugin catalogue (`eva-plugins`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginsReport {
    pub checked_at: String,
    pub plugins: Vec<LocalPlugin>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<PluginAgentAccess>,
}

/// One starter kit summary with its skills (`eva-kits`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalKit {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub skills: Vec<eva_kits::SkillSummary>,
}

/// Canonical JSON answer for bundled starter kits (`eva-kits`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitsReport {
    pub checked_at: String,
    pub kits: Vec<LocalKit>,
}

/// Canonical JSON answer for starter kit suggestions for a folder (`eva-kits`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitSuggestionReport {
    pub checked_at: String,
    pub folder: String,
    pub suggested: String,
    pub alternatives: Vec<String>,
    pub evidence: BTreeMap<String, Vec<String>>,
    pub scanned: usize,
    pub truncated: bool,
}

/// One earlier session summary from another tool (`eva-sessions`).
///
/// Contains metadata and turn count only — never message text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalSession {
    pub id: String,
    pub tool: String,
    pub title: String,
    pub when: String,
    pub turns: Option<usize>,
}

/// Canonical JSON answer for earlier sessions in a folder (`eva-sessions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionsReport {
    pub checked_at: String,
    pub folder: String,
    pub sessions: Vec<LocalSession>,
}

/// Canonical JSON answer for `POST /api/local/sessions/carry` (`eva-sessions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarrySessionReport {
    pub checked_at: String,
    pub id: String,
    pub source_tool: String,
    pub source_id: String,
    pub source_title: String,
    pub folder: String,
    pub message_count: usize,
    pub continue_command: String,
    /// The carried session on this computer. Never part of the answer.
    #[serde(skip)]
    pub file: PathBuf,
}

/// One configured model lane with its reachability status (`eva-router`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalLane {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub enabled: bool,
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    pub reachable: bool,
    pub needs_reauth: bool,
    pub detail: String,
}

/// Canonical JSON answer for configured model lanes (`eva-router`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanesReport {
    pub checked_at: String,
    pub lanes: Vec<LocalLane>,
}

fn checked_at_now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn unix_to_rfc3339(secs: u64) -> String {
    DateTime::<Utc>::from_timestamp(secs as i64, 0)
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true))
        .unwrap_or_else(|| secs.to_string())
}

/// One-line terminal command to pair an attached machine by name.
pub fn pair_machine_command(name: &str) -> String {
    format!("eva machines pair {}", eva_machines::shlex_quote(name))
}

/// Validate that `folder` is a non-empty path pointing to an existing directory on disk.
pub fn validate_existing_folder(folder: &str) -> Result<PathBuf, LocalError> {
    let trimmed = folder.trim();
    if trimmed.is_empty() {
        return Err(LocalError::BadRequest(
            "Choose an existing folder.".to_string(),
        ));
    }
    let path = PathBuf::from(trimmed);
    if !path.is_dir() {
        return Err(LocalError::BadRequest(
            "Choose an existing folder.".to_string(),
        ));
    }
    Ok(path)
}

/// Convert [`eva_hardware::HardwareInfo`] into the [`eva_recommend::Hardware`] input
/// expected by `eva-recommend`.
pub fn hardware_for_recommend(info: &eva_hardware::HardwareInfo) -> eva_recommend::Hardware {
    let backend = match info.backend {
        eva_hardware::Backend::Cuda => eva_recommend::Backend::Cuda,
        eva_hardware::Backend::Vulkan => eva_recommend::Backend::Vulkan,
        eva_hardware::Backend::Metal => eva_recommend::Backend::Metal,
        eva_hardware::Backend::Cpu => eva_recommend::Backend::Cpu,
    };
    let gpu_vendor = match info.gpu_vendor {
        eva_hardware::GpuVendor::None => None,
        vendor => Some(vendor.as_str().to_string()),
    };
    eva_recommend::Hardware {
        backend,
        ram_gib: info.ram_gib,
        memory_gib: info.memory_gib,
        free_gib: info.free_gib,
        working_set_gib: info.working_set_gib,
        gpu_vendor,
        unknown: info.unknown.clone(),
        notes: info.notes.clone(),
    }
}

fn default_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let raw = env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .or_else(|| env::var_os("HOME").filter(|v| !v.is_empty()));
    #[cfg(not(windows))]
    let raw = env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .or_else(|| env::var_os("USERPROFILE").filter(|v| !v.is_empty()));
    raw.map(PathBuf::from)
}

/// Resolve the default Eva data directory given explicit `EVA_HOME` and home folder inputs.
///
/// Order:
/// 1. `eva_home` when present and non-empty.
/// 2. `<home>/.eva-runtime` (matching `eva-daemon` and `eva-control`).
/// 3. Backward-compatible fallback to `<home>/.eva` when `<home>/.eva-runtime` has neither
///    `integrations.json` nor `machines.json` while `<home>/.eva` does.
pub fn resolve_default_data_dir(
    eva_home: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
) -> PathBuf {
    if let Some(dir) = eva_home.filter(|v| !v.to_string_lossy().trim().is_empty()) {
        return PathBuf::from(dir);
    }
    let Some(home) = home.filter(|p| !p.as_os_str().is_empty()) else {
        return PathBuf::from(".eva-runtime");
    };
    let runtime_dir = home.join(".eva-runtime");
    let legacy_dir = home.join(".eva");
    let runtime_has_store = runtime_dir.join(eva_plugins::STORE_FILE).is_file()
        || runtime_dir.join("machines.json").is_file();
    let legacy_has_store = legacy_dir.join(eva_plugins::STORE_FILE).is_file()
        || legacy_dir.join("machines.json").is_file();
    if !runtime_has_store && legacy_has_store {
        return legacy_dir;
    }
    runtime_dir
}

/// Detect whether both `<home>/.eva-runtime` (with daemon or store files) and legacy `<home>/.eva`
/// (with `integrations.json` or `machines.json`) exist when `EVA_HOME` is unset.
///
/// Returns the legacy `<home>/.eva` path when a split-brain layout is detected so callers can
/// surface a diagnostic hint or migration warning.
pub fn detect_split_brain_data_dir(
    eva_home: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if eva_home.is_some_and(|v| !v.to_string_lossy().trim().is_empty()) {
        return None;
    }
    let home = home.filter(|p| !p.as_os_str().is_empty())?;
    let runtime_dir = home.join(".eva-runtime");
    let legacy_dir = home.join(".eva");
    let runtime_has_state = runtime_dir.join("eva.toml").is_file()
        || runtime_dir.join("eva.db").is_file()
        || runtime_dir.join(eva_plugins::STORE_FILE).is_file()
        || runtime_dir.join("machines.json").is_file();
    let legacy_has_store = legacy_dir.join(eva_plugins::STORE_FILE).is_file()
        || legacy_dir.join("machines.json").is_file();
    if runtime_has_state && legacy_has_store {
        Some(legacy_dir)
    } else {
        None
    }
}

/// Default Eva data directory: `$EVA_HOME`, falling back to `<home>/.eva-runtime`
/// (matching `eva-daemon`), with graceful backward-compatible fallback to `<home>/.eva`
/// when `.eva-runtime` has no `integrations.json` or `machines.json` while `.eva` does.
pub fn default_data_dir() -> PathBuf {
    let eva_home = env::var_os("EVA_HOME");
    let home = default_home_dir();
    resolve_default_data_dir(eva_home.as_deref(), home.as_deref())
}

/// Default local models directory: `<data_dir>/models`.
pub fn default_models_dir() -> PathBuf {
    default_data_dir().join("models")
}

/// Default Eva harness sessions directory: `<data_dir>/sessions`.
pub fn default_sessions_dir() -> PathBuf {
    default_data_dir().join("sessions")
}

#[derive(Debug)]
struct TimedEntry<T> {
    stored_at: Instant,
    value: T,
}

/// Short-TTL thread-safe cache for local inspections (`doctor`, `servers`, `machines`, `plugins`, `kits`, `lanes`).
#[derive(Debug)]
pub struct LocalCache {
    ttl: Duration,
    /// With the data folder it was made for.
    doctor: Mutex<Option<TimedEntry<(PathBuf, DoctorReport)>>>,
    omp: Mutex<Option<TimedEntry<presets::OmpProbe>>>,
    servers: Mutex<Option<TimedEntry<ServersReport>>>,
    machines: Mutex<Option<TimedEntry<MachinesReport>>>,
    plugins: Mutex<Option<TimedEntry<PluginsReport>>>,
    kits: Mutex<Option<TimedEntry<KitsReport>>>,
    lanes: Mutex<Option<TimedEntry<LanesReport>>>,
}

impl Default for LocalCache {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalCache {
    /// Create a cache with [`DEFAULT_CACHE_TTL`].
    pub fn new() -> Self {
        Self::with_ttl(DEFAULT_CACHE_TTL)
    }

    /// Create a cache with a custom TTL.
    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            ttl,
            doctor: Mutex::new(None),
            omp: Mutex::new(None),
            servers: Mutex::new(None),
            machines: Mutex::new(None),
            plugins: Mutex::new(None),
            kits: Mutex::new(None),
            lanes: Mutex::new(None),
        }
    }

    /// Configured cache TTL.
    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// Drop all cached entries.
    pub fn clear(&self) {
        *self.doctor.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.omp.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.servers.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.machines.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.plugins.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.kits.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *self.lanes.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Invalidate all cached inspection reports (alias of [`Self::clear`]).
    pub fn invalidate_cache(&self) {
        self.clear();
    }

    /// Invalidate only the cached doctor report.
    pub fn invalidate_doctor(&self) {
        *self.doctor.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Invalidate only the cached local model servers report.
    pub fn invalidate_servers(&self) {
        *self.servers.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Invalidate only the cached attached machines report.
    pub fn invalidate_machines(&self) {
        *self.machines.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Invalidate only the cached plugins report so account/tool mutations immediately appear.
    pub fn invalidate_plugins(&self) {
        *self.plugins.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Invalidate only the cached starter kits report.
    pub fn invalidate_kits(&self) {
        *self.kits.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Invalidate only the cached model lanes report.
    pub fn invalidate_lanes(&self) {
        *self.lanes.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Run `doctor_with`, serving a cached value for the same data folder while within TTL unless
    /// `fresh` is `true`.
    pub fn doctor_with(
        &self,
        env: &dyn eva_doctor::HostEnv,
        fresh: bool,
    ) -> Result<DoctorReport, LocalError> {
        let folder = env.data_dir();
        if !fresh {
            let guard = self.doctor.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.as_ref() {
                if entry.value.0 == folder && entry.stored_at.elapsed() < self.ttl {
                    return Ok(entry.value.1.clone());
                }
            }
        }
        let report = doctor_with(env)?;
        let mut guard = self.doctor.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(TimedEntry {
            stored_at: Instant::now(),
            value: (folder, report.clone()),
        });
        Ok(report)
    }

    /// Run `servers_with`, serving a cached value while within TTL unless `fresh` is `true`.
    pub fn servers_with(
        &self,
        transport: &dyn eva_endpoints::Transport,
        fresh: bool,
    ) -> ServersReport {
        self.servers_with_ports(
            eva_endpoints::SWEEP_PORTS,
            eva_endpoints::LMSTUDIO_CONTROL_PORTS,
            transport,
            eva_endpoints::SWEEP_TIMEOUT,
            fresh,
        )
    }

    /// Run `servers_with_ports`, serving a cached value while within TTL unless `fresh` is `true`.
    pub fn servers_with_ports(
        &self,
        ports: &[u16],
        control_ports: &[u16],
        transport: &dyn eva_endpoints::Transport,
        timeout: Duration,
        fresh: bool,
    ) -> ServersReport {
        if !fresh {
            let guard = self.servers.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.as_ref() {
                if entry.stored_at.elapsed() < self.ttl {
                    return entry.value.clone();
                }
            }
        }
        let report = servers_with_ports(ports, control_ports, transport, timeout);
        let mut guard = self.servers.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(TimedEntry {
            stored_at: Instant::now(),
            value: report.clone(),
        });
        report
    }

    /// List attached machines, serving a cached value while within TTL unless `fresh` is `true`.
    pub fn machines_with<H: eva_machines::MachineHost>(
        &self,
        machines: &eva_machines::Machines<H>,
        fresh: bool,
    ) -> MachinesReport {
        if !fresh {
            let guard = self.machines.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.as_ref() {
                if entry.stored_at.elapsed() < self.ttl {
                    return entry.value.clone();
                }
            }
        }
        let report = machines_with(machines);
        let mut guard = self.machines.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(TimedEntry {
            stored_at: Instant::now(),
            value: report.clone(),
        });
        report
    }

    /// Run a live SSH check for one attached machine (persisted by `eva-machines`) and invalidate
    /// the cached machine list so subsequent reads reflect the fresh check.
    pub fn check_machine_with<H: eva_machines::MachineHost>(
        &self,
        machines: &eva_machines::Machines<H>,
        name: &str,
    ) -> Result<MachineCheckReport, LocalError> {
        let report = check_machine_with(machines, name)?;
        *self.machines.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Ok(report)
    }

    /// List plugins and local account status using an injected [`eva_plugins::Vault`], serving
    /// a cached value while within TTL unless `fresh` is `true`.
    pub fn plugins_with_vault<V: eva_plugins::Vault>(
        &self,
        data_dir: &Path,
        vault: V,
        fresh: bool,
    ) -> Result<PluginsReport, LocalError> {
        if !fresh {
            let guard = self.plugins.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.as_ref() {
                if entry.stored_at.elapsed() < self.ttl {
                    return Ok(entry.value.clone());
                }
            }
        }
        let report = plugins_with_vault(data_dir, vault)?;
        let mut guard = self.plugins.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(TimedEntry {
            stored_at: Instant::now(),
            value: report.clone(),
        });
        Ok(report)
    }

    /// List plugins and local account status using the default chained credential vault
    /// (system vault with `0600` file fallback), serving a cached value while within TTL
    /// unless `fresh` is `true`.
    pub fn plugins_with(&self, data_dir: &Path, fresh: bool) -> Result<PluginsReport, LocalError> {
        self.plugins_with_vault(data_dir, eva_plugins::ChainedVault::for_dir(data_dir), fresh)
    }

    /// List bundled starter kits, serving a cached value while within TTL unless `fresh` is `true`.
    pub fn kits_with(&self, env: &dyn eva_kits::HostEnv, fresh: bool) -> KitsReport {
        if !fresh {
            let guard = self.kits.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.as_ref() {
                if entry.stored_at.elapsed() < self.ttl {
                    return entry.value.clone();
                }
            }
        }
        let report = kits_with(env);
        let mut guard = self.kits.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(TimedEntry {
            stored_at: Instant::now(),
            value: report.clone(),
        });
        report
    }

    /// Inspect configured model lanes with an injectable probe function, serving a cached value
    /// while within TTL unless `fresh` is `true`.
    pub fn lanes_with_probe<F>(
        &self,
        lanes: &[eva_router::Lane],
        probe: F,
        fresh: bool,
    ) -> LanesReport
    where
        F: FnOnce(&[eva_router::Lane]) -> Vec<eva_router::EndpointHealth>,
    {
        if !fresh {
            let guard = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = guard.as_ref() {
                if entry.stored_at.elapsed() < self.ttl {
                    return entry.value.clone();
                }
            }
        }
        let report = lanes_with_probe(lanes, probe);
        let mut guard = self.lanes.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(TimedEntry {
            stored_at: Instant::now(),
            value: report.clone(),
        });
        report
    }

    /// Inspect configured model lanes using `eva-router`'s live reachability probe, serving a
    /// cached value while within TTL unless `fresh` is `true`.
    pub fn lanes_with(&self, lanes: &[eva_router::Lane], fresh: bool) -> LanesReport {
        self.lanes_with_probe(
            lanes,
            |list| eva_router::Router::new(list.to_vec()).probe_all(),
            fresh,
        )
    }
}

static DEFAULT_CACHE: OnceLock<LocalCache> = OnceLock::new();

/// Process-wide default [`LocalCache`] used by [`doctor`] and [`servers`].
pub fn default_cache() -> &'static LocalCache {
    DEFAULT_CACHE.get_or_init(LocalCache::new)
}

/// Invalidate every cached report in [`default_cache`].
pub fn invalidate_cache() {
    default_cache().invalidate_cache();
}

/// Invalidate only the cached plugins report in [`default_cache`].
pub fn invalidate_plugins_cache() {
    default_cache().invalidate_plugins();
}

/// Invalidate only the cached machines report in [`default_cache`].
pub fn invalidate_machines_cache() {
    default_cache().invalidate_machines();
}

/// Invalidate only the cached model lanes report in [`default_cache`].
pub fn invalidate_lanes_cache() {
    default_cache().invalidate_lanes();
}

/// Run all `eva-doctor` checks against an injected [`eva_doctor::HostEnv`].
pub fn doctor_with(env: &dyn eva_doctor::HostEnv) -> Result<DoctorReport, LocalError> {
    let mut rows = eva_doctor::run(env, None, false)?;
    rows.push(eva_machines::Machines::new(env.data_dir(), eva_machines::SystemHost::new()).doctor_row());
    let counts = eva_doctor::counts(&rows);
    Ok(DoctorReport {
        checked_at: checked_at_now(),
        rows,
        counts,
    })
}

/// Detect local hardware using an injected [`eva_hardware::SystemProbe`].
pub fn hardware_with(probe: &dyn eva_hardware::SystemProbe) -> HardwareReport {
    HardwareReport {
        checked_at: checked_at_now(),
        hardware: eva_hardware::detect_with(probe),
    }
}

/// Detect local hardware on this computer (reusing `eva-hardware`'s cache unless `fresh` is `true`).
pub fn hardware(fresh: bool) -> HardwareReport {
    HardwareReport {
        checked_at: checked_at_now(),
        hardware: eva_hardware::hardware_info(fresh),
    }
}

/// Scan the default loopback ports using an injected [`eva_endpoints::Transport`].
pub fn servers_with(transport: &dyn eva_endpoints::Transport) -> ServersReport {
    servers_with_ports(
        eva_endpoints::SWEEP_PORTS,
        eva_endpoints::LMSTUDIO_CONTROL_PORTS,
        transport,
        eva_endpoints::SWEEP_TIMEOUT,
    )
}

/// Scan custom loopback ports and LM Studio control ports using an injected [`eva_endpoints::Transport`].
pub fn servers_with_ports(
    ports: &[u16],
    control_ports: &[u16],
    transport: &dyn eva_endpoints::Transport,
    timeout: Duration,
) -> ServersReport {
    let scan = eva_endpoints::scan_with(ports, control_ports, transport, timeout);
    ServersReport {
        checked_at: checked_at_now(),
        endpoints: scan.endpoints,
        hints: scan.hints,
    }
}

/// Scan this computer's loopback ports for running model servers (cached for [`DEFAULT_CACHE_TTL`] unless `fresh` is `true`).
pub fn servers(fresh: bool) -> ServersReport {
    default_cache().servers_with(&eva_endpoints::UreqTransport, fresh)
}

/// Load the built-in model catalog and check each entry against `library` using an injected [`eva_catalog::CatalogFs`].
pub fn models_with(
    library: &Path,
    fs: &dyn eva_catalog::CatalogFs,
) -> Result<ModelsReport, LocalError> {
    let catalog = eva_catalog::load_catalog(None, eva_catalog::EngineArgsPolicy::AcceptAll)?;
    let mut models = Vec::with_capacity(catalog.entries.len());
    for entry in catalog.entries {
        let status = eva_catalog::installed_with_fs(&entry, library, fs)?;
        models.push(LocalModel {
            entry,
            installed: status.installed,
            model_path: status.model,
            have_bytes: status.have_bytes,
            total_bytes: status.total_bytes,
        });
    }
    Ok(ModelsReport {
        checked_at: checked_at_now(),
        library: library.to_string_lossy().into_owned(),
        meta: catalog.meta,
        models,
    })
}

/// Load the built-in model catalog and check each entry against `library` on the real filesystem.
pub fn models(library: &Path) -> Result<ModelsReport, LocalError> {
    models_with(library, &eva_catalog::RealFs)
}

fn recommend_for_hardware_info(
    info: &eva_hardware::HardwareInfo,
) -> Result<RecommendationReport, LocalError> {
    let catalog = eva_catalog::load_catalog(None, eva_catalog::EngineArgsPolicy::AcceptAll)?;
    let entries: Vec<eva_recommend::CatalogEntry> = catalog
        .entries
        .iter()
        .map(eva_catalog::CatalogEntry::to_recommend_entry)
        .collect();
    let hardware = hardware_for_recommend(info);
    let recommendation = eva_recommend::recommend(&hardware, &entries, None);
    let cpu = eva_recommend::Hardware {
        backend: eva_recommend::Backend::Cpu,
        ..hardware.clone()
    };
    let fits = entries.iter().filter_map(|entry| {
        let host = if entry.backends.contains(&eva_recommend::sizing_backend(&hardware)) {
            &hardware
        } else if entry.backends.contains(&eva_recommend::Backend::Cpu) {
            &cpu
        } else {
            return None;
        };
        Some((entry.id.clone(), eva_recommend::rate(entry, host).sizing.fit))
    }).collect();
    Ok(RecommendationReport {
        checked_at: checked_at_now(),
        hardware,
        recommendation,
        fits,
    })
}

/// Pick a model from the built-in catalog for hardware detected via an injected [`eva_hardware::SystemProbe`].
pub fn recommendation_with(
    probe: &dyn eva_hardware::SystemProbe,
) -> Result<RecommendationReport, LocalError> {
    let info = eva_hardware::detect_with(probe);
    recommend_for_hardware_info(&info)
}

/// Pick a model from the built-in catalog for this computer's detected hardware.
pub fn recommendation(fresh: bool) -> Result<RecommendationReport, LocalError> {
    let info = eva_hardware::hardware_info(fresh);
    recommend_for_hardware_info(&info)
}

fn split_target(target: &str) -> (Option<String>, String) {
    match target.split_once('@') {
        Some((user, host)) => (Some(user.to_string()), host.to_string()),
        None => (None, target.to_string()),
    }
}

fn machine_entry_from_summary(
    summary: eva_machines::MachineSummary,
    systems: &std::collections::BTreeMap<String, eva_machines::SystemRecord>,
) -> MachineEntry {
    let known = systems.get(&summary.target);
    let (user, address) = split_target(&summary.target);
    let last_check = if let Some(lc) = summary.last_check {
        Some(MachineCheck {
            checked_at: unix_to_rfc3339(lc.checked),
            reachable: Some(lc.reachable),
            kex_algorithm: lc.kex_algorithm,
            pq_kex: if lc.reachable { Some(lc.pq_kex) } else { None },
            error: lc.error,
            cause: lc.cause,
        })
    } else {
        summary.checked.map(|secs| MachineCheck {
            checked_at: unix_to_rfc3339(secs),
            reachable: None,
            kex_algorithm: None,
            pq_kex: None,
            error: None,
            cause: None,
        })
    };
    let pair_command = pair_machine_command(&summary.label);
    MachineEntry {
        name: summary.label,
        target: summary.target,
        address,
        user,
        port: summary.port,
        require_pq_kex: summary.require_pq_kex,
        pair_command,
        last_check,
        system: known.and_then(|k| k.system.clone()),
        os: summary.os,
        eva_version: known.and_then(|k| k.eva_version.clone()),
        now_at: None,
        repair: None,
    }
}

/// List attached machines using an injected [`eva_machines::Machines`] instance.
pub fn machines_with<H: eva_machines::MachineHost>(
    machines: &eva_machines::Machines<H>,
) -> MachinesReport {
    let systems = machines.systems();
    let entries = machines
        .list()
        .into_iter()
        .map(|summary| {
            let (now_at, repair) = (machines.now_at(&summary.target), machines.repair(&summary.target));
            MachineEntry { now_at, repair, ..machine_entry_from_summary(summary, &systems) }
        })
        .collect();
    MachinesReport {
        checked_at: checked_at_now(),
        add_command: ADD_MACHINE_COMMAND.to_string(),
        machines: entries,
    }
}

/// List attached machines from this computer's data directory (cached for [`DEFAULT_CACHE_TTL`]
/// unless `fresh` is `true`).
pub fn machines(fresh: bool) -> MachinesReport {
    let mgr = eva_machines::Machines::new(default_data_dir(), eva_machines::SystemHost::new());
    default_cache().machines_with(&mgr, fresh)
}

fn resolve_machine_target(
    summaries: &[eva_machines::MachineSummary],
    query: &str,
) -> Result<String, LocalError> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err(LocalError::BadRequest(
            "Choose a machine name to check.".to_string(),
        ));
    }
    if let Some(found) = summaries.iter().find(|s| s.target == trimmed) {
        return Ok(found.target.clone());
    }
    let matches: Vec<&eva_machines::MachineSummary> = summaries
        .iter()
        .filter(|s| s.label == trimmed)
        .collect();
    match matches.as_slice() {
        [only] => Ok(only.target.clone()),
        [] => Err(LocalError::NotFound(format!(
            "No attached machine named '{trimmed}'."
        ))),
        _ => Err(LocalError::BadRequest(format!(
            "More than one machine is named '{trimmed}'. Use its target address instead."
        ))),
    }
}

/// Run a live SSH check for one attached machine using an injected [`eva_machines::Machines`] instance.
///
/// The check result is persisted by `eva-machines` in `machine-systems.json` on both success and failure.
pub fn check_machine_with<H: eva_machines::MachineHost>(
    machines: &eva_machines::Machines<H>,
    name: &str,
) -> Result<MachineCheckReport, LocalError> {
    let summaries = machines.list();
    let target = resolve_machine_target(&summaries, name)?;
    let _ = machines.check(&target);
    let summary = machines
        .list()
        .into_iter()
        .find(|s| s.target == target)
        .ok_or_else(|| LocalError::NotFound(format!("No attached machine named '{name}'.")))?;
    let machine = machine_entry_from_summary(summary, &machines.systems());
    Ok(MachineCheckReport {
        checked_at: checked_at_now(),
        machine,
    })
}

/// Run a live SSH check for one attached machine in this computer's data directory.
pub fn check_machine(name: &str) -> Result<MachineCheckReport, LocalError> {
    let mgr = eva_machines::Machines::new(default_data_dir(), eva_machines::SystemHost::new());
    default_cache().check_machine_with(&mgr, name)
}

/// Wrapper around any [`eva_plugins::Vault`] that records which vault keys hit an
/// `Unavailable` or `Backend` error during `has()` checks without ever reading secret values.
struct TrackingVault<V> {
    inner: V,
    unreachable_keys: Mutex<BTreeSet<String>>,
}

impl<V> TrackingVault<V> {
    fn new(inner: V) -> Self {
        Self {
            inner,
            unreachable_keys: Mutex::new(BTreeSet::new()),
        }
    }

    fn unreachable_keys(&self) -> BTreeSet<String> {
        self.unreachable_keys
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl<V: eva_plugins::Vault> eva_plugins::Vault for TrackingVault<V> {
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), eva_plugins::VaultError> {
        self.inner.put(service, account, value)
    }

    fn get(&self, service: &str, account: &str) -> Result<Option<String>, eva_plugins::VaultError> {
        self.inner.get(service, account)
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), eva_plugins::VaultError> {
        self.inner.delete(service, account)
    }

    fn has(&self, service: &str, account: &str) -> Result<bool, eva_plugins::VaultError> {
        let res = self.inner.has(service, account);
        if matches!(
            res,
            Err(eva_plugins::VaultError::Unavailable | eva_plugins::VaultError::Backend(_))
        ) {
            self.unreachable_keys
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(account.to_string());
        }
        res
    }
}

/// List the plugin catalogue and local account status from `data_dir` using an injected [`eva_plugins::Vault`].
///
/// Uses [`eva_plugins::PluginStore::list_plugins`] so secret values are never read into the report.
/// When the vault cannot be reached while checking an added account's required secret, `key_state`
/// is reported as [`PluginKeyState::Unknown`] instead of guessing.
pub fn plugins_with_vault<V: eva_plugins::Vault>(
    data_dir: &Path,
    vault: V,
) -> Result<PluginsReport, LocalError> {
    plugins_with_programs(data_dir, vault, &eva_plugins::PathLookup)
}

fn plugins_with_programs<V: eva_plugins::Vault>(
    data_dir: &Path,
    vault: V,
    programs: &dyn eva_plugins::ProgramLookup,
) -> Result<PluginsReport, LocalError> {
    let store = eva_plugins::PluginStore::with_default_catalog(data_dir, TrackingVault::new(vault))?;
    let summaries = store.list_plugins()?;
    let unreachable = store.vault().unreachable_keys();

    let mut plugins = Vec::with_capacity(summaries.len());
    for summary in summaries {
        let entry = store.catalog().get(&summary.id);
        let secrets_of = |entry: Option<&eva_plugins::ServiceEntry>| -> Vec<String> {
            entry
                .map(|e| {
                    e.fields
                        .iter()
                        .filter(|f| f.secret && f.required)
                        .map(|f| f.slot.clone())
                        .collect()
                })
                .unwrap_or_default()
        };
        let required_secrets = secrets_of(entry);

        let transport = match entry.map(|e| e.transport) {
            Some(eva_plugins::Transport::Stdio) => "stdio".to_string(),
            Some(eva_plugins::Transport::Http) => "http".to_string(),
            Some(eva_plugins::Transport::None) | None => "none".to_string(),
        };

        let catalog_fields: Vec<LocalPluginField> = entry
            .map(|e| {
                e.fields
                    .iter()
                    .map(|f| LocalPluginField {
                        key: f.slot.clone(),
                        label: f.label.clone(),
                        secret: f.secret,
                        required: f.required,
                        default: f.default.clone(),
                        placeholder: f.placeholder.clone(),
                        help: f.help.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();

        let setup_steps: Vec<String> = entry
            .map(|e| e.setup.clone())
            .unwrap_or_default();

        let mut accounts = Vec::with_capacity(summary.accounts.len());
        let mut any_vault_unreachable = false;
        for acct in summary.accounts {
            let acct_secrets = secrets_of(acct.entry(store.catalog()));
            let acct_unreachable = acct_secrets.iter().any(|slot| {
                unreachable.contains(&format!("integration:{}:{slot}", acct.id))
            });
            if acct_unreachable {
                any_vault_unreachable = true;
            }
            let acct_key_state = if acct_secrets.is_empty() {
                PluginKeyState::NotRequired
            } else if acct_unreachable {
                PluginKeyState::Unknown
            } else if acct.needs_key {
                PluginKeyState::Needed
            } else {
                PluginKeyState::Ready
            };
            let mut enabled_harnesses = Vec::new();
            if acct.enabled.eva.unwrap_or(true) {
                enabled_harnesses.push("eva".to_string());
            }
            if acct.enabled.freehand_chat_enabled() {
                enabled_harnesses.push("freehand".to_string());
            }
            for (name, &on) in &acct.enabled.harnesses {
                if on && name != "freehand" {
                    enabled_harnesses.push(name.clone());
                }
            }
            let enabled_projects: Vec<String> = acct
                .enabled
                .projects
                .iter()
                .filter_map(|(k, &on)| if on { Some(k.clone()) } else { None })
                .collect();
            accounts.push(LocalPluginAccount {
                can_add_native: acct.can_add_native(),
                id: acct.id,
                label: acct.label,
                name: acct.name,
                ready: acct.ready,
                needs_key: acct.needs_key,
                key_state: acct_key_state,
                managed_browser: acct.managed_browser,
                read_only: acct.read_only,
                allowed_tools: acct.allowed_tools,
                omp_chat_tools: acct.enabled.omp_chat_tools,
                omp_all_folders: acct.enabled.omp_all_folders,
                pi_chat_tools: acct.enabled.pi_chat_tools,
                codex_chat_tools: acct.enabled.codex_chat_tools,
                claude_chat_tools: acct.enabled.claude_chat_tools,
                fields: acct.fields,
                enabled_harnesses,
                freehand_chat_only: acct.enabled.freehand_chat_only,
                eva_allowed_by_config: None,
                enabled_projects,
                paused: acct.enabled.paused,
                only_for: acct.enabled.only_for,
                tested: acct.tested,
                runs: acct.runs,
                signed_in: acct.signed_in,
            });
        }

        let key_state = if required_secrets.is_empty() {
            PluginKeyState::NotRequired
        } else if !summary.added {
            PluginKeyState::Needed
        } else if any_vault_unreachable {
            PluginKeyState::Unknown
        } else if summary.needs_key {
            PluginKeyState::Needed
        } else {
            PluginKeyState::Ready
        };

        let account_id = accounts
            .iter()
            .find(|a| a.ready)
            .or_else(|| accounts.first())
            .map(|a| a.id.clone());

        plugins.push(LocalPlugin {
            id: summary.id,
            label: summary.label,
            category: summary.category,
            summary: summary.summary,
            added: summary.added,
            needs_key: summary.needs_key,
            key_state,
            account_id,
            accounts,
            fields: catalog_fields,
            setup_steps,
            setup: entry.map(|e| {
                let adapter = store.adapter_state(e);
                let missing = adapter.missing_launcher(programs);
                LocalPluginSetup {
                    browser: store.browser_setup(e),
                    installable: adapter.installable(),
                    installed: adapter.installed(),
                    publisher: e.publisher.clone(),
                    version: e.version.clone(),
                    auth: e.auth,
                    docs_url: e.docs_url.clone(),
                    network: e.network.clone(),
                    scopes_note: e.scopes_note.clone(),
                    warning: e.warning.clone(),
                    launcher: adapter.launcher().map(str::to_string),
                    missing_launcher: missing.map(str::to_string),
                    launcher_docs_url: match missing {
                        Some("node" | "npx") => Some("https://nodejs.org/en/download".into()),
                        Some("uv" | "uvx") => Some("https://docs.astral.sh/uv/getting-started/installation/".into()),
                        Some("git") => Some("https://git-scm.com/install/".into()),
                        Some("gh") => Some("https://cli.github.com/".into()),
                        Some("ntn") => Some("https://developers.notion.com/cli/get-started/installation".into()),
                        Some("cargo" | "rustc") => Some("https://rustup.rs/".into()),
                        Some("cc") => Some("https://docs.firecrawl.dev/quickstarts/firecrawl-local".into()),
                        _ => None,
                    },
                    application_url: match e.id.as_str() {
                        "playwright" | "chrome-devtools" | "my-chrome" => Some("https://www.google.com/chrome/".into()),
                        "blender" => Some("https://www.blender.org/download/".into()),
                        "firecrawl-cloud" => Some("https://www.firecrawl.dev/app/api-keys".into()),
                        "slack" => eva_plugins::catalog::slack_manifest_url(),
                        _ => None,
                    },
                    host_os: std::env::consts::OS.into(),
                    login: e.login.clone(),
                }
            }),
            read_only_enforced: entry.is_some_and(|e| e.read_only_enforced()),
            read_only_note: entry
                .and_then(|e| e.read_only_option.as_ref())
                .and_then(|opt| opt.note.clone()),
            transport,
            sign_in: entry.and_then(|e| e.sign_in.clone()),
        });
    }
    Ok(PluginsReport {
        checked_at: checked_at_now(),
        plugins,
        agents: Vec::new(),
    })
}

/// List the plugin catalogue and local account status from `data_dir` using the default chained
/// credential vault (system vault with owner-only `0600` file fallback).
pub fn plugins_with(data_dir: &Path) -> Result<PluginsReport, LocalError> {
    plugins_with_vault(data_dir, eva_plugins::ChainedVault::for_dir(data_dir))
}

/// List the plugin catalogue and local account status from this computer's data directory
/// (cached for [`DEFAULT_CACHE_TTL`] unless `fresh` is `true`).
pub fn plugins(fresh: bool) -> Result<PluginsReport, LocalError> {
    default_cache().plugins_with(&default_data_dir(), fresh)
}

/// List bundled starter kits using an injected [`eva_kits::HostEnv`].
pub fn kits_with(env: &dyn eva_kits::HostEnv) -> KitsReport {
    let kits = eva_kits::list_kits_with_env(env)
        .into_iter()
        .map(|k| LocalKit {
            id: k.id,
            name: k.label,
            summary: k.summary,
            skills: k.skills,
        })
        .collect();
    KitsReport {
        checked_at: checked_at_now(),
        kits,
    }
}

/// List bundled starter kits (cached for [`DEFAULT_CACHE_TTL`] unless `fresh` is `true`).
pub fn kits(fresh: bool) -> KitsReport {
    default_cache().kits_with(&eva_kits::RealEnv, fresh)
}

/// Suggest starter kits for an existing `folder` using the bundled kits.
pub fn suggest_kits(folder: &Path) -> Result<KitSuggestionReport, LocalError> {
    if !folder.is_dir() {
        return Err(LocalError::BadRequest(
            "Choose an existing folder.".to_string(),
        ));
    }
    let result = eva_kits::detect(folder)?;
    Ok(KitSuggestionReport {
        checked_at: checked_at_now(),
        folder: folder.to_string_lossy().into_owned(),
        suggested: result.suggested,
        alternatives: result.alternatives,
        evidence: result.evidence,
        scanned: result.scanned,
        truncated: result.truncated,
    })
}

/// Suggest starter kits for an existing `folder` using kits loaded from `kits_root`.
pub fn suggest_kits_from_dir(
    folder: &Path,
    kits_root: &Path,
) -> Result<KitSuggestionReport, LocalError> {
    if !folder.is_dir() {
        return Err(LocalError::BadRequest(
            "Choose an existing folder.".to_string(),
        ));
    }
    let result = eva_kits::detect_from_dir(folder, kits_root)?;
    Ok(KitSuggestionReport {
        checked_at: checked_at_now(),
        folder: folder.to_string_lossy().into_owned(),
        suggested: result.suggested,
        alternatives: result.alternatives,
        evidence: result.evidence,
        scanned: result.scanned,
        truncated: result.truncated,
    })
}

/// List recent sessions of other tools for an existing `folder` using an injected
/// [`eva_sessions::Env`]. Returns titles and turn counts only; message text is dropped immediately.
pub fn sessions_with(
    env: &dyn eva_sessions::Env,
    folder: &Path,
    limit: usize,
) -> Result<SessionsReport, LocalError> {
    if !folder.is_dir() {
        return Err(LocalError::BadRequest(
            "Choose an existing folder.".to_string(),
        ));
    }
    let cap = limit.clamp(1, MAX_SESSIONS_LIMIT);
    let folder_str = folder.to_string_lossy().into_owned();
    let summaries = eva_sessions::recent_with_env(env, &folder_str, None, Some(cap));
    let mut store_cache: HashMap<String, Vec<eva_sessions::StoreLocation>> = HashMap::new();
    let mut sessions = Vec::with_capacity(summaries.len());
    for summary in summaries {
        let locs = store_cache
            .entry(summary.harness.clone())
            .or_insert_with(|| eva_sessions::stores(env, &summary.harness));
        let turns = locs
            .iter()
            .find(|loc| {
                loc.store == summary.store && loc.home.to_string_lossy() == summary.home.as_str()
            })
            .and_then(|loc| eva_sessions::read_session_turns(&summary, &loc.root).ok())
            .map(|list| list.len());
        let when = if !summary.updated.is_empty() {
            summary.updated
        } else {
            summary.date
        };
        sessions.push(LocalSession {
            id: summary.id,
            tool: summary.harness,
            title: summary.title,
            when,
            turns,
        });
    }
    Ok(SessionsReport {
        checked_at: checked_at_now(),
        folder: folder_str,
        sessions,
    })
}

/// List recent sessions of other tools for an existing `folder` from this computer's history stores.
pub fn sessions(folder: &Path, limit: usize) -> Result<SessionsReport, LocalError> {
    sessions_with(&eva_sessions::OsEnv, folder, limit)
}

/// Carry an earlier session of another tool over into an Eva session inside `target_dir` using an
/// injected [`eva_sessions::Env`]. Repeating the call for the same session returns the same Eva session.
pub fn carry_session_with(
    env: &dyn eva_sessions::Env,
    folder: &Path,
    id: &str,
    target_dir: &Path,
) -> Result<CarrySessionReport, LocalError> {
    if !folder.is_dir() {
        return Err(LocalError::BadRequest(
            "Choose an existing folder.".to_string(),
        ));
    }
    let trimmed = id.trim();
    if trimmed.is_empty() {
        return Err(LocalError::BadRequest(
            "Choose a session to carry over.".to_string(),
        ));
    }
    if !eva_sessions::is_row_id(trimmed) {
        return Err(LocalError::BadRequest(
            "That session identifier is not valid.".to_string(),
        ));
    }
    let folder_str = folder.to_string_lossy().into_owned();
    let summary = eva_sessions::find_with_env(env, &folder_str, trimmed).ok_or_else(|| {
        LocalError::NotFound("That session was not found in this folder.".to_string())
    })?;
    let locs = eva_sessions::stores(env, &summary.harness);
    let loc = locs
        .iter()
        .find(|loc| {
            loc.store == summary.store && loc.home.to_string_lossy() == summary.home.as_str()
        })
        .ok_or_else(|| {
            LocalError::NotFound(
                "The history folder for that session is no longer available.".to_string(),
            )
        })?;
    let options = eva_sessions::CarryOverOptions {
        workspace: folder_str.clone(),
        model: String::new(),
    };
    let carried = eva_sessions::carry_over(
        eva_sessions::CarryOverSource::Tool {
            summary: &summary,
            allowed_root: &loc.root,
        },
        target_dir,
        &options,
    )
    .map_err(|err| match err {
        eva_sessions::SessionError::Unavailable(msg) => LocalError::NotFound(msg),
        eva_sessions::SessionError::InvalidProject(msg)
        | eva_sessions::SessionError::UnsupportedHarness(msg)
        | eva_sessions::SessionError::OutsideRoot(msg)
        | eva_sessions::SessionError::InvalidExport(msg) => LocalError::BadRequest(msg),
        other => LocalError::Sessions(other),
    })?;
    let continue_command = format!("eva chat --session {}", carried.id);
    Ok(CarrySessionReport {
        checked_at: checked_at_now(),
        id: carried.id,
        source_tool: carried.source_tool,
        source_id: carried.source_id,
        source_title: carried.source_title,
        folder: folder_str,
        message_count: carried.message_count,
        continue_command,
        file: carried.path,
    })
}

/// Carry an earlier session of another tool over into this computer's default Eva sessions folder.
pub fn carry_session(folder: &Path, id: &str) -> Result<CarrySessionReport, LocalError> {
    carry_session_with(&eva_sessions::OsEnv, folder, id, &default_sessions_dir())
}

/// Plain words for a lane's kind ("Google Vertex", "Anthropic", "OpenAI-compatible server",
/// "Command-line tool").
pub fn lane_kind_plain(kind: &eva_router::LaneKind) -> &'static str {
    match kind {
        eva_router::LaneKind::Vertex { .. } => "Google Vertex",
        eva_router::LaneKind::OpenAi { base_url, .. } => eva_router::service_name(base_url).unwrap_or("OpenAI-compatible server"),
        eva_router::LaneKind::Codex { .. } | eva_router::LaneKind::ChatGpt { .. } => "ChatGPT sign-in",
        eva_router::LaneKind::Cli { .. } => "Command-line tool",
    }
}

/// Extract only the host name or IP address from a URL, stripping scheme, credentials, port, path,
/// and query string.
pub fn host_only(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let after_scheme = match trimmed.find("://") {
        Some(idx) => &trimmed[idx + 3..],
        None => trimmed,
    };
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    let host_port = match authority.rsplit_once('@') {
        Some((_, hp)) => hp,
        None => authority,
    };
    if host_port.is_empty() {
        return None;
    }
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    }
    .trim();
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

fn sanitize_lane_detail(detail: &str, lane: &eva_router::Lane) -> String {
    let mut out = detail.to_string();
    if let eva_router::LaneKind::OpenAi {
        base_url, api_key, ..
    } = &lane.kind
    {
        let key = api_key.trim();
        if !key.is_empty() && out.contains(key) {
            out = out.replace(key, "[redacted]");
        }
        let raw_url = base_url.trim();
        if !raw_url.is_empty() && out.contains(raw_url) {
            let replacement = host_only(raw_url).unwrap_or_else(|| "remote server".to_string());
            out = out.replace(raw_url, &replacement);
        }
    }
    // Redact any remaining http(s) URLs down to their host name.
    let mut cleaned_words = Vec::new();
    for word in out.split_whitespace() {
        if word.starts_with("http://") || word.starts_with("https://") {
            cleaned_words.push(host_only(word).unwrap_or_else(|| "remote server".to_string()));
        } else {
            cleaned_words.push(word.to_string());
        }
    }
    cleaned_words.join(" ")
}

/// Inspect configured model lanes in order using an injectable probe function.
pub fn lanes_with_probe<F>(lanes: &[eva_router::Lane], probe: F) -> LanesReport
where
    F: FnOnce(&[eva_router::Lane]) -> Vec<eva_router::EndpointHealth>,
{
    let healths = probe(lanes);
    let mut out = Vec::with_capacity(lanes.len());
    for (idx, lane) in lanes.iter().enumerate() {
        let health = healths.get(idx);
        let host = match &lane.kind {
            eva_router::LaneKind::OpenAi { base_url, .. } => host_only(base_url),
            eva_router::LaneKind::Vertex { .. }
            | eva_router::LaneKind::Codex { .. }
            | eva_router::LaneKind::ChatGpt { .. }
            | eva_router::LaneKind::Cli { .. } => None,
        };
        let detail = health
            .map(|h| match &lane.kind {
                // gcloud diagnostics can identify an account or a local path.
                // The ADC probe does not test access to the selected model.
                eva_router::LaneKind::Vertex { .. } if !lane.enabled => "Disabled.".to_string(),
                kind @ eva_router::LaneKind::Vertex { .. } if kind.has_google_key() =>
                    if h.reachable { "API key set. Model access has not been tested." } else { eva_router::GOOGLE_KEY_MISSING }.to_string(),
                eva_router::LaneKind::Vertex { .. } if h.reachable =>
                    "Google sign-in available. Model access has not been tested.".to_string(),
                eva_router::LaneKind::Vertex { .. } =>
                    "Check Google Cloud sign-in and project settings on the Eva host.".to_string(),
                _ => sanitize_lane_detail(&h.detail, lane),
            })
            .unwrap_or_else(|| {
                if lane.enabled {
                    "unavailable".to_string()
                } else {
                    "disabled".to_string()
                }
            });
        out.push(LocalLane {
            id: lane.id.clone(),
            label: lane.display_label(&lane.id).to_string(),
            kind: lane_kind_plain(&lane.kind).to_string(),
            enabled: lane.enabled,
            read_only: lane.read_only,
            host,
            reachable: health.map(|h| h.reachable).unwrap_or(false),
            needs_reauth: health.map(|h| h.needs_reauth).unwrap_or(false),
            detail,
        });
    }
    LanesReport {
        checked_at: checked_at_now(),
        lanes: out,
    }
}

/// Inspect configured model lanes in order using `eva-router`'s live reachability probe.
pub fn lanes_with(lanes: &[eva_router::Lane]) -> LanesReport {
    lanes_with_probe(lanes, |list| {
        eva_router::Router::new(list.to_vec()).probe_all()
    })
}

/// Inspect configured model lanes in order (cached for [`DEFAULT_CACHE_TTL`] unless `fresh` is `true`).
pub fn lanes(lanes: &[eva_router::Lane], fresh: bool) -> LanesReport {
    default_cache().lanes_with(lanes, fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::{BTreeMap, HashMap};
    use std::io;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    struct FakeHostEnv {
        calls: AtomicUsize,
        folder: &'static str,
    }

    impl FakeHostEnv {
        fn new() -> Self {
            Self::at("/home/user/.eva")
        }

        fn at(folder: &'static str) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                folder,
            }
        }

        /// How often the checks ran. Each time they look at the vault once.
        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl eva_doctor::HostEnv for FakeHostEnv {
        fn os(&self) -> eva_doctor::Os {
            eva_doctor::Os::Linux
        }

        fn arch(&self) -> &str {
            "x86_64"
        }

        fn run(&self, argv: &[&str], _timeout: Duration) -> (Option<i32>, String) {
            match argv.first().copied() {
                Some("ssh") => (Some(0), "OpenSSH_9.6p1".to_string()),
                Some("docker") => (Some(0), "Docker version 26.0.0".to_string()),
                _ => (None, String::new()),
            }
        }

        fn which(&self, name: &str) -> Option<String> {
            match name {
                "ssh" => Some("/usr/bin/ssh".to_string()),
                "docker" => Some("/usr/bin/docker".to_string()),
                _ => None,
            }
        }

        fn read_file(&self, _path: &Path) -> Option<String> {
            None
        }

        fn is_file(&self, _path: &Path) -> bool {
            false
        }

        fn listening(&self, _port: u16) -> bool {
            false
        }

        fn local_text(&self, _port: u16, _path: &str) -> String {
            String::new()
        }

        fn env_var(&self, _name: &str) -> Option<String> {
            None
        }

        fn home_dir(&self) -> Option<PathBuf> {
            Some(PathBuf::from("/home/user"))
        }

        fn data_dir(&self) -> PathBuf {
            PathBuf::from(self.folder)
        }

        fn ensure_writable(&self, _dir: &Path) -> bool {
            true
        }

        fn dir_mode(&self, _dir: &Path) -> Option<u32> {
            Some(0o700)
        }

        fn free_bytes(&self, _dir: &Path) -> Option<u64> {
            Some(50 * 1024 * 1024 * 1024)
        }

        fn probe_vault(&self) -> eva_doctor::VaultInfo {
            self.calls.fetch_add(1, Ordering::SeqCst);
            eva_doctor::VaultInfo {
                kind: "secretservice".to_string(),
                name: "Secret Service".to_string(),
            }
        }

        fn agent_inventory(&self) -> Vec<eva_doctor::AgentEntry> {
            vec![eva_doctor::AgentEntry {
                name: "Claude Code".to_string(),
                installed: true,
                path: "/usr/local/bin/claude".to_string(),
                on_path: true,
                version: "1.0.0".to_string(),
                hint: String::new(),
                error: String::new(),
            }]
        }
    }

    struct FakeProbe {
        ram_gib: u64,
        gpu_line: Option<String>,
    }

    impl FakeProbe {
        fn cuda_16gb() -> Self {
            Self {
                ram_gib: 32,
                gpu_line: Some("Example RTX 4080, 16384, 15000".to_string()),
            }
        }

        fn cpu_only() -> Self {
            Self {
                ram_gib: 32,
                gpu_line: None,
            }
        }
    }

    impl eva_hardware::SystemProbe for FakeProbe {
        fn os(&self) -> eva_hardware::OsKind {
            eva_hardware::OsKind::Linux
        }

        fn arch(&self) -> String {
            "x86_64".to_string()
        }

        fn ram_bytes(&self) -> Option<(u64, u64)> {
            let total = self.ram_gib * 1024 * 1024 * 1024;
            Some((total, total / 2))
        }

        fn cpu_name(&self) -> String {
            "Example CPU 16-Core".to_string()
        }

        fn cpu_cores(&self) -> usize {
            16
        }

        fn which(&self, name: &str) -> Option<String> {
            if name == "nvidia-smi" && self.gpu_line.is_some() {
                Some("/usr/bin/nvidia-smi".to_string())
            } else {
                None
            }
        }

        fn is_file(&self, path: &Path) -> bool {
            self.gpu_line.is_some() && path == Path::new("/usr/bin/nvidia-smi")
        }

        fn env_var(&self, _key: &str) -> Option<String> {
            None
        }

        fn run_command(&self, argv: &[&str], _timeout: Duration) -> eva_hardware::CommandOutput {
            if argv
                .first()
                .is_some_and(|program| program.contains("nvidia-smi"))
            {
                if let Some(line) = &self.gpu_line {
                    return eva_hardware::CommandOutput::ok(format!("{line}\n"));
                }
            }
            eva_hardware::CommandOutput::not_found()
        }

        fn linux_gpus(&self) -> Vec<eva_hardware::GpuInfo> {
            Vec::new()
        }
    }

    struct FakeTransport {
        listen_calls: AtomicUsize,
    }

    impl FakeTransport {
        fn new() -> Self {
            Self {
                listen_calls: AtomicUsize::new(0),
            }
        }

        fn listen_calls(&self) -> usize {
            self.listen_calls.load(Ordering::SeqCst)
        }
    }

    impl eva_endpoints::Transport for FakeTransport {
        fn request(
            &self,
            _method: &str,
            url: &str,
            _headers: &BTreeMap<String, String>,
            _body: Option<&[u8]>,
            _timeout: Duration,
        ) -> eva_endpoints::HttpResponse {
            if url == "http://127.0.0.1:8080/v1/models" {
                return eva_endpoints::HttpResponse {
                    status: 200,
                    headers: BTreeMap::from([("server".to_string(), "llama.cpp".to_string())]),
                    body: br#"{"data":[{"id":"demo-model.gguf","owned_by":"llamacpp"}]}"#.to_vec(),
                };
            }
            if url == "http://127.0.0.1:41343/lmstudio-greeting" {
                return eva_endpoints::HttpResponse {
                    status: 200,
                    headers: BTreeMap::new(),
                    body: br#"{"lmstudio":true}"#.to_vec(),
                };
            }
            eva_endpoints::HttpResponse::empty()
        }

        fn is_listening(&self, port: u16, _timeout: Duration) -> bool {
            self.listen_calls.fetch_add(1, Ordering::SeqCst);
            port == 8080 || port == 41343
        }
    }

    struct FakeCatalogFs {
        files: HashMap<PathBuf, u64>,
    }

    impl FakeCatalogFs {
        fn new(files: HashMap<PathBuf, u64>) -> Self {
            Self { files }
        }
    }

    impl eva_catalog::CatalogFs for FakeCatalogFs {
        fn is_file(&self, path: &Path) -> io::Result<bool> {
            Ok(self.files.contains_key(path))
        }

        fn is_dir(&self, _path: &Path) -> bool {
            true
        }

        fn file_size(&self, path: &Path) -> io::Result<u64> {
            self.files
                .get(path)
                .copied()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing"))
        }

        fn read_to_string(&self, _path: &Path) -> io::Result<String> {
            Err(io::Error::new(io::ErrorKind::NotFound, "unused"))
        }

        fn walk_files(&self, _root: &Path, _skip_dirs: &[&str]) -> Vec<(String, u64)> {
            Vec::new()
        }
    }

    #[test]
    fn doctor_with_returns_rows_counts_and_timestamp() {
        let env = FakeHostEnv::new();
        let report = doctor_with(&env).expect("doctor_with succeeds");
        assert!(!report.checked_at.is_empty());
        assert!(report.checked_at.ends_with('Z'));
        assert!(!report.rows.is_empty());
        let total =
            report.counts.ok + report.counts.warn + report.counts.fail + report.counts.skip;
        assert_eq!(total, report.rows.len());

        let json = serde_json::to_string(&report).expect("serialize doctor report");
        let parsed: DoctorReport =
            serde_json::from_str(&json).expect("deserialize doctor report");
        assert_eq!(parsed, report);
    }

    #[test]
    fn hardware_with_returns_hardware_info_and_timestamp() {
        let probe = FakeProbe::cuda_16gb();
        let report = hardware_with(&probe);
        assert!(report.checked_at.ends_with('Z'));
        assert_eq!(report.hardware.backend, eva_hardware::Backend::Cuda);
        assert_eq!(report.hardware.cpu, "Example CPU 16-Core");
        assert_eq!(report.hardware.cpu_cores, 16);
        assert_eq!(report.hardware.ram_gib, 32.0);
        assert_eq!(report.hardware.memory_gib, Some(16.0));

        let json = serde_json::to_string(&report).expect("serialize hardware report");
        let parsed: HardwareReport =
            serde_json::from_str(&json).expect("deserialize hardware report");
        assert_eq!(parsed, report);
    }

    #[test]
    fn servers_with_returns_endpoints_hints_and_timestamp() {
        let transport = FakeTransport::new();
        let report = servers_with(&transport);
        assert!(report.checked_at.ends_with('Z'));
        assert_eq!(report.endpoints.len(), 1);
        assert_eq!(report.endpoints[0].base, "http://127.0.0.1:8080/v1");
        assert_eq!(report.endpoints[0].kind, "llamacpp");
        assert!(
            report
                .hints
                .iter()
                .any(|h| h.id == eva_endpoints::HINT_LMSTUDIO_SERVER_OFF),
            "expected LM Studio hint: {:?}",
            report.hints
        );

        let json = serde_json::to_string(&report).expect("serialize servers report");
        let parsed: ServersReport =
            serde_json::from_str(&json).expect("deserialize servers report");
        assert_eq!(parsed, report);
    }

    #[test]
    fn models_with_reports_installed_partial_and_missing_entries() {
        let catalog =
            eva_catalog::load_catalog(None, eva_catalog::EngineArgsPolicy::AcceptAll).unwrap();
        assert!(catalog.entries.len() >= 2);
        let library = Path::new("/home/user/.eva/models");

        let mut files = HashMap::new();
        let first = &catalog.entries[0];
        let first_dir = eva_catalog::destination(first, library).unwrap();
        let first_paths: Vec<PathBuf> = first.files.iter().map(|f| first_dir.join(&f.name)).collect();
        for f in &first.files {
            files.insert(first_dir.join(&f.name), f.bytes);
        }

        // Pick a second entry whose files do not overlap with `first`.
        let (second_idx, second) = catalog
            .entries
            .iter()
            .enumerate()
            .skip(1)
            .find(|(_, e)| {
                let dir = eva_catalog::destination(e, library).unwrap();
                e.files.iter().all(|f| !first_paths.contains(&dir.join(&f.name)))
            })
            .expect("catalog has at least two entries with distinct files");
        let second_dir = eva_catalog::destination(second, library).unwrap();
        let partial_file = &second.files[0];
        let partial_bytes = (partial_file.bytes / 2).max(1);
        files.insert(
            second_dir.join(format!("{}.part", partial_file.name)),
            partial_bytes,
        );

        let fs = FakeCatalogFs::new(files);
        let report = models_with(library, &fs).expect("models_with succeeds");
        assert!(report.checked_at.ends_with('Z'));
        assert_eq!(report.library, "/home/user/.eva/models");
        assert_eq!(report.models.len(), catalog.entries.len());

        let m0 = &report.models[0];
        assert!(m0.installed);
        assert!(!m0.model_path.is_empty());
        assert_eq!(m0.have_bytes, first.download_bytes);
        assert_eq!(m0.total_bytes, first.download_bytes);

        let m1 = &report.models[second_idx];
        assert!(!m1.installed);
        assert!(m1.model_path.is_empty());
        assert_eq!(m1.have_bytes, partial_bytes);
        assert_eq!(m1.total_bytes, second.download_bytes);

        let absent = report
            .models
            .iter()
            .find(|m| !m.installed && m.have_bytes == 0);
        assert!(absent.is_some(), "expected at least one absent model");

        let json = serde_json::to_string(&report).expect("serialize models report");
        let parsed: ModelsReport =
            serde_json::from_str(&json).expect("deserialize models report");
        assert_eq!(parsed, report);
    }

    #[test]
    fn recommendation_with_picks_for_cuda_and_cpu() {
        let cuda_report =
            recommendation_with(&FakeProbe::cuda_16gb()).expect("cuda recommendation succeeds");
        assert!(cuda_report.checked_at.ends_with('Z'));
        assert_eq!(cuda_report.hardware.backend, eva_recommend::Backend::Cuda);
        assert!(cuda_report.recommendation.pick.is_some());
        assert!(!cuda_report.recommendation.reason.is_empty());

        let cpu_report =
            recommendation_with(&FakeProbe::cpu_only()).expect("cpu recommendation succeeds");
        assert!(cpu_report.checked_at.ends_with('Z'));
        assert_eq!(cpu_report.hardware.backend, eva_recommend::Backend::Cpu);
        assert!(!cpu_report.recommendation.reason.is_empty());

        let json = serde_json::to_string(&cuda_report).expect("serialize recommendation report");
        let parsed: RecommendationReport =
            serde_json::from_str(&json).expect("deserialize recommendation report");
        assert_eq!(parsed, cuda_report);
    }

    #[test]
    fn a_cached_doctor_report_is_only_for_its_own_data_folder() {
        let cache = LocalCache::with_ttl(Duration::from_secs(60));
        let (one, other) = (FakeHostEnv::at("/home/user/one"), FakeHostEnv::at("/home/user/other"));
        let names = |env: &FakeHostEnv| format!("{:?}", cache.doctor_with(env, false).unwrap().rows);
        assert!(names(&one).contains("/home/user/one"));
        let second = names(&other);
        assert!(second.contains("/home/user/other") && !second.contains("/home/user/one"), "{second}");
        assert_eq!((names(&other), other.calls()), (second, 1));
    }

    #[test]
    fn cache_hits_within_ttl_refreshes_on_fresh_and_expires_after_ttl() {
        let cache = LocalCache::with_ttl(Duration::from_millis(60));
        let env = FakeHostEnv::new();

        let first = cache.doctor_with(&env, false).expect("first doctor");
        assert_eq!(env.calls(), 1);
        let second = cache.doctor_with(&env, false).expect("cached doctor");
        assert_eq!(env.calls(), 1);
        assert_eq!(first, second);

        let forced = cache.doctor_with(&env, true).expect("fresh doctor");
        assert_eq!(env.calls(), 2);
        assert_eq!(forced.rows.len(), first.rows.len());

        thread::sleep(Duration::from_millis(80));
        let _expired = cache.doctor_with(&env, false).expect("expired doctor");
        assert_eq!(env.calls(), 3);

        let transport = FakeTransport::new();
        let s1 = cache.servers_with(&transport, false);
        let calls_after_first = transport.listen_calls();
        assert!(calls_after_first > 0);
        let s2 = cache.servers_with(&transport, false);
        assert_eq!(transport.listen_calls(), calls_after_first);
        assert_eq!(s1, s2);

        let _s3 = cache.servers_with(&transport, true);
        assert!(transport.listen_calls() > calls_after_first);
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let pid = std::process::id();
            let path = env::temp_dir().join(format!("eva-local-test-{label}-{pid}-{n}"));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp test dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    struct FakeMachineHost {
        files: Mutex<HashMap<PathBuf, Vec<u8>>>,
        reachable: bool,
        kex: Option<String>,
        now: u64,
    }

    impl FakeMachineHost {
        fn new(reachable: bool, kex: Option<&str>) -> Self {
            Self {
                files: Mutex::new(HashMap::new()),
                reachable,
                kex: kex.map(ToString::to_string),
                now: 1_765_000_000,
            }
        }
    }

    impl eva_machines::MachineHost for FakeMachineHost {
        fn run_command(
            &self,
            argv: &[String],
            _stdin: Option<&[u8]>,
            _timeout: Duration,
        ) -> Result<eva_machines::CommandOutput, eva_machines::CommandError> {
            if !self.reachable {
                return Ok(eva_machines::CommandOutput {
                    exit_code: 255,
                    stdout: Vec::new(),
                    stderr: b"ssh: connect to host 192.0.2.10 port 22: Connection refused\n".to_vec(),
                });
            }
            let stderr = match &self.kex {
                Some(alg) => format!("debug1: kex: algorithm: {alg}\n").into_bytes(),
                None => Vec::new(),
            };
            let is_detect = argv.iter().any(|a| a.contains("Windows_NT") || a.contains("%OS%"));
            let stdout = if is_detect {
                b"posix\n".to_vec()
            } else {
                br#"{"os":"posix","ram_gib":32.0}"#.to_vec()
            };
            Ok(eva_machines::CommandOutput {
                exit_code: 0,
                stdout,
                stderr,
            })
        }

        fn spawn_forward(
            &self,
            _argv: &[String],
            _stderr_log: &Path,
        ) -> Result<eva_machines::ChildHandle, eva_machines::CommandError> {
            Err(eva_machines::CommandError::NotFound)
        }

        fn poll_child(&self, _child: &eva_machines::ChildHandle) -> Option<i32> {
            Some(0)
        }

        fn end_child(&self, _child: &eva_machines::ChildHandle, _grace: Duration) {}

        fn inspect_process(&self, _pid: u32) -> Option<eva_machines::ProcessInfo> {
            None
        }

        fn end_pid(&self, _pid: u32, _grace: Duration) {}

        fn bind_free_port(&self, _preferred: Option<u16>) -> Result<u16, String> {
            Err("unused".to_string())
        }

        fn pid_listening_on_port(&self, _pid: u32, _port: u16) -> Option<bool> {
            None
        }

        fn port_accepts(&self, _port: u16) -> bool {
            false
        }

        fn read_file(&self, path: &Path) -> Result<Vec<u8>, io::Error> {
            self.files
                .lock()
                .unwrap()
                .get(path)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing"))
        }

        fn write_file_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), io::Error> {
            self.files
                .lock()
                .unwrap()
                .insert(path.to_path_buf(), bytes.to_vec());
            Ok(())
        }

        fn remove_file(&self, path: &Path) -> Result<(), io::Error> {
            self.files.lock().unwrap().remove(path);
            Ok(())
        }

        fn ensure_private_dir(&self, _path: &Path) -> Result<(), io::Error> {
            Ok(())
        }

        fn file_exists(&self, path: &Path) -> bool {
            self.files.lock().unwrap().contains_key(path)
        }

        fn list_tunnel_files(&self, _dir: &Path) -> Result<Vec<PathBuf>, io::Error> {
            Ok(Vec::new())
        }

        fn now_unix_secs(&self) -> u64 {
            self.now
        }

        fn sleep_ms(&self, _millis: u64) {}
    }

    #[test]
    fn machines_list_and_live_check_persist_across_restarts_with_port() {
        let host = FakeMachineHost::new(true, Some("mlkem768x25519-sha256"));
        let mgr = eva_machines::Machines::new("/home/user/.eva", host);
        mgr.save_with_port("gpu-box", "user@192.0.2.10", Some(2222))
            .unwrap();
        mgr.set_require_pq_kex("user@192.0.2.10", true).unwrap();
        mgr.save("dev-alias", "devbox").unwrap();

        let cache = LocalCache::new();
        let initial = cache.machines_with(&mgr, false);
        assert!(initial.checked_at.ends_with('Z'));
        assert_eq!(initial.add_command, ADD_MACHINE_COMMAND);
        assert_eq!(initial.machines.len(), 2);

        let dev = initial.machines.iter().find(|m| m.name == "dev-alias").unwrap();
        assert_eq!(dev.target, "devbox");
        assert_eq!(dev.address, "devbox");
        assert_eq!(dev.user, None);
        assert_eq!(dev.port, None);
        assert!(!dev.require_pq_kex);
        assert_eq!(dev.pair_command, "eva machines pair dev-alias");
        assert_eq!(dev.last_check, None);

        let gpu = initial.machines.iter().find(|m| m.name == "gpu-box").unwrap();
        assert_eq!(gpu.target, "user@192.0.2.10");
        assert_eq!(gpu.address, "192.0.2.10");
        assert_eq!(gpu.user.as_deref(), Some("user"));
        assert_eq!(gpu.port, Some(2222));
        assert!(gpu.require_pq_kex);
        assert!(gpu.last_check.is_some());
        assert_eq!(gpu.last_check.as_ref().unwrap().reachable, None);

        let checked = cache.check_machine_with(&mgr, "gpu-box").unwrap();
        assert_eq!(checked.machine.name, "gpu-box");
        assert_eq!(checked.machine.port, Some(2222));
        let lc = checked.machine.last_check.as_ref().unwrap();
        assert_eq!(lc.reachable, Some(true));
        assert_eq!(lc.kex_algorithm.as_deref(), Some("mlkem768x25519-sha256"));
        assert_eq!(lc.pq_kex, Some(true));
        assert_eq!(lc.error, None);

        // Cache was invalidated by check_machine_with and now serves the fresh check.
        let after = cache.machines_with(&mgr, false);
        let gpu_after = after.machines.iter().find(|m| m.name == "gpu-box").unwrap();
        assert_eq!(gpu_after.last_check.as_ref().unwrap().reachable, Some(true));
        assert_eq!(gpu_after.last_check.as_ref().unwrap().pq_kex, Some(true));

        // Simulate a daemon restart with a brand-new LocalCache: stored last_check survives.
        let restarted_cache = LocalCache::new();
        let after_restart = restarted_cache.machines_with(&mgr, false);
        let gpu_restarted = after_restart
            .machines
            .iter()
            .find(|m| m.name == "gpu-box")
            .unwrap();
        assert_eq!(gpu_restarted.port, Some(2222));
        let lc_restarted = gpu_restarted.last_check.as_ref().unwrap();
        assert_eq!(lc_restarted.reachable, Some(true));
        assert_eq!(
            lc_restarted.kex_algorithm.as_deref(),
            Some("mlkem768x25519-sha256")
        );
        assert_eq!(lc_restarted.pq_kex, Some(true));

        // Unknown name returns NotFound.
        let missing = cache.check_machine_with(&mgr, "no-such-machine");
        assert!(matches!(missing, Err(LocalError::NotFound(_))));

        // JSON round-trip (port omitted when None, present when Some).
        let json = serde_json::to_string(&after_restart).unwrap();
        assert!(json.contains("\"port\":2222"));
        let parsed: MachinesReport = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, after_restart);
    }

    #[test]
    fn check_machine_reports_unreachable_and_ambiguous_labels() {
        let host = FakeMachineHost::new(false, None);
        let mgr = eva_machines::Machines::new("/home/user/.eva", host);
        mgr.save("worker", "user@192.0.2.10").unwrap();
        mgr.save("worker", "user@192.0.2.11").unwrap();

        let ambiguous = check_machine_with(&mgr, "worker");
        assert!(matches!(ambiguous, Err(LocalError::BadRequest(_))));

        let checked = check_machine_with(&mgr, "user@192.0.2.10").unwrap();
        let lc = checked.machine.last_check.as_ref().unwrap();
        assert_eq!(lc.reachable, Some(false));
        assert_eq!(lc.kex_algorithm, None);
        assert_eq!(lc.pq_kex, None);
        assert!(lc.error.as_deref().is_some_and(|e| !e.is_empty()));
    }

    struct SharedMemoryVault(std::sync::Arc<eva_plugins::MemoryVault>);

    impl eva_plugins::Vault for SharedMemoryVault {
        fn put(&self, service: &str, account: &str, value: &str) -> Result<(), eva_plugins::VaultError> {
            self.0.put(service, account, value)
        }

        fn get(&self, service: &str, account: &str) -> Result<Option<String>, eva_plugins::VaultError> {
            self.0.get(service, account)
        }

        fn delete(&self, service: &str, account: &str) -> Result<(), eva_plugins::VaultError> {
            self.0.delete(service, account)
        }

        fn has(&self, service: &str, account: &str) -> Result<bool, eva_plugins::VaultError> {
            self.0.has(service, account)
        }
    }

    #[test]
    fn a_signed_in_account_is_ready_without_the_key_of_its_app() {
        let tmp = TempDir::new("plugins");
        let vault = std::sync::Arc::new(eva_plugins::MemoryVault::new());
        let open = || SharedMemoryVault(std::sync::Arc::clone(&vault));
        let store = eva_plugins::PluginStore::with_default_catalog(tmp.path(), open()).unwrap();
        let secrets = BTreeMap::from([("sign_in".to_string(), r#"{"access":"demo"}"#.to_string())]);
        store.save_account("notion", "Notion", &BTreeMap::new(), &secrets, None, &[]).unwrap();
        let notion = |report: PluginsReport| report.plugins.into_iter().find(|p| p.id == "notion").unwrap();

        let row = notion(plugins_with_vault(tmp.path(), open()).unwrap());
        assert_eq!(row.sign_in.as_deref(), Some("https://mcp.notion.com/mcp"));
        assert!(row.added && !row.needs_key && row.accounts[0].ready && row.accounts[0].signed_in);
        assert_eq!((row.key_state, row.accounts[0].key_state), (PluginKeyState::Ready, PluginKeyState::Ready));
        assert_eq!(row.accounts[0].runs.as_deref(), Some("https://mcp.notion.com/mcp"));

        // A key store that does not answer says nothing about how the account is connected.
        let row = notion(plugins_with_vault(tmp.path(), eva_plugins::UnavailableVault).unwrap());
        assert!(row.accounts[0].signed_in && row.accounts[0].key_state == PluginKeyState::Unknown);
    }

    #[test]
    fn plugins_with_vault_reports_key_state_and_unknown_when_vault_unreachable() {
        let tmp = TempDir::new("plugins");
        let catalog = eva_plugins::Catalog::default_shipped().unwrap();
        let token_service = catalog
            .entries()
            .iter()
            .find(|e| {
                e.fields.iter().any(|f| f.secret && f.required)
                    && e.fields.iter().all(|f| !f.required || f.secret)
            })
            .expect("catalogue has a service with a required secret");
        let secret_slot = token_service
            .fields
            .iter()
            .find(|f| f.secret && f.required)
            .unwrap()
            .slot
            .clone();

        let secret_value = "test-vault-credential-value-987654";
        let shared = std::sync::Arc::new(eva_plugins::MemoryVault::new());
        let store = eva_plugins::PluginStore::with_default_catalog(
            tmp.path(),
            SharedMemoryVault(std::sync::Arc::clone(&shared)),
        )
        .unwrap();
        let mut secrets = BTreeMap::new();
        secrets.insert(secret_slot.clone(), secret_value.to_string());
        let saved = store
            .save_account(
                &token_service.id,
                "Primary",
                &BTreeMap::new(),
                &secrets,
                None,
                &[],
            )
            .unwrap();

        let reads_before = shared.reads();
        let report = plugins_with_vault(
            tmp.path(),
            SharedMemoryVault(std::sync::Arc::clone(&shared)),
        )
        .expect("plugins_with_vault succeeds with MemoryVault");
        assert_eq!(
            shared.reads(),
            reads_before,
            "listing plugins must never call vault.get() to read secret values"
        );
        assert!(report.checked_at.ends_with('Z'));
        assert_eq!(report.plugins.len(), catalog.entries().len());

        let entry = report
            .plugins
            .iter()
            .find(|p| p.id == token_service.id)
            .unwrap();
        assert!(entry.added);
        assert!(!entry.needs_key);
        assert_eq!(entry.key_state, PluginKeyState::Ready);
        assert_eq!(entry.account_id.as_deref(), Some(saved.id.as_str()));
        assert_eq!(entry.accounts.len(), 1);
        assert_eq!(entry.accounts[0].id, saved.id);
        assert_eq!(entry.accounts[0].label, "Primary");
        assert!(entry.accounts[0].ready);
        assert!(!entry.accounts[0].needs_key);
        assert_eq!(entry.accounts[0].key_state, PluginKeyState::Ready);
        assert!(!entry.fields.is_empty());
        assert!(entry.fields.iter().any(|f| f.key == secret_slot && f.secret && f.required));
        assert!(!entry.setup_steps.is_empty());
        assert!(!entry.transport.is_empty());
        assert!(!entry.summary.is_empty());

        let json = serde_json::to_string(&report).unwrap();
        assert!(
            !json.contains(secret_value),
            "plugin report must never contain vault secret values"
        );
        let parsed: PluginsReport = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, report);

        // When the vault cannot be reached, report key_state: "unknown" instead of guessing.
        let unreachable_report =
            plugins_with_vault(tmp.path(), eva_plugins::UnavailableVault).unwrap();
        let unreachable_entry = unreachable_report
            .plugins
            .iter()
            .find(|p| p.id == token_service.id)
            .unwrap();
        assert!(unreachable_entry.added);
        assert_eq!(unreachable_entry.key_state, PluginKeyState::Unknown);
        assert_eq!(unreachable_entry.accounts[0].key_state, PluginKeyState::Unknown);

        // Forget the secret -> added stays true, needs_key flips to true and key_state is needed.
        store
            .save_account(
                &token_service.id,
                "Primary",
                &BTreeMap::new(),
                &BTreeMap::new(),
                Some(&saved.id),
                &[secret_slot.as_str()],
            )
            .unwrap();
        let after_forget = plugins_with_vault(
            tmp.path(),
            SharedMemoryVault(std::sync::Arc::clone(&shared)),
        )
        .unwrap();
        let entry_after = after_forget
            .plugins
            .iter()
            .find(|p| p.id == token_service.id)
            .unwrap();
        assert!(entry_after.added);
        assert!(entry_after.needs_key);
        assert_eq!(entry_after.key_state, PluginKeyState::Needed);
        assert_eq!(entry_after.accounts[0].key_state, PluginKeyState::Needed);
    }

    #[test]
    fn default_data_dir_unifies_to_eva_runtime_with_legacy_fallback() {
        use std::ffi::OsStr;

        let tmp = TempDir::new("data-dir");
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();

        // 1. Explicit EVA_HOME always wins.
        let explicit = tmp.path().join("custom-eva");
        assert_eq!(
            resolve_default_data_dir(Some(explicit.as_os_str()), Some(&home)),
            explicit
        );

        // 2. Empty home/fresh install defaults to ~/.eva-runtime (matching eva-daemon).
        assert_eq!(
            resolve_default_data_dir(None, Some(&home)),
            home.join(".eva-runtime")
        );
        assert_eq!(
            resolve_default_data_dir(Some(OsStr::new("   ")), Some(&home)),
            home.join(".eva-runtime")
        );
        assert_eq!(detect_split_brain_data_dir(None, Some(&home)), None);

        // 3. Legacy fallback: ~/.eva-runtime has no integrations.json/machines.json while ~/.eva does.
        let legacy = home.join(".eva");
        std::fs::create_dir_all(&legacy).unwrap();
        std::fs::write(legacy.join("integrations.json"), "{}").unwrap();
        assert_eq!(resolve_default_data_dir(None, Some(&home)), legacy);

        // 4. Split-brain detection: ~/.eva-runtime has eva.toml while ~/.eva still has integrations.json.
        let runtime = home.join(".eva-runtime");
        std::fs::create_dir_all(&runtime).unwrap();
        std::fs::write(runtime.join("eva.toml"), "# config\n").unwrap();
        assert_eq!(
            detect_split_brain_data_dir(None, Some(&home)),
            Some(legacy.clone())
        );
        // Still falls back to legacy while runtime has no integrations.json/machines.json.
        assert_eq!(resolve_default_data_dir(None, Some(&home)), legacy);

        // 5. Once ~/.eva-runtime has integrations.json (or machines.json), ~/.eva-runtime wins.
        std::fs::write(runtime.join("integrations.json"), "{}").unwrap();
        assert_eq!(resolve_default_data_dir(None, Some(&home)), runtime);
        assert_eq!(
            detect_split_brain_data_dir(Some(explicit.as_os_str()), Some(&home)),
            None
        );
    }

    #[test]
    fn legacy_freehand_chat_round_trips_without_granting_project_access() {
        use eva_plugins::{Harness, MemoryVault, PluginStore, RowStatus};
        let tmp = TempDir::new("legacy-plugin-chat");
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let store = PluginStore::with_default_catalog(&data, MemoryVault::new()).unwrap();
        let id = "0123456789abcdef";
        let old = serde_json::json!({"version":1,"accounts":{(id):{
            "id":id,"name":"playwright-demo","label":"Demo","service":"playwright",
            "enabled":{"harnesses":{},"projects":{}},"allowed_tools":["read_page"]
        }}});
        std::fs::write(store.store_path(), old.to_string()).unwrap();
        let account = || {
            plugins_with_vault(&data, MemoryVault::new())
                .unwrap()
                .plugins
                .into_iter()
                .flat_map(|p| p.accounts)
                .find(|a| a.id == id)
                .unwrap()
        };
        assert_eq!(account().enabled_harnesses, ["eva", "freehand"]);
        assert!(account().freehand_chat_only);
        store.set_enabled(id, None, Some(tmp.path()), true, false).unwrap();
        let project_access = || {
            let rows = store.rows(tmp.path(), Harness::Freehand, &Default::default()).unwrap();
            assert_eq!(rows.len(), 1);
            rows[0].status.clone()
        };
        assert_eq!(project_access(), RowStatus::Off);
        store.set_account_engines(id, true, &[Harness::Freehand].into()).unwrap();
        assert_eq!(account().enabled_harnesses, ["eva", "freehand"]);
        assert_eq!(project_access(), RowStatus::Off);
        store.set_account_engines(id, false, &[Harness::Freehand, Harness::Omp].into()).unwrap();
        assert_eq!(account().enabled_harnesses, ["freehand", "omp"]);
        assert_eq!(project_access(), RowStatus::Off);
        store.set_harness_enabled(id, Harness::Freehand, false).unwrap();
        assert_eq!(account().enabled_harnesses, ["omp"]);
        store.set_harness_enabled(id, Harness::Omp, false).unwrap();
        assert!(account().enabled_harnesses.is_empty());
        assert!(!account().freehand_chat_only);
        assert_eq!(account().allowed_tools, ["read_page"]);
    }

    #[test]
    fn plugin_setup_checks_launchers_without_starting_servers() {
        let temp = TempDir::new("plugin-launchers");
        let programs = eva_plugins::FakeProgramLookup::new(&["node", "uv", "uvx"]);
        let report = plugins_with_programs(temp.path(), eva_plugins::MemoryVault::new(), &programs).unwrap();
        let setup = |id: &str| report.plugins.iter().find(|p| p.id == id).unwrap().setup.as_ref().unwrap();
        for id in ["playwright", "chrome-devtools"] {
            assert!(setup(id).installable && !setup(id).installed);
            let browser = setup(id).browser.as_ref().unwrap();
            assert!(!browser.installed && !browser.damaged);
            assert_eq!(browser.megabytes > 90, browser.supported);
            assert_eq!(browser.version, "159.0.8154.6");
        }
        assert!(setup("blender").browser.is_none());
        assert_eq!(setup("blender").installable, !cfg!(all(target_os = "macos", target_arch = "x86_64")));
        assert!(!setup("blender").installed);
        let reader = setup("firecrawl-local");
        let supported = cfg!(all(any(target_os = "linux", target_os = "macos"), any(target_arch = "aarch64", target_arch = "x86_64")));
        assert_eq!(reader.installable, supported);
        assert!(!reader.installed);
        assert_eq!(reader.launcher.as_deref(), supported.then_some("cargo"));
        assert_eq!(reader.missing_launcher.as_deref(), Some(if supported { "cargo" } else { "unsupported" }));
        assert_eq!(reader.launcher_docs_url.as_deref(), supported.then_some("https://rustup.rs/"));
        for id in ["firecrawl-free", "firecrawl-cloud", "github", "github-cli", "notion-cli"] {
            assert!(!setup(id).installable && !setup(id).installed);
        }
        assert!(!temp.path().join("plugin-adapters").exists());
        assert_eq!(setup("playwright").missing_launcher.as_deref(), Some("npx"));
        assert_eq!(setup("playwright").launcher_docs_url.as_deref(), Some("https://nodejs.org/en/download"));
        assert_eq!(setup("chrome-devtools").launcher.as_deref(), Some("npx"));
        assert_eq!(setup("chrome-devtools").application_url.as_deref(), Some("https://www.google.com/chrome/"));
        assert_eq!(setup("playwright").host_os, std::env::consts::OS);
        assert_eq!(setup("blender").application_url.as_deref(), Some("https://www.blender.org/download/"));
        assert_eq!(setup("firecrawl-cloud").application_url.as_deref(), Some("https://www.firecrawl.dev/app/api-keys"));
        assert_eq!(setup("slack").application_url, eva_plugins::catalog::slack_manifest_url());
        assert_eq!(setup("blender").missing_launcher.as_deref(), Some("git"));
        assert_eq!(setup("blender").launcher_docs_url.as_deref(), Some("https://git-scm.com/install/"));
        assert_eq!(setup("blender").launcher.as_deref(), Some("uvx"));
        let complete = eva_plugins::FakeProgramLookup::new(&["uv", "uvx", "git"]);
        let installed = plugins_with_programs(temp.path(), eva_plugins::MemoryVault::new(), &complete).unwrap();
        let blender = installed.plugins.iter().find(|p| p.id == "blender").unwrap().setup.as_ref().unwrap();
        assert!(blender.missing_launcher.is_none() && blender.launcher_docs_url.is_none());
        assert_eq!(setup("firecrawl-free").auth, eva_plugins::AuthKind::None);
        assert_eq!(setup("github").launcher, None);
        assert_eq!(setup("github-cli").missing_launcher.as_deref(), Some("gh"));
        assert_eq!(setup("github-cli").launcher_docs_url.as_deref(), Some("https://cli.github.com/"));
        assert_eq!(setup("notion-cli").missing_launcher.as_deref(), Some("ntn"));
        assert_eq!(setup("notion-cli").launcher_docs_url.as_deref(), Some("https://developers.notion.com/cli/get-started/installation"));
        let public = serde_json::to_string(&report).unwrap();
        assert!(!public.contains("Authorization"));
        assert!(!public.contains(temp.path().to_str().unwrap()));
    }

    #[test]
    fn plugins_report_exposes_account_details_catalog_metadata_and_cache_invalidation() {
        let tmp = TempDir::new("plugins-meta");
        let data = tmp.path().join("data");
        let project = tmp.path().join("demo-repo");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&project).unwrap();
        let canonical_project = std::fs::canonicalize(&project).unwrap();

        let shared = std::sync::Arc::new(eva_plugins::MemoryVault::new());
        let store = eva_plugins::PluginStore::with_default_catalog(
            &data,
            SharedMemoryVault(std::sync::Arc::clone(&shared)),
        )
        .unwrap();

        let cache = LocalCache::with_ttl(Duration::from_secs(60));
        let before = cache
            .plugins_with_vault(&data, SharedMemoryVault(std::sync::Arc::clone(&shared)), false)
            .unwrap();
        let gitlab_before = before.plugins.iter().find(|p| p.id == "gitlab").unwrap();
        assert!(!gitlab_before.added);
        assert_eq!(gitlab_before.account_id, None);
        assert!(gitlab_before.accounts.is_empty());
        assert_eq!(gitlab_before.transport, "stdio");
        assert!(gitlab_before
            .fields
            .iter()
            .any(|f| f.key == "api_url" && !f.secret && f.default.is_some()));
        assert!(gitlab_before
            .fields
            .iter()
            .any(|f| f.key == "token" && f.secret && f.required));
        assert!(!gitlab_before.setup_steps.is_empty());

        // Add an account on disk with enabled harness, project, and allowed tool.
        let secret_val = "gl-secret-demo-token-445566";
        let mut fields = BTreeMap::new();
        fields.insert("api_url".to_string(), "https://gitlab.example.com/api/v4".to_string());
        let mut secrets = BTreeMap::new();
        secrets.insert("token".to_string(), secret_val.to_string());
        let saved = store
            .save_account("gitlab", "Team", &fields, &secrets, None, &[])
            .unwrap();
        store
            .set_enabled(
                &saved.id,
                Some(eva_plugins::Harness::Freehand),
                Some(&canonical_project),
                true,
                false,
            )
            .unwrap();
        store.allow_tool(&saved.id, "list_projects").unwrap();

        // Still cached until invalidated.
        let cached = cache
            .plugins_with_vault(&data, SharedMemoryVault(std::sync::Arc::clone(&shared)), false)
            .unwrap();
        assert!(!cached
            .plugins
            .iter()
            .find(|p| p.id == "gitlab")
            .unwrap()
            .added);

        // Invalidate plugins cache -> immediately reflects the write even with fresh=false.
        cache.invalidate_plugins();
        let after = cache
            .plugins_with_vault(&data, SharedMemoryVault(std::sync::Arc::clone(&shared)), false)
            .unwrap();
        let gitlab_after = after.plugins.iter().find(|p| p.id == "gitlab").unwrap();
        let google = after
            .plugins
            .iter()
            .find(|p| p.id == "google-workspace")
            .unwrap();
        assert!(google.read_only_enforced);
        assert!(google
            .read_only_note
            .as_deref()
            .unwrap()
            .contains("--read-only"));
        let playwright = after.plugins.iter().find(|p| p.id == "playwright").unwrap();
        assert!(!playwright.read_only_enforced);
        assert!(gitlab_after.added);
        assert_eq!(gitlab_after.account_id.as_deref(), Some(saved.id.as_str()));
        assert_eq!(gitlab_after.accounts.len(), 1);
        let acct = &gitlab_after.accounts[0];
        assert_eq!(acct.id, saved.id);
        assert_eq!(acct.name, "gitlab-team");
        assert_eq!(acct.label, "Team");
        assert!(acct.ready);
        // GitLab lists all of its tools from the start, and what changes something asks.
        assert!(!acct.read_only);
        assert_eq!(acct.allowed_tools, vec!["list_projects"]);
        assert_eq!(
            acct.fields.get("api_url").map(String::as_str),
            Some("https://gitlab.example.com/api/v4")
        );
        assert_eq!(acct.enabled_harnesses, vec!["eva", "freehand"]);
        assert_eq!(acct.enabled_projects.len(), 1);

        let json = serde_json::to_string(&after).unwrap();
        assert!(!json.contains(secret_val));

        // Full invalidate_cache also clears plugins.
        cache.invalidate_cache();
        let reloaded = cache
            .plugins_with_vault(&data, SharedMemoryVault(std::sync::Arc::clone(&shared)), false)
            .unwrap();
        assert!(reloaded
            .plugins
            .iter()
            .find(|p| p.id == "gitlab")
            .unwrap()
            .added);
    }

    struct FakeKitsEnv;

    impl eva_kits::HostEnv for FakeKitsEnv {
        fn platform(&self) -> &str {
            "linux"
        }

        fn env_var(&self, _name: &str) -> Option<String> {
            None
        }

        fn home_dir(&self) -> Option<PathBuf> {
            Some(PathBuf::from("/home/user"))
        }

        fn is_file(&self, _path: &str) -> bool {
            false
        }

        fn which(&self, _program: &str) -> bool {
            false
        }
    }

    #[test]
    fn kits_and_suggest_kits_validate_folder_and_round_trip() {
        let report = kits_with(&FakeKitsEnv);
        assert!(report.checked_at.ends_with('Z'));
        assert!(!report.kits.is_empty());
        assert!(report.kits.iter().any(|k| !k.skills.is_empty()));
        let json = serde_json::to_string(&report).unwrap();
        let parsed: KitsReport = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, report);

        let tmp = TempDir::new("kits-suggest");
        std::fs::write(
            tmp.path().join("package.json"),
            r#"{"name":"demo-repo","dependencies":{"react":"19.0.0"}}"#,
        )
        .unwrap();
        let suggested = suggest_kits(tmp.path()).unwrap();
        assert!(suggested.checked_at.ends_with('Z'));
        assert!(!suggested.suggested.is_empty());
        let sjson = serde_json::to_string(&suggested).unwrap();
        let sparsed: KitSuggestionReport = serde_json::from_str(&sjson).unwrap();
        assert_eq!(sparsed, suggested);

        // Nonexistent path and regular file both fail with BadRequest.
        assert!(matches!(
            suggest_kits(&tmp.path().join("does-not-exist")),
            Err(LocalError::BadRequest(_))
        ));
        assert!(matches!(
            suggest_kits(&tmp.path().join("package.json")),
            Err(LocalError::BadRequest(_))
        ));
    }

    struct FakeSessionsEnv {
        home: PathBuf,
        data: PathBuf,
    }

    impl eva_sessions::Env for FakeSessionsEnv {
        fn home_dir(&self) -> Option<PathBuf> {
            Some(self.home.clone())
        }

        fn data_dir(&self) -> Option<PathBuf> {
            Some(self.data.clone())
        }

        fn var(&self, _name: &str) -> Option<String> {
            None
        }

        fn is_windows(&self) -> bool {
            false
        }
    }

    #[test]
    fn sessions_with_returns_titles_and_turn_counts_without_message_text() {
        let tmp = TempDir::new("sessions");
        let home = tmp.path().join("home");
        let data = tmp.path().join("data");
        let project = tmp.path().join("demo-repo");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&project).unwrap();

        let encoded = project
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>();
        let claude_dir = home.join(".claude").join("projects").join(encoded);
        std::fs::create_dir_all(&claude_dir).unwrap();

        let secret_body = "PRIVATE_ASSISTANT_BODY_NEVER_EXPOSED_777";
        let transcript = format!(
            "{}\n{}\n",
            serde_json::json!({
                "type": "user",
                "sessionId": "sess-123",
                "cwd": project.to_string_lossy(),
                "timestamp": "2026-12-04T00:00:00Z",
                "message": { "role": "user", "content": "Fix the build script" }
            }),
            serde_json::json!({
                "type": "assistant",
                "sessionId": "sess-123",
                "cwd": project.to_string_lossy(),
                "timestamp": "2026-12-04T00:01:00Z",
                "message": { "role": "assistant", "content": [{ "type": "text", "text": secret_body }] }
            })
        );
        std::fs::write(claude_dir.join("sess-123.jsonl"), transcript).unwrap();

        let env = FakeSessionsEnv { home, data };
        let report = sessions_with(&env, &project, 10).unwrap();
        assert!(report.checked_at.ends_with('Z'));
        assert_eq!(report.sessions.len(), 1);
        let row = &report.sessions[0];
        assert_eq!(row.tool, "Claude Code");
        assert_eq!(row.title, "Fix the build script");
        assert!(!row.when.is_empty());
        assert_eq!(row.turns, Some(2));

        let json = serde_json::to_string(&report).unwrap();
        assert!(
            !json.contains(secret_body),
            "sessions report must never include transcript message text"
        );
        let parsed: SessionsReport = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, report);

        assert!(matches!(
            sessions_with(&env, &tmp.path().join("missing-dir"), 10),
            Err(LocalError::BadRequest(_))
        ));
    }

    #[test]
    fn carry_session_with_creates_idempotent_eva_session_and_validates_inputs() {
        let tmp = TempDir::new("carry-session");
        let home = tmp.path().join("home");
        let data = tmp.path().join("data");
        let project = tmp.path().join("demo-repo");
        let target_dir = tmp.path().join("eva-sessions");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&project).unwrap();

        let encoded = project
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>();
        let claude_dir = home.join(".claude").join("projects").join(encoded);
        std::fs::create_dir_all(&claude_dir).unwrap();

        let transcript = format!(
            "{}\n{}\n",
            serde_json::json!({
                "type": "user",
                "sessionId": "sess-carry-1",
                "cwd": project.to_string_lossy(),
                "timestamp": "2026-12-04T00:00:00Z",
                "message": { "role": "user", "content": "Review the API routes" }
            }),
            serde_json::json!({
                "type": "assistant",
                "sessionId": "sess-carry-1",
                "cwd": project.to_string_lossy(),
                "timestamp": "2026-12-04T00:01:00Z",
                "message": { "role": "assistant", "content": [{ "type": "text", "text": "Everything looks good." }] }
            })
        );
        std::fs::write(claude_dir.join("sess-carry-1.jsonl"), transcript).unwrap();

        let env = FakeSessionsEnv { home, data };
        let listed = sessions_with(&env, &project, 10).unwrap();
        assert_eq!(listed.sessions.len(), 1);
        let row_id = listed.sessions[0].id.clone();

        let first = carry_session_with(&env, &project, &row_id, &target_dir).unwrap();
        assert!(first.id.starts_with("carry-"));
        assert_eq!(first.source_tool, "Claude Code");
        assert_eq!(first.source_id, "sess-carry-1");
        assert_eq!(first.source_title, "Review the API routes");
        assert_eq!(first.message_count, 3); // provenance system note + 2 turns
        assert_eq!(
            first.continue_command,
            format!("eva chat --session {}", first.id)
        );

        // Carrying the same session twice returns the exact same Eva session.
        let second = carry_session_with(&env, &project, &row_id, &target_dir).unwrap();
        assert_eq!(second.id, first.id);
        assert_eq!(second.message_count, first.message_count);
        assert_eq!(second.continue_command, first.continue_command);

        // Bad folder -> BadRequest.
        assert!(matches!(
            carry_session_with(&env, &tmp.path().join("nope"), &row_id, &target_dir),
            Err(LocalError::BadRequest(_))
        ));
        // Blank or malformed ID -> BadRequest.
        assert!(matches!(
            carry_session_with(&env, &project, "   ", &target_dir),
            Err(LocalError::BadRequest(_))
        ));
        assert!(matches!(
            carry_session_with(&env, &project, "not-a-hex-id", &target_dir),
            Err(LocalError::BadRequest(_))
        ));
        // Valid 64-hex ID that does not exist -> NotFound.
        let missing_id = "f".repeat(64);
        assert!(matches!(
            carry_session_with(&env, &project, &missing_id, &target_dir),
            Err(LocalError::NotFound(_))
        ));
    }

    #[test]
    fn lanes_with_probe_preserves_order_redacts_addresses_and_keys_and_caches() {
        assert_eq!(
            host_only("https://user:pass@api.example.com:8443/v1/chat?k=1"),
            Some("api.example.com".to_string())
        );
        assert_eq!(
            host_only("http://[::1]:8080/v1"),
            Some("::1".to_string())
        );
        assert_eq!(host_only("   "), None);

        let secret_key = "sk-test-secret-lane-key-12345";
        let lanes = vec![
            eva_router::Lane {
                id: "vertex_primary".to_string(),
                label: "Primary Cloud".to_string(),
                enabled: true,
                kind: eva_router::LaneKind::Vertex {
                    project_id: "demo-project".to_string(),
                    location: "global".to_string(),
                    model: "gemini-pro".to_string(),
                    fast_model: "gemini-flash".to_string(),
                    api_key: None,
                    credentials_file: None,
                },
                purposes: Vec::new(),
                limits: eva_router::LaneLimits::default(),
                read_only: false,
            },
            eva_router::Lane {
                id: "remote_openai".to_string(),
                label: "Remote Server".to_string(),
                enabled: true,
                kind: eva_router::LaneKind::OpenAi {
                    base_url: "https://user:pw@llm.example.com:8443/v1/secret-path".to_string(),
                    model: "demo-model".to_string(),
                    api_key: secret_key.to_string(),
                    service: String::new(),
                },
                purposes: Vec::new(),
                limits: eva_router::LaneLimits::default(),
                read_only: true,
            },
            eva_router::Lane {
                id: "cli_fallback".to_string(),
                label: String::new(),
                enabled: false,
                kind: eva_router::LaneKind::Cli {
                    bin: "omp".to_string(),
                    args: Vec::new(),
                    preset: "fast".to_string(),
                    probe_bin: String::new(),
                },
                purposes: Vec::new(),
                limits: eva_router::LaneLimits::default(),
                read_only: false,
            },
        ];

        let calls = AtomicUsize::new(0);
        let cache = LocalCache::with_ttl(Duration::from_secs(60));
        let make_probe = || {
            calls.fetch_add(1, Ordering::SeqCst);
            vec![
                eva_router::EndpointHealth {
                    tier: "vertex_primary".to_string(),
                    label: "Primary Cloud".to_string(),
                    base_url: "vertex://demo-project/global".to_string(),
                    model: "gemini-pro".to_string(),
                    enabled: true,
                    reachable: true,
                    needs_reauth: false,
                    detail: "Synthetic account name in ADC output".to_string(),
                    next_step: String::new(),
                    available_models: Vec::new(),
                },
                eva_router::EndpointHealth {
                    tier: "remote_openai".to_string(),
                    label: "Remote Server".to_string(),
                    base_url: "https://user:pw@llm.example.com:8443/v1/secret-path".to_string(),
                    model: "demo-model".to_string(),
                    enabled: true,
                    reachable: false,
                    needs_reauth: false,
                    detail: format!(
                        "failed to reach https://user:pw@llm.example.com:8443/v1/secret-path with {secret_key}"
                    ),
                    next_step: String::new(),
                    available_models: Vec::new(),
                },
                eva_router::EndpointHealth {
                    tier: "cli_fallback".to_string(),
                    label: "cli_fallback".to_string(),
                    base_url: "omp".to_string(),
                    model: "fast".to_string(),
                    enabled: false,
                    reachable: false,
                    needs_reauth: false,
                    detail: "disabled".to_string(),
                    next_step: String::new(),
                    available_models: Vec::new(),
                },
            ]
        };

        let first = cache.lanes_with_probe(&lanes, |_| make_probe(), false);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(first.lanes.len(), 3);
        assert_eq!(first.lanes[0].id, "vertex_primary");
        assert_eq!(first.lanes[0].kind, "Google Vertex");
        assert!(first.lanes[0].enabled);
        assert!(!first.lanes[0].read_only);
        assert_eq!(first.lanes[0].host, None);
        assert!(first.lanes[0].reachable);
        assert!(first.lanes[0].detail.contains("Model access has not been tested"));
        assert!(!first.lanes[0].detail.contains("Synthetic account"));

        assert_eq!(first.lanes[1].id, "remote_openai");
        assert_eq!(first.lanes[1].kind, "OpenAI-compatible server");
        assert!(first.lanes[1].read_only);
        assert_eq!(first.lanes[1].host.as_deref(), Some("llm.example.com"));
        assert!(!first.lanes[1].reachable);

        assert_eq!(first.lanes[2].id, "cli_fallback");
        assert_eq!(first.lanes[2].label, "cli_fallback");
        assert_eq!(first.lanes[2].kind, "Command-line tool");
        assert!(!first.lanes[2].enabled);
        assert_eq!(first.lanes[2].host, None);

        let json = serde_json::to_string(&first).unwrap();
        assert!(!json.contains(secret_key), "lanes JSON must never leak api_key");
        assert!(!json.contains("user:pw"), "lanes JSON must never leak credentials");
        assert!(!json.contains("8443"), "lanes JSON must not leak full address/port");
        assert!(!json.contains("secret-path"), "lanes JSON must not leak URL path");

        // Second call within TTL hits cache.
        let second = cache.lanes_with_probe(&lanes, |_| make_probe(), false);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(second, first);

        // fresh=true bypasses cache.
        let _third = cache.lanes_with_probe(&lanes, |_| make_probe(), true);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}

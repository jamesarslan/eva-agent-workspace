use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

use serde::{Deserialize, Serialize};

/// Which chat engine answers turns for an agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatEngine {
    /// Existing router + optional subprocess tool path (default, unchanged).
    #[default]
    Classic,
    /// Eva's built-in Rust agent harness (`eva-turns` / `eva-harness`).
    Harness,
    /// Microsoft FreeHand interactive ACP / NDJSON agent harness.
    #[serde(rename = "freehand")]
    Freehand,
    /// Oh-My-Pi (OMP) CLI agent (`omp -p --no-session --mode json`).
    Omp,
    /// Pi CLI on an explicitly selected API connection.
    Pi,
    /// Claude Code CLI agent (`claude -p --output-format stream-json --verbose`).
    Claude,
    /// OpenAI Codex CLI agent (`codex exec --json -`).
    Codex,
    /// Google Antigravity CLI agent (`agy -p --output-format stream-json`).
    Agy,
}

impl ChatEngine {
    pub fn as_str(self) -> &'static str {
        match self {
            ChatEngine::Classic => "classic",
            ChatEngine::Harness => "harness",
            ChatEngine::Freehand => "freehand",
            ChatEngine::Omp => "omp",
            ChatEngine::Pi => "pi",
            ChatEngine::Claude => "claude",
            ChatEngine::Codex => "codex",
            ChatEngine::Agy => "agy",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "classic" => Some(ChatEngine::Classic),
            "harness" => Some(ChatEngine::Harness),
            "freehand" => Some(ChatEngine::Freehand),
            "omp" => Some(ChatEngine::Omp),
            "pi" => Some(ChatEngine::Pi),
            "claude" => Some(ChatEngine::Claude),
            "codex" => Some(ChatEngine::Codex),
            "agy" => Some(ChatEngine::Agy),
            _ => None,
        }
    }
}

/// Normalize a chat mode string (`"chat"`, `"freeform"`, `"plan"`, or `"build"`).
pub fn normalize_chat_mode(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "chat" => Some("chat"),
        "freeform" => Some("freeform"),
        "plan" => Some("plan"),
        "build" => Some("build"),
        _ => None,
    }
}

/// Settings for Microsoft FreeHand integration under `[freehand]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreehandConfig {
    /// Whether FreeHand is enabled for chat/planning turns.
    #[serde(default)]
    pub enabled: bool,
    /// Optional explicit path to the `freehand` binary.
    #[serde(default)]
    pub bin: Option<String>,
    /// Optional model slug override passed to FreeHand.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional reasoning effort (`low`, `medium`, `high`, `xhigh`, `max`).
    #[serde(default)]
    pub effort: Option<String>,
    /// Provider (`default`, `vertex`, `openai-responses`, `openai-chat`, `anthropic`, `copilot`).
    #[serde(default)]
    pub provider: Option<String>,
    /// Optional OpenAI-compatible API base URL for `openai-chat` local models.
    #[serde(default)]
    pub api_base: Option<String>,
    /// Optional Eva local lane ID to resolve `api_base` and `model` from.
    #[serde(default)]
    pub local_lane: Option<String>,
    /// Whether thinking/reasoning tokens are enabled for local Qwen/llama.cpp models (default true).
    #[serde(default = "default_true")]
    pub enable_thinking: bool,
    /// Optional context window override for local `openai-chat` models.
    #[serde(default)]
    pub context_window: Option<u64>,
    /// When a FreeHand chat turn fails because the active connection (for example Google Vertex
    /// AI) reached a quota or rate limit, switch FreeHand to the ChatGPT plan and try the turn
    /// once more (default true). Needs a ChatGPT sign-in in FreeHand. Never switches back by itself.
    #[serde(default = "default_true")]
    pub switch_on_limit: bool,
}

impl Default for FreehandConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bin: None,
            model: None,
            effort: None,
            provider: None,
            api_base: None,
            local_lane: None,
            enable_thinking: true,
            context_window: None,
            switch_on_limit: true,
        }
    }
}

/// Settings for Eva's interactive web terminal under `[terminal]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalDaemonConfig {
    /// Whether interactive web terminal sessions are enabled (default true).
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Maximum concurrent terminal sessions (default 4).
    #[serde(default = "default_terminal_max_sessions")]
    pub max_sessions: usize,
    /// Idle timeout in seconds before closing an inactive terminal session (default 1800).
    #[serde(default = "default_terminal_idle_timeout_secs")]
    pub idle_timeout_secs: u64,
    /// Optional shell override (e.g. `/bin/bash`, `pwsh`).
    #[serde(default)]
    pub shell: Option<String>,
    /// Optional default working directory (`~/` expanded).
    #[serde(default)]
    pub default_cwd: Option<String>,
    /// Optional list of allowed root directories (`~/` expanded).
    #[serde(default)]
    pub allowed_cwd_roots: Vec<String>,
}

fn default_terminal_max_sessions() -> usize {
    eva_terminal::DEFAULT_MAX_SESSIONS
}

fn default_terminal_idle_timeout_secs() -> u64 {
    eva_terminal::DEFAULT_IDLE_TIMEOUT_SECS
}

impl Default for TerminalDaemonConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_sessions: default_terminal_max_sessions(),
            idle_timeout_secs: default_terminal_idle_timeout_secs(),
            shell: None,
            default_cwd: None,
            allowed_cwd_roots: Vec::new(),
        }
    }
}

impl TerminalDaemonConfig {
    /// Convert daemon `[terminal]` config into an [`eva_terminal::TerminalConfig`].
    pub fn to_terminal_config(&self) -> eva_terminal::TerminalConfig {
        eva_terminal::TerminalConfig {
            enabled: self.enabled,
            max_sessions: self.max_sessions.max(1),
            idle_timeout_secs: self.idle_timeout_secs,
            ticket_ttl_secs: eva_terminal::DEFAULT_TICKET_TTL_SECS,
            default_cwd: self
                .default_cwd
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(expand_tilde),
            shell: self
                .shell
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            allowed_cwd_roots: self
                .allowed_cwd_roots
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(expand_tilde)
                .collect(),
        }
    }
}

/// Runtime override applied by `PUT /api/settings/harness` without requiring a daemon restart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HarnessRuntimeChoice {
    pub chat_engine: Option<ChatEngine>,
    pub chat_mode: Option<String>,
    pub freehand: Option<FreehandConfig>,
}

/// Shared interior-mutable runtime harness choice (mirrors [`LaneChoiceCell`]).
#[derive(Clone, Debug, Default)]
pub struct HarnessChoiceCell(Arc<RwLock<HarnessRuntimeChoice>>);

impl HarnessChoiceCell {
    pub fn get(&self) -> HarnessRuntimeChoice {
        self.0
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|p| p.into_inner().clone())
    }

    pub fn set(&self, choice: HarnessRuntimeChoice) {
        match self.0.write() {
            Ok(mut g) => *g = choice,
            Err(p) => *p.into_inner() = choice,
        }
    }
}

/// Optional per-agent overrides under `[agents.<id>]`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AgentConfig {
    /// Override the top-level `chat_engine` for this agent.
    #[serde(default)]
    pub chat_engine: Option<ChatEngine>,
    /// Confined workspace folder for harness file/command tools.
    #[serde(default)]
    pub workspace: Option<String>,
    /// Starter kits whose skills are offered to this agent (e.g. `["general", "web"]`).
    #[serde(default)]
    pub kits: Option<Vec<String>>,
    /// Plugin accounts this agent may use: `["all"]`, a list of account IDs, or `[]`.
    #[serde(default)]
    pub plugins: Option<Vec<String>>,
}

/// Which plugin accounts an agent may use in harness chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginSelection {
    All,
    Accounts(Vec<String>),
    /// A subset of catalog accounts for one conversation. A custom MCP
    /// server with the same slug must never match one of these IDs.
    CatalogOnly(Vec<String>),
    /// Custom MCP server names never collide with account IDs.
    Scoped { accounts: Vec<String>, servers: Vec<String> },
    None,
}

impl PluginSelection {
    pub fn allows_account(&self, id: &str) -> bool {
        match self {
            Self::All => true,
            Self::None => false,
            Self::Accounts(ids) | Self::CatalogOnly(ids) => ids.iter().any(|a| a == id),
            Self::Scoped { accounts, .. } => accounts.iter().any(|a|a==id),
        }
    }

    pub fn allows_custom(&self, id: &str) -> bool {
        match self {
            Self::All => true,
            Self::Accounts(ids) => ids
                .iter()
                .any(|a| a == id || a.strip_prefix("custom:") == Some(id)),
            Self::CatalogOnly(_) | Self::None => false,
            Self::Scoped { servers, .. } => servers.iter().any(|s|s==id),
        }
    }

    /// Intersect with agent policy. A chat can only remove permissions.
    pub fn within(self, limit: Option<&[String]>) -> Self {
        let Some(ids) = limit else { return self };
        let filtered: Vec<_> = ids.iter()
            .filter(|id| self.allows_account(id))
            .cloned()
            .collect();
        if filtered.is_empty() { Self::None } else { Self::CatalogOnly(filtered) }
    }
}

/// Harness chat settings under `[chat]`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ChatConfig {
    /// Seconds a harness chat turn waits for the user to approve a risky step (default 180).
    #[serde(default = "default_approval_wait_secs")]
    pub approval_wait_secs: u64,
    /// Fall back once to the classic chat engine when the harness engine cannot answer (default true).
    #[serde(default = "default_true")]
    pub fallback_to_classic: bool,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            approval_wait_secs: default_approval_wait_secs(),
            fallback_to_classic: true,
        }
    }
}

/// Web reading and search settings under `[web]` for harness turns.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WebToolsConfig {
    /// Whether web tools (`read_page`, and `search_web` when `reader_url` is set) are offered.
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Optional base URL of a Firecrawl-compatible page-reading and search service.
    /// When empty, `read_page` uses the built-in HTML reader and `search_web` is not offered.
    #[serde(default)]
    pub reader_url: String,
    /// Name of the environment variable (or `secrets.env` key) holding the bearer token for
    /// `reader_url`, if it needs one. The key itself never goes in `eva.toml`.
    #[serde(default)]
    pub reader_key_env: String,
    /// Maximum words returned per `read_page` slice.
    #[serde(default = "default_web_max_words")]
    pub max_words: usize,
    /// Per-request timeout in seconds for page fetches and reader service calls.
    #[serde(default = "default_web_timeout_secs")]
    pub timeout_secs: u64,
    /// Maximum response size in bytes accepted when fetching a page.
    #[serde(default = "default_web_max_response_bytes")]
    pub max_response_bytes: usize,
    /// Maximum number of HTTP redirects followed when fetching a page directly.
    #[serde(default = "default_web_max_redirects")]
    pub max_redirects: usize,
    /// Hostnames on the user's own network that `read_page` may read despite resolving to
    /// non-public addresses.
    #[serde(default)]
    pub allow_hosts: Vec<String>,
}

impl Default for WebToolsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            reader_url: String::new(),
            reader_key_env: String::new(),
            max_words: default_web_max_words(),
            timeout_secs: default_web_timeout_secs(),
            max_response_bytes: default_web_max_response_bytes(),
            max_redirects: default_web_max_redirects(),
            allow_hosts: Vec::new(),
        }
    }
}

impl WebToolsConfig {
    /// Convert `[web]` settings into an [`eva_webtools::WebConfig`], loading any API key from
    /// the environment variable (or `secrets.env`) named by `reader_key_env`.
    pub fn to_webtools_config(&self) -> eva_webtools::WebConfig {
        let mut out = eva_webtools::WebConfig::default();
        out.allowed_hosts = self
            .allow_hosts
            .iter()
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty())
            .collect();
        out.max_words = self.max_words.max(1);
        out.timeout = std::time::Duration::from_secs(self.timeout_secs.max(1));
        out.max_response_bytes = self.max_response_bytes.max(1024);
        out.max_redirects = self.max_redirects;

        let url = self.reader_url.trim();
        if !url.is_empty() {
            let mut fc = eva_webtools::FirecrawlConfig::new(url);
            let key_env = self.reader_key_env.trim();
            if !key_env.is_empty() {
                if let Some(secret) = load_secret(key_env) {
                    fc = fc.with_api_key(secret);
                }
            }
            out.firecrawl = Some(fc);
        }
        out
    }
}

/// Model routing settings under `[router]`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouterConfig {
    /// Extra seconds a command-line model lane may run past its own `timeout_secs` (minimum 15s).
    /// When omitted (old settings files), command-line lanes are not stopped at a time limit.
    /// Set to `0` to stop at the lane's own limit.
    #[serde(default)]
    pub cli_timeout_grace_secs: Option<u64>,
}

/// Automatic evidence check settings under `[evidence_gate]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceGateConfig {
    /// Number of final judge calls to run (default 1, minimum 1).
    #[serde(default = "default_evidence_judges")]
    pub judges: usize,
    /// Overall time limit in seconds for one evidence check.
    /// When omitted (old settings files), no overall time limit is enforced.
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    /// Run the two Stage 1 small check agents (`code_flag_risk` and `evidence_claim_match`)
    /// before the final judge (default true for old settings files; new setups set false).
    #[serde(default = "default_true")]
    pub small_checks: bool,
}

fn default_evidence_judges() -> usize { 1 }

impl Default for EvidenceGateConfig {
    fn default() -> Self {
        Self {
            judges: default_evidence_judges(),
            timeout_secs: None,
            small_checks: true,
        }
    }
}

impl EvidenceGateConfig {
    /// Effective number of judge calls (at least 1).
    pub fn effective_judges(&self) -> usize {
        self.judges.max(1)
    }

    /// Overall deadline, if configured.
#[allow(dead_code)]
    pub fn timeout(&self) -> Option<std::time::Duration> {
        self.timeout_secs.map(|s| std::time::Duration::from_secs(s.max(1)))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EvaConfig {
    /// Optional display name of the owner (empty by default).
    #[serde(default)]
    pub owner_name: String,
    /// Extra words or names that trigger a live tool look-up (empty by default).
    #[serde(default)]
    pub live_lookup_words: Vec<String>,
    /// Chat engine for agent turns: `"classic"` (default), `"harness"`, or `"freehand"`.
    #[serde(default)]
    pub chat_engine: ChatEngine,
    /// Default chat interaction mode (`"chat"`, `"plan"`, or `"build"`).
    #[serde(default)]
    pub chat_mode: Option<String>,
    /// Per-agent settings (`[agents.<id>]`), allowing one agent to opt into `"harness"` or set a workspace.
    #[serde(default)]
    pub agents: BTreeMap<String, AgentConfig>,
    /// Microsoft FreeHand harness configuration (`[freehand]`).
    #[serde(default)]
    pub freehand: FreehandConfig,
    /// Interactive Web Terminal configuration (`[terminal]`).
    #[serde(default)]
    pub terminal: TerminalDaemonConfig,
    /// Runtime harness/FreeHand overrides updated via `PUT /api/settings/harness` without restart.
    #[serde(skip)]
    pub harness_choice: HarnessChoiceCell,
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub workbench: WorkbenchPluginConfig,
    #[serde(default)]
    pub telegram: TelegramConfig,
    #[serde(default)]
    pub routines: RoutinesConfig,
    #[serde(default)]
    pub models: ModelsConfig,
    /// Ordered list of neutral model lanes (`[[lanes]]`). When non-empty, overrides `[models]`.
    #[serde(default)]
    pub lanes: Vec<LaneConfig>,
    /// True when both `[[lanes]]` and `[models]` were present in the loaded TOML.
    #[serde(skip)]
    pub lanes_override_models: bool,
    /// In-memory resolved lane keys and not-ready reasons (never serialized or printed in Debug).
    #[serde(skip)]
    pub lane_secrets: ResolvedLaneSecrets,
    /// The owner's runtime model order and lanes switched off (stored in the database, laid over
    /// the file by [`EvaConfig::effective_lanes`]). Shared by every clone of this config.
    #[serde(skip)]
    pub lane_choice: LaneChoiceCell,
    #[serde(default)]
    pub connectors: ConnectorsConfig,
    #[serde(default)]
    pub recordings: crate::notes::RecordingsConfig,
    /// v0.9.1: approval decisions that run a command.
    #[serde(default)]
    pub approvals: ApprovalsConfig,
    /// v0.9.2: run watching (`/api/runs`).
    #[serde(default)]
    pub runs: RunsConfig,
    /// Web reading and search tools for harness turns (`[web]`).
    #[serde(default)]
    pub web: WebToolsConfig,
    /// Harness chat settings (`[chat]`).
    #[serde(default)]
    pub chat: ChatConfig,
    /// Model routing settings (`[router]`).
    #[serde(default)]
    pub router: RouterConfig,
    /// Automatic evidence gate settings (`[evidence_gate]`).
    #[serde(default)]
    pub evidence_gate: EvidenceGateConfig,
}

/// In-memory resolved lane keys and readiness reasons. Never serialized to disk and never prints
/// secret values in `Debug` output.
#[derive(Clone, Default)]
pub struct ResolvedLaneSecrets {
    // Clones share each cached key. Removing an older Models connection
    // invalidates its matching configuration lane across all active views.
    keys: BTreeMap<String, Arc<RwLock<Option<String>>>>,
    not_ready: BTreeMap<String, String>,
}

impl std::fmt::Debug for ResolvedLaneSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedLaneSecrets")
            .field("resolved_count", &self.keys.len())
            .field("not_ready", &self.not_ready)
            .finish()
    }
}

/// The owner's choice of model order, laid over the lanes of the file (see `model_order`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LaneChoice {
    /// Lanes listed here come first, in this order; the rest keep their file order after them.
    pub order: Vec<String>,
    /// Lanes the owner has switched off.
    pub off: BTreeSet<String>,
    /// When the choice was stored (RFC 3339).
    pub changed_at: Option<String>,
    /// `"app"` (token route) or `"computer"` (local socket).
    pub changed_by: Option<String>,
}

/// Runtime holder of the owner's [`LaneChoice`]; `None` means "use the file's order". Clones share
/// the same holder, so a change reaches every part of Eva that holds the config.
#[derive(Clone, Debug, Default)]
pub struct LaneChoiceCell(Arc<RwLock<Option<LaneChoice>>>);

impl LaneChoiceCell {
    /// The stored choice, if any.
    pub fn get(&self) -> Option<LaneChoice> {
        self.0.read().map(|g| g.clone()).unwrap_or_else(|p| p.into_inner().clone())
    }

    /// Replace the stored choice (`None` goes back to the file's order).
    pub fn set(&self, choice: Option<LaneChoice>) {
        match self.0.write() {
            Ok(mut g) => *g = choice,
            Err(p) => *p.into_inner() = choice,
        }
    }
}

/// v0.9.2 `[runs]`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunsConfig {
    /// Folders a run's workspace may live in (a task naming a folder outside these is ignored).
    /// Empty (the default) means `["<workbench.default_repo>/.workspace"]`.
    #[serde(default)]
    pub workspace_roots: Vec<String>,
    /// Subfolder names whose files are listed but never sent (`kept_on_server`). Matched
    /// case-insensitively against every folder of a file's path inside the workspace: an entry
    /// matches when the folder name contains it, or, written as `=name`, only when it equals it.
    #[serde(default = "default_private_folders")]
    pub private_folders: Vec<String>,
}

pub fn default_private_folders() -> Vec<String> {
    ["backup", "dump", "secret", "credential", "private", "=sql"].iter().map(|s| s.to_string()).collect()
}

impl Default for RunsConfig {
    fn default() -> Self {
        Self { workspace_roots: Vec::new(), private_folders: default_private_folders() }
    }
}

/// v0.9.1 `[approvals]`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApprovalsConfig {
    /// A decision command (`wb approve` / `wb reject`) still running after this is killed and
    /// recorded as `uncertain` ("may have run").
    #[serde(default = "default_command_timeout")]
    pub command_timeout_secs: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_bind")]
    pub bind: String,
    #[serde(default)]
    pub cf_access_allowed_emails: Vec<String>,
    /// v0.9.0: route clearly single-source read-only questions to one fast per-source sub-agent.
    /// Off by default: measured 28-140 s against ~65 s for the heavier lane, with thinner answers.
    #[serde(default)]
    pub fast_single_source: bool,
    /// v0.9.2: also listen on the Unix socket `<EVA_HOME>/run/eva.sock` (health + evidence check
    /// only, no bearer; the socket file's 0600 permission is the check).
    #[serde(default = "default_true")]
    pub local_socket: bool,
    /// Optional address of the web interface (e.g. `https://eva.example.com`) included in bot notices.
    /// Empty by default; never built in.
    #[serde(default)]
    pub public_url: String,
}

impl ServerConfig {
    /// Configured interface URL when non-empty, or `None` when unset.
    pub fn effective_public_url(&self) -> Option<&str> {
        let trimmed = self.public_url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkbenchPluginConfig {
    #[serde(default = "default_wb_bin")]
    pub wb_bin: String,
    #[serde(default = "default_watcher_id")]
    pub watcher_id: String,
    #[serde(default = "default_poll_secs")]
    pub poll_interval_secs: u64,
    #[serde(default = "default_stall_secs")]
    pub stall_secs: u64,
    #[serde(default = "default_repo")]
    pub default_repo: String,
    /// Folder for one-off jobs that belong to no project (a picture, a 3D scene, an experiment),
    /// so they do not write into `default_repo`. A job asks for it with `"repo": "scratch"`; the
    /// folder is created when first used. Empty means the default, `~/eva-scratch`.
    #[serde(default = "default_scratch_repo")]
    pub scratch_repo: String,
    /// More folders a run may start in, each an absolute or `~/` path. A run starts only in
    /// `default_repo`, the scratch folder, one of these, or a folder inside one of them (see
    /// `crate::run_folders`). Empty by default.
    #[serde(default)]
    pub run_folders: Vec<String>,
    /// v0.9.4 run route: `"default"` (Eva chooses the agent per task) or `"agy-only"` (every run uses
    /// `agy-cli`). The owner's runtime choice (stored in the database) wins over this value.
    #[serde(default = "default_run_policy")]
    pub run_policy: String,
    /// v0.9.4: profile used when the orchestrator names none, or one that is unknown / not installed.
    #[serde(default = "default_wb_profile")]
    pub default_profile: String,
    /// The folders of the projects that are switched on. Never read from or written to eva.toml:
    /// `crate::route::effective_workbench` fills it from the database, and `crate::run_folders`
    /// lets runs start in these folders and inside them.
    #[serde(skip)]
    pub project_folders: Vec<PathBuf>,
}

impl WorkbenchPluginConfig {
    /// The scratch folder for jobs that belong to no project; never empty.
    pub fn effective_scratch_repo(&self) -> PathBuf {
        let trimmed = self.scratch_repo.trim();
        expand_tilde(if trimmed.is_empty() { DEFAULT_SCRATCH_REPO } else { trimmed })
    }

    /// Default code folder path when configured; `None` when empty/whitespace so callers never
    /// hand an empty path to a program.
#[allow(dead_code)]
    pub fn effective_default_repo(&self) -> Option<PathBuf> {
        let trimmed = self.default_repo.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(expand_tilde(trimmed))
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TelegramConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub bot_username: String,
    /// Strictly allowlisted Telegram numeric user IDs (nobody else can talk to Eva!)
    #[serde(default)]
    pub allowed_user_ids: Vec<i64>,
    /// Owner chat ID for proactive pushes (morning briefs, ADC expiry reminders, approvals)
    #[serde(default)]
    pub owner_chat_id: i64,
    /// Bot API base URL (v0.9.0). Default `https://api.telegram.org`; tests point it at a local fake.
    #[serde(default = "default_telegram_api_base")]
    pub api_base: String,
    /// Optional UTC hour (0-23) when quiet hours start for bot approval pushes.
    #[serde(default)]
    pub quiet_hours_start_utc: Option<u8>,
    /// Optional UTC hour (0-23) when quiet hours end for bot approval pushes.
    #[serde(default)]
    pub quiet_hours_end_utc: Option<u8>,
}

impl TelegramConfig {
    /// Returns true when `hour_utc` (0..24) falls inside configured quiet hours.
    /// Supports windows that wrap midnight (e.g. start=22, end=7). Equal or invalid hours mean off.
    pub fn is_quiet_hour(&self, hour_utc: u32) -> bool {
        let (Some(start), Some(end)) = (self.quiet_hours_start_utc, self.quiet_hours_end_utc) else {
            return false;
        };
        if start >= 24 || end >= 24 || start == end || hour_utc >= 24 {
            return false;
        }
        let h = hour_utc as u8;
        if start < end {
            h >= start && h < end
        } else {
            h >= start || h < end
        }
    }
}

/// Default number of finished runs kept per custom routine.
pub const DEFAULT_KEEP_RUNS: usize = 200;
/// Minimum allowed value for `[routines] keep_runs`.
pub const MIN_KEEP_RUNS: usize = 10;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RoutinesConfig {
    #[serde(default = "default_true")]
    pub morning_brief_enabled: bool,
    /// UTC hour (0-23) to send the daily morning brief (e.g. 7 UTC = 08:00 CET)
    #[serde(default = "default_brief_hour")]
    pub morning_brief_hour_utc: u32,
    #[serde(default = "default_true")]
    pub adc_health_monitor_enabled: bool,
    #[serde(default = "default_adc_check_mins")]
    pub adc_check_interval_mins: u64,
    /// v0.9.1: minute of the brief hour (default 0).
    #[serde(default)]
    pub morning_brief_minute_utc: u32,
    /// v0.9.1: a brief whose time passed while eva-d was down still runs once at startup when it is
    /// at most this late; later than that it is recorded as missed and the owner is told once.
    #[serde(default = "default_late_window")]
    pub late_run_window_mins: u64,
    /// v0.9.1: a brief still working after this is abandoned (nothing is sent) and reported.
    #[serde(default = "default_brief_timeout")]
    pub morning_brief_timeout_secs: u64,
    /// Allow user-defined scheduled routines (`GET/POST /api/routines/custom`).
    #[serde(default = "default_true")]
    pub custom_enabled: bool,
    /// Time limit in seconds for one custom routine run (default 300).
    #[serde(default = "default_custom_run_timeout")]
    pub run_timeout_secs: u64,
    /// Maximum harness tool/model steps per custom routine run (default 20).
    #[serde(default = "default_custom_max_steps")]
    pub max_steps: usize,
    /// Maximum number of user-defined routines allowed (default 50).
    #[serde(default = "default_max_custom")]
    pub max_custom: usize,
    /// Maximum finished runs kept per custom routine (default 200, lowest 10).
    #[serde(default = "default_keep_runs")]
    pub keep_runs: usize,
}

impl RoutinesConfig {
    /// Effective per-routine finished-run retention count, clamped to at least `MIN_KEEP_RUNS`.
    pub fn effective_keep_runs(&self) -> usize {
        self.keep_runs.max(MIN_KEEP_RUNS)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VertexAdcConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_vertex_project")]
    pub project_id: String,
    #[serde(default = "default_vertex_location")]
    pub location: String,
    #[serde(default = "default_vertex_model")]
    pub model: String,
    #[serde(default = "default_vertex_fast_model")]
    pub fast_model: String,
    /// v0.9.6: output room for the model's own thinking, added to each call's answer budget
    /// (Vertex counts thinking against `maxOutputTokens`).
    #[serde(default = "default_thinking_headroom")]
    pub thinking_headroom_tokens: u32,
    /// v0.9.6: how hard the model thinks before it answers: "low" | "medium" | "high", or ""
    /// for the model's own default. Measured 2026-12-03 on gemini-4-neon: at its default
    /// (high) a hard question thinks past 16 000 tokens and never answers; "low" answered the
    /// same questions in 30-65 s.
    #[serde(default = "default_thinking_level")]
    pub thinking_level: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelEndpointConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CodexWrapperConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_omp_bin")]
    pub omp_bin: String,
    /// An empty name leaves the choice of model to OMP.
    #[serde(default)]
    pub omp_preset: String,
    #[serde(default = "default_codex_bin")]
    pub codex_bin: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelsConfig {
    #[serde(default)]
    pub tier1_vertex_adc: VertexAdcConfig,
    #[serde(default = "default_tier2_win")]
    pub tier2_windows_gpu: ModelEndpointConfig,
    #[serde(default = "default_tier3_codex")]
    pub tier3_codex_wrapper: CodexWrapperConfig,
    #[serde(default = "default_tier4_ergo")]
    pub tier4_amazon_ergo: CodexWrapperConfig,
    #[serde(default = "default_tier4_local")]
    pub tier4_fedora_local: ModelEndpointConfig,
}

/// Neutral lane entry in `[[lanes]]`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LaneConfig {
    pub id: String,
    #[serde(default)]
    pub label: String,
    /// Backend kind: `"vertex"`, `"openai"`, or `"cli"`.
    pub kind: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub purposes: Vec<eva_router::ModelPurpose>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    #[serde(default)]
    pub thinking_headroom_tokens: Option<u32>,
    #[serde(default)]
    pub thinking_level: Option<String>,
    // Vertex fields
    #[serde(default)]
    pub project_id: String,
    #[serde(default = "default_vertex_location")]
    pub location: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub fast_model: String,
    // OpenAI-compatible fields
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub api_key_env: String,
    #[serde(default)]
    pub api_key_vault: String,
    // CLI subprocess fields
    #[serde(default)]
    pub bin: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub preset: String,
    #[serde(default)]
    pub probe_bin: String,
}

impl LaneConfig {
    /// Convert a `[[lanes]]` entry into an [`eva_router::Lane`].
    #[allow(dead_code)]
    pub fn to_lane(&self) -> Option<eva_router::Lane> {
        self.to_lane_with_key(None)
    }

    /// Convert a `[[lanes]]` entry into an [`eva_router::Lane`], injecting an in-memory resolved
    /// secret key when present.
    pub fn to_lane_with_key(&self, resolved_key: Option<&str>) -> Option<eva_router::Lane> {
        let kind_norm = self.kind.trim().to_ascii_lowercase();
        let (kind, default_headroom, default_level) = match kind_norm.as_str() {
            "vertex" => (
                eva_router::LaneKind::Vertex {
                    project_id: self.project_id.clone(),
                    location: self.location.clone(),
                    model: self.model.clone(),
                    fast_model: self.fast_model.clone(),
                },
                default_thinking_headroom(),
                default_thinking_level(),
            ),
            "openai" => {
                let api_key = match resolved_key {
                    Some(k) => k.to_string(),
                    None if !self.api_key_env.trim().is_empty()
                        || !self.api_key_vault.trim().is_empty() =>
                    {
                        String::new()
                    }
                    None => self.api_key.clone(),
                };
                (
                    eva_router::LaneKind::OpenAi {
                        base_url: self.base_url.clone(),
                        model: self.model.clone(),
                        api_key,
                    },
                    0,
                    String::new(),
                )
            }
            "cli" => (
                eva_router::LaneKind::Cli {
                    bin: if self.bin.trim().is_empty() { default_omp_bin() } else { self.bin.clone() },
                    args: self.args.clone(),
                    preset: self.preset.clone(),
                    probe_bin: self.probe_bin.clone(),
                },
                0,
                String::new(),
            ),
            _ => return None,
        };
        Some(eva_router::Lane {
            id: self.id.clone(),
            label: self.label.clone(),
            enabled: self.enabled,
            kind,
            purposes: self.purposes.clone(),
            limits: eva_router::LaneLimits {
                timeout_secs: self.timeout_secs,
                max_output_tokens: self.max_output_tokens,
                thinking_headroom_tokens: self.thinking_headroom_tokens.unwrap_or(default_headroom),
                thinking_level: self.thinking_level.clone().unwrap_or(default_level),
            },
            read_only: self.read_only,
        })
    }
}

/// Human-readable label for a legacy `[models.tier1_vertex_adc]` section.
pub fn vertex_lane_label(v: &VertexAdcConfig) -> String {
    let custom = v.label.trim();
    if !custom.is_empty() {
        return custom.to_string();
    }
    let model = v.model.trim();
    if model.is_empty() {
        "Google Vertex AI".to_string()
    } else {
        format!("Google Vertex AI ({model})")
    }
}

impl CodexWrapperConfig {
    fn cli_lane(&self, bin: String) -> eva_router::LaneKind {
        // The router supplies print-mode arguments only for a named preset.
        // Keep the same headless, disposable invocation for OMP's own default.
        let args = if self.omp_preset.trim().is_empty() {
            ["-p", "--no-session", "--mode", "text"].map(String::from).to_vec()
        } else {
            Vec::new()
        };
        eva_router::LaneKind::Cli {
            bin,
            args,
            preset: self.omp_preset.clone(),
            probe_bin: self.codex_bin.clone(),
        }
    }
}

/// Convert the legacy `[models.tier...]` sections into the equivalent ordered lane list,
/// preserving the legacy tier identifiers and defaults.
pub fn lanes_from_models(m: &ModelsConfig) -> Vec<eva_router::Lane> {
    let v = &m.tier1_vertex_adc;
    let t2 = &m.tier2_windows_gpu;
    let t3 = &m.tier3_codex_wrapper;
    let t4_ergo = &m.tier4_amazon_ergo;
    let t4_local = &m.tier4_fedora_local;

    let ergo_bin = if t4_ergo.omp_bin == "omp" && !t3.omp_bin.trim().is_empty() {
        t3.omp_bin.clone()
    } else {
        t4_ergo.omp_bin.clone()
    };

    let mut lanes = Vec::new();

    if v.enabled && !v.project_id.trim().is_empty() {
        lanes.push(eva_router::Lane {
            id: "tier1_vertex_adc".into(),
            label: vertex_lane_label(v),
            enabled: v.enabled,
            kind: eva_router::LaneKind::Vertex {
                project_id: v.project_id.clone(),
                location: v.location.clone(),
                model: v.model.clone(),
                fast_model: v.fast_model.clone(),
            },
            purposes: Vec::new(),
            limits: eva_router::LaneLimits {
                timeout_secs: v.timeout_secs,
                max_output_tokens: None,
                thinking_headroom_tokens: v.thinking_headroom_tokens,
                thinking_level: v.thinking_level.clone(),
            },
            read_only: false,
        });
    }

    if t2.enabled && !t2.base_url.trim().is_empty() {
        lanes.push(eva_router::Lane {
            id: "tier2_windows_gpu".into(),
            label: if t2.label.trim().is_empty() { "Local GPU model".into() } else { t2.label.clone() },
            enabled: t2.enabled,
            kind: eva_router::LaneKind::OpenAi {
                base_url: t2.base_url.clone(),
                model: t2.model.clone(),
                api_key: String::new(),
            },
            purposes: Vec::new(),
            limits: eva_router::LaneLimits {
                timeout_secs: t2.timeout_secs,
                max_output_tokens: None,
                thinking_headroom_tokens: 0,
                thinking_level: String::new(),
            },
            read_only: false,
        });
    }

    if t3.enabled && !t3.omp_bin.trim().is_empty() {
        lanes.push(eva_router::Lane {
            id: "tier3_codex_wrapper".into(),
            label: if t3.omp_preset.trim().is_empty() {
                "OMP (agent default)".into()
            } else {
                format!("OMP ({})", t3.omp_preset)
            },
            enabled: t3.enabled,
            kind: t3.cli_lane(t3.omp_bin.clone()),
            purposes: Vec::new(),
            limits: eva_router::LaneLimits {
                timeout_secs: t3.timeout_secs,
                max_output_tokens: None,
                thinking_headroom_tokens: 0,
                thinking_level: String::new(),
            },
            read_only: false,
        });
    }

    if t4_ergo.enabled && !ergo_bin.trim().is_empty() {
        lanes.push(eva_router::Lane {
            id: "tier4_amazon_ergo".into(),
            label: if t4_ergo.omp_preset.trim().is_empty() {
                "Backup CLI (agent default)".into()
            } else {
                format!("Backup CLI ({})", t4_ergo.omp_preset)
            },
            enabled: t4_ergo.enabled,
            kind: t4_ergo.cli_lane(ergo_bin),
            purposes: Vec::new(),
            limits: eva_router::LaneLimits {
                timeout_secs: t4_ergo.timeout_secs,
                max_output_tokens: None,
                thinking_headroom_tokens: 0,
                thinking_level: String::new(),
            },
            read_only: false,
        });
    }

    if t4_local.enabled && !t4_local.base_url.trim().is_empty() {
        lanes.push(eva_router::Lane {
            id: "tier4_fedora_local".into(),
            label: if t4_local.label.trim().is_empty() {
                "Backup model on this computer".into()
            } else {
                t4_local.label.clone()
            },
            enabled: t4_local.enabled,
            kind: eva_router::LaneKind::OpenAi {
                base_url: t4_local.base_url.clone(),
                model: t4_local.model.clone(),
                api_key: String::new(),
            },
            purposes: Vec::new(),
            limits: eva_router::LaneLimits {
                timeout_secs: t4_local.timeout_secs,
                max_output_tokens: None,
                thinking_headroom_tokens: 0,
                thinking_level: String::new(),
            },
            read_only: true,
        });
    }

    lanes
}

impl EvaConfig {
    /// Effective ordered model lanes: `[[lanes]]` when configured, otherwise translated from
    /// `[models]`, with the owner's runtime order and lanes switched off laid over them
    /// (see `model_order::apply`).
    pub fn effective_lanes(&self) -> Vec<eva_router::Lane> {
        crate::model_order::apply(self.file_lanes(), self.lane_choice.get().as_ref())
    }

    /// The lanes exactly as the file sets them (order and `enabled`), without the owner's choice.
    pub fn file_lanes(&self) -> Vec<eva_router::Lane> {
        let mut lanes = if !self.lanes.is_empty() {
            self.lanes
                .iter()
                .filter_map(|l| {
                    if let Some(key) = self.lane_secrets.keys.get(&l.id) {
                        let current = key.read().unwrap_or_else(|e| e.into_inner());
                        l.to_lane_with_key(Some(current.as_deref()?))
                    } else {
                        l.to_lane_with_key(None)
                    }
                })
                .collect()
        } else {
            lanes_from_models(&self.models)
        };
        for lane in &mut lanes {
            if matches!(lane.kind, eva_router::LaneKind::Cli { .. }) {
                lane.limits.timeout_secs = match self.router.cli_timeout_grace_secs {
                    None => 0,
                    Some(extra) => lane.limits.timeout_secs.max(15).saturating_add(extra),
                };
            }
        }
        lanes
    }

    /// Owner display name when non-empty; `None` when empty/whitespace so sentences never contain
    /// an empty name.
#[allow(dead_code)]
    pub fn owner_display_name(&self) -> Option<&str> {
        let trimmed = self.owner_name.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }

    /// Effective lanes excluding any lane marked not ready (missing env var, missing/unavailable
    /// vault key, or conflicting key sources).
    pub fn ready_lanes(&self) -> Vec<eva_router::Lane> {
        self.effective_lanes()
            .into_iter()
            .filter(|l| !self.lane_secrets.not_ready.contains_key(&l.id))
            .collect()
    }

    pub(crate) fn forget_lane_vault_slot(&self, slot: &str) {
        if slot.is_empty() {
            return;
        }
        for lane in self.lanes.iter().filter(|l| l.api_key_vault.trim() == slot) {
            if let Some(key) = self.lane_secrets.keys.get(&lane.id) {
                *key.write().unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
    }

    pub(crate) fn lane_key_forgotten(&self, id: &str) -> bool {
        self.lane_secrets.keys.get(id)
            .is_some_and(|k| k.read().unwrap_or_else(|e| e.into_inner()).is_none())
    }

    /// Plain not-ready reasons by lane `id`.
    pub fn lane_not_ready_reasons(&self) -> BTreeMap<String, String> {
        self.lane_secrets.not_ready.clone()
    }

    /// Resolve `api_key_env` and `api_key_vault` entries for all enabled lanes into in-memory
    /// state using injected `lookup_env` and `vault` implementations.
    pub fn resolve_lane_keys_with<F>(&mut self, mut lookup_env: F, vault: &dyn eva_plugins::Vault)
    where
        F: FnMut(&str) -> Option<String>,
    {
        self.lane_secrets.keys.clear();
        self.lane_secrets.not_ready.clear();

        for lane in &self.lanes {
            if !lane.enabled {
                continue;
            }
            let env_name = lane.api_key_env.trim();
            let vault_name = lane.api_key_vault.trim();
            let has_env = !env_name.is_empty();
            let has_vault = !vault_name.is_empty();

            if has_env && has_vault {
                self.lane_secrets.not_ready.insert(
                    lane.id.clone(),
                    "cannot use both api_key_env and api_key_vault on the same lane".to_string(),
                );
                continue;
            }
            if has_env {
                match lookup_env(env_name) {
                    Some(val) if !val.trim().is_empty() => {
                        self.lane_secrets
                            .keys
                            .insert(lane.id.clone(), Arc::new(RwLock::new(Some(val.trim().to_string()))));
                    }
                    _ => {
                        self.lane_secrets.not_ready.insert(
                            lane.id.clone(),
                            format!("the key variable {env_name} is not set"),
                        );
                    }
                }
            } else if has_vault {
                match vault.get(eva_plugins::VAULT_SERVICE, vault_name) {
                    Ok(Some(val)) if !val.trim().is_empty() => {
                        self.lane_secrets
                            .keys
                            .insert(lane.id.clone(), Arc::new(RwLock::new(Some(val.trim().to_string()))));
                    }
                    Ok(Some(_)) | Ok(None) | Err(eva_plugins::VaultError::NotFound) => {
                        self.lane_secrets.not_ready.insert(
                            lane.id.clone(),
                            format!("the vault key '{vault_name}' is not set"),
                        );
                    }
                    Err(eva_plugins::VaultError::Unavailable) => {
                        self.lane_secrets.not_ready.insert(
                            lane.id.clone(),
                            "the credential vault is not available on this computer".to_string(),
                        );
                    }
                    Err(eva_plugins::VaultError::Backend(_)) => {
                        self.lane_secrets.not_ready.insert(
                            lane.id.clone(),
                            "the credential vault could not be opened".to_string(),
                        );
                    }
                }
            }
        }
    }

    /// Reload lane secrets from the process environment (`secrets.env` fallback) and the system
    /// credential vault into memory.
    pub fn reload_lane_keys(&mut self) {
        let vault = eva_plugins::SystemVault::new();
        self.resolve_lane_keys_with(load_secret, &vault);
    }

    /// Re-parse `eva.toml` content and re-resolve lane keys from env and vault into memory.
    #[allow(dead_code)]
    pub fn reload_from_str_with<F>(
        &mut self,
        txt: &str,
        lookup_env: F,
        vault: &dyn eva_plugins::Vault,
    ) -> Result<(), toml::de::Error>
    where
        F: FnMut(&str) -> Option<String>,
    {
        let mut next = load_config_str(txt)?;
        next.resolve_lane_keys_with(lookup_env, vault);
        next.lane_choice = self.lane_choice.clone();
        next.harness_choice = self.harness_choice.clone();
        *self = next;
        Ok(())
    }

    /// First Vertex lane in [`Self::effective_lanes`], if any.
    pub fn first_vertex_lane(&self) -> Option<eva_router::Lane> {
        self.effective_lanes()
            .into_iter()
            .find(|l| matches!(l.kind, eva_router::LaneKind::Vertex { .. }))
    }

    /// Active global chat engine, including any live update saved via `PUT /api/settings/harness`.
    pub fn effective_chat_engine(&self) -> ChatEngine {
        self.harness_choice
            .get()
            .chat_engine
            .unwrap_or(self.chat_engine)
    }

    /// Active global default chat mode (`"chat"`, `"plan"`, or `"build"`).
    pub fn effective_chat_mode(&self) -> String {
        if let Some(mode) = self
            .harness_choice
            .get()
            .chat_mode
            .as_deref()
            .and_then(normalize_chat_mode)
        {
            return mode.to_string();
        }
        self.chat_mode
            .as_deref()
            .and_then(normalize_chat_mode)
            .unwrap_or("chat")
            .to_string()
    }

    /// Active `[freehand]` config, including any live update saved via `PUT /api/settings/harness`.
    pub fn effective_freehand(&self) -> FreehandConfig {
        self.harness_choice
            .get()
            .freehand
            .unwrap_or_else(|| self.freehand.clone())
    }

    /// Effective chat engine for `dot_id`: per-agent override if set, else active top-level `chat_engine`.
    pub fn chat_engine_for(&self, dot_id: &str) -> ChatEngine {
        self.agents
            .get(dot_id)
            .and_then(|a| a.chat_engine)
            .unwrap_or_else(|| self.effective_chat_engine())
    }

    /// Starter kit IDs whose skills are offered to `dot_id` in harness mode.
    ///
    /// Explicit `[agents.<id>].kits` wins. Otherwise:
    /// - Main assistant (`eva`), research agent (`scout`), and other non-coding agents get `["general"]`.
    /// - The coding agent (`forge` or `WorktreeWrite`) gets `["general"]` plus whatever
    ///   `eva_kits::detect(workspace)` suggests when it is a specific kit (not `"general"` or `"blank"`).
    pub fn kits_for_agent(
        &self,
        dot_id: &str,
        cap: crate::policy::CapabilityLevel,
        workspace: &Path,
    ) -> Vec<String> {
        if let Some(configured) = self.agents.get(dot_id).and_then(|a| a.kits.as_ref()) {
            let mut out = Vec::new();
            for raw in configured {
                let id = raw.trim();
                if !id.is_empty() && !out.iter().any(|existing| existing == id) {
                    out.push(id.to_string());
                }
            }
            return out;
        }

        let mut kits = vec!["general".to_string()];
        let is_coding =
            dot_id == "forge" || cap == crate::policy::CapabilityLevel::WorktreeWrite;
        if is_coding {
            if let Ok(det) = eva_kits::detect(workspace) {
                let suggested = det.suggested.trim();
                if !suggested.is_empty()
                    && suggested != "general"
                    && suggested != "blank"
                    && !kits.iter().any(|k| k == suggested)
                {
                    kits.push(suggested.to_string());
                }
            }
        }
        kits
    }

    /// Plugin accounts this agent may use in harness chat.
    ///
    /// Explicit `[agents.<id>].plugins` wins (`["all"]`, a list of account IDs, or `[]`).
    /// Otherwise: `["all"]` for read-only agents and the main assistant (`eva`), and `[]` for
    /// the run monitor (`sentinel`) and other agents.
    pub fn plugins_for_agent(
        &self,
        dot_id: &str,
        cap: crate::policy::CapabilityLevel,
    ) -> PluginSelection {
        if let Some(configured) = self.agents.get(dot_id).and_then(|a| a.plugins.as_ref()) {
            let mut ids = Vec::new();
            for raw in configured {
                let id = raw.trim();
                if id.is_empty() {
                    continue;
                }
                if id.eq_ignore_ascii_case("all") {
                    return PluginSelection::All;
                }
                if !ids.iter().any(|existing| existing == id) {
                    ids.push(id.to_string());
                }
            }
            return if ids.is_empty() {
                PluginSelection::None
            } else {
                PluginSelection::Accounts(ids)
            };
        }

        if dot_id == "sentinel" {
            PluginSelection::None
        } else if dot_id == "eva" || cap == crate::policy::CapabilityLevel::ReadOnly {
            PluginSelection::All
        } else {
            PluginSelection::None
        }
    }

    /// Resolve and ensure the workspace folder for `dot_id`.
    ///
    /// Uses `[agents.<id>].workspace` when configured, or `<data_dir>/workspaces/<sanitized_id>`
    /// otherwise. Never allows `data_dir` itself or the user's home folder.
    pub fn agent_workspace(&self, dot_id: &str, data_dir: &Path) -> Result<PathBuf, String> {
        let path = self.agent_workspace_path(dot_id, data_dir)?;
        fs::create_dir_all(&path)
            .map_err(|e| format!("Could not prepare agent workspace {}: {e}", path.display()))?;
        // Check again after creation so symlinks or '..' cannot alias forbidden dirs.
        self.agent_workspace_path(dot_id, data_dir)
    }

    /// Resolve for inspection without creating directories.
    pub(crate) fn agent_workspace_path(&self, dot_id: &str, data_dir: &Path) -> Result<PathBuf, String> {
        let configured = self
            .agents
            .get(dot_id)
            .and_then(|a| a.workspace.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let path = match configured {
            Some(raw) => expand_tilde(raw),
            None => data_dir.join("workspaces").join(sanitize_key(dot_id)),
        };

        let home = home_dir();
        if paths_match(&path, data_dir) {
            return Err("An agent workspace cannot be the Eva data folder itself.".into());
        }
        if paths_match(&path, &home) {
            return Err("An agent workspace cannot be your home folder.".into());
        }

        Ok(path)
    }
}

/// Sanitize an identifier (agent ID or thread ID) for safe use as a single path segment.
pub fn sanitize_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "default".to_string()
    } else {
        out
    }
}

fn paths_match(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MailCalendarAccount {
    pub id: String,
    pub label: String,
    pub scope: String, // personal | work
    pub email: String,
    pub imap_host: String,
    #[serde(default = "default_imap_port")]
    pub imap_port: u16,
    #[serde(default)]
    pub calendar_ics_url: String,
    #[serde(default)]
    pub password_env_key: String,
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConnectorsConfig {
    #[serde(default = "default_skills_dirs")]
    pub skills_dirs: Vec<String>,
    #[serde(default)]
    pub accounts: Vec<MailCalendarAccount>,
    /// v0.9.1: background health probe of the MCP servers in omp's `mcp.json`.
    #[serde(default = "default_true")]
    pub probe_enabled: bool,
    /// Seconds between probes of a healthy connector.
    #[serde(default = "default_probe_interval")]
    pub probe_interval_secs: u64,
    /// Per-request limit of one probe.
    #[serde(default = "default_probe_timeout")]
    pub probe_timeout_secs: u64,
    /// Slack channels the Slack checks (chat look-ups and the morning brief) look at first, for
    /// example `["general", "#bugs"]`. Empty by default: the checks then look at the channels with
    /// recent activity that the signed-in user is a member of, and at recent direct messages.
    /// Entries are cleaned by [`clean_slack_channels`] before they reach a prompt.
    #[serde(default)]
    pub slack_channels: Vec<String>,
}

/// Most `[connectors] slack_channels` entries used; later ones are ignored.
pub const MAX_SLACK_CHANNELS: usize = 20;
/// Longest Slack channel name accepted (Slack's own limit); longer entries are ignored.
pub const MAX_SLACK_CHANNEL_CHARS: usize = 80;

/// Channel names from `[connectors] slack_channels` that are safe to name in a prompt: trimmed,
/// one optional leading `#` removed, and made of letters, digits, `-`, `_` and `.` only. Anything
/// else (spaces, punctuation, line breaks, an empty or over-long name) drops the whole entry, so a
/// config value can never add words to a prompt. Duplicates are dropped (ignoring case), and at
/// most [`MAX_SLACK_CHANNELS`] are kept. Names are returned without the `#`.
pub fn clean_slack_channels(raw: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in raw {
        let t = entry.trim();
        let name = t.strip_prefix('#').unwrap_or(t);
        let ok = !name.is_empty()
            && name.chars().count() <= MAX_SLACK_CHANNEL_CHARS
            && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if ok && !out.iter().any(|o| o.eq_ignore_ascii_case(name)) {
            out.push(name.to_string());
            if out.len() == MAX_SLACK_CHANNELS {
                break;
            }
        }
    }
    out
}

fn default_true() -> bool { true }
fn default_approval_wait_secs() -> u64 { 180 }
fn default_web_max_words() -> usize { eva_webtools::DEFAULT_MAX_WORDS }
fn default_web_timeout_secs() -> u64 { eva_webtools::DEFAULT_TIMEOUT.as_secs() }
fn default_web_max_response_bytes() -> usize { eva_webtools::DEFAULT_MAX_RESPONSE_BYTES }
fn default_web_max_redirects() -> usize { eva_webtools::MAX_REDIRECTS }
fn default_bind() -> String { "127.0.0.1:4310".into() }
fn default_wb_bin() -> String { "wb".into() }
fn default_watcher_id() -> String { "eva-sentinel".into() }
fn default_poll_secs() -> u64 { 15 }
fn default_stall_secs() -> u64 { 900 }
fn default_repo() -> String { ".".into() }
/// Where one-off jobs that belong to no project run unless `[workbench] scratch_repo` says otherwise.
pub const DEFAULT_SCRATCH_REPO: &str = "~/eva-scratch";
fn default_scratch_repo() -> String { DEFAULT_SCRATCH_REPO.into() }
fn default_run_policy() -> String { "default".into() }
fn default_wb_profile() -> String { "omp-gemini".into() }
fn default_brief_hour() -> u32 { 7 }
fn default_adc_check_mins() -> u64 { 30 }
fn default_command_timeout() -> u64 { 120 }
fn default_late_window() -> u64 { 120 }
fn default_brief_timeout() -> u64 { 900 }
fn default_custom_run_timeout() -> u64 { 300 }
fn default_custom_max_steps() -> usize { 20 }
fn default_max_custom() -> usize { 50 }
fn default_keep_runs() -> usize { DEFAULT_KEEP_RUNS }
fn default_probe_interval() -> u64 { 600 }
fn default_probe_timeout() -> u64 { 8 }
fn default_vertex_project() -> String { String::new() }
fn default_vertex_location() -> String { "global".into() }
fn default_vertex_model() -> String { "gemini-4-neon".into() }
fn default_vertex_fast_model() -> String { "gemini-4-hydrogen".into() }
fn default_thinking_headroom() -> u32 { 6144 }
fn default_thinking_level() -> String { "low".into() }
fn default_timeout() -> u64 { 60 }
fn default_omp_bin() -> String { "omp".into() }
fn default_codex_bin() -> String { "codex".into() }
fn default_imap_port() -> u16 { 993 }
pub fn default_telegram_api_base() -> String { "https://api.telegram.org".into() }
fn default_skills_dirs() -> Vec<String> {
    vec![
        "~/.eva-runtime/skills".into(),
        "~/.omp/agent/skills".into(),
    ]
}

fn default_tier2_win() -> ModelEndpointConfig {
    ModelEndpointConfig {
        enabled: false,
        label: "Local GPU model".into(),
        base_url: String::new(),
        model: String::new(),
        timeout_secs: 45,
    }
}

fn default_tier3_codex() -> CodexWrapperConfig {
    CodexWrapperConfig {
        enabled: false,
        omp_bin: default_omp_bin(),
        omp_preset: String::new(),
        codex_bin: default_codex_bin(),
        timeout_secs: 90,
    }
}

fn default_tier4_ergo() -> CodexWrapperConfig {
    CodexWrapperConfig {
        enabled: false,
        omp_bin: default_omp_bin(),
        omp_preset: "amazon-ergo".into(),
        codex_bin: String::new(),
        timeout_secs: 110,
    }
}

fn default_tier4_local() -> ModelEndpointConfig {
    ModelEndpointConfig {
        enabled: false,
        label: "Backup model on this computer".into(),
        base_url: String::new(),
        model: String::new(),
        timeout_secs: 60,
    }
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: default_bind(),
            cf_access_allowed_emails: Vec::new(),
            fast_single_source: false,
            local_socket: true,
            public_url: String::new(),
        }
    }
}
impl Default for WorkbenchPluginConfig {
    fn default() -> Self {
        Self {
            wb_bin: default_wb_bin(),
            watcher_id: default_watcher_id(),
            poll_interval_secs: default_poll_secs(),
            stall_secs: default_stall_secs(),
            default_repo: default_repo(),
            scratch_repo: default_scratch_repo(),
            run_folders: Vec::new(),
            run_policy: default_run_policy(),
            default_profile: default_wb_profile(),
            project_folders: Vec::new(),
        }
    }
}
impl Default for TelegramConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bot_username: String::new(),
            allowed_user_ids: Vec::new(),
            owner_chat_id: 0,
            api_base: default_telegram_api_base(),
            quiet_hours_start_utc: None,
            quiet_hours_end_utc: None,
        }
    }
}
impl Default for RoutinesConfig {
    fn default() -> Self {
        Self {
            morning_brief_enabled: true,
            morning_brief_hour_utc: default_brief_hour(),
            adc_health_monitor_enabled: true,
            adc_check_interval_mins: default_adc_check_mins(),
            morning_brief_minute_utc: 0,
            late_run_window_mins: default_late_window(),
            morning_brief_timeout_secs: default_brief_timeout(),
            custom_enabled: true,
            run_timeout_secs: default_custom_run_timeout(),
            max_steps: default_custom_max_steps(),
            max_custom: default_max_custom(),
            keep_runs: default_keep_runs(),
        }
    }
}
impl Default for VertexAdcConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            label: String::new(),
            project_id: default_vertex_project(),
            location: default_vertex_location(),
            model: default_vertex_model(),
            fast_model: default_vertex_fast_model(),
            thinking_headroom_tokens: default_thinking_headroom(),
            thinking_level: default_thinking_level(),
            timeout_secs: default_timeout(),
        }
    }
}
impl Default for CodexWrapperConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            omp_bin: default_omp_bin(),
            omp_preset: String::new(),
            codex_bin: default_codex_bin(),
            timeout_secs: 90,
        }
    }
}
impl Default for ModelsConfig {
    fn default() -> Self {
        Self {
            tier1_vertex_adc: VertexAdcConfig::default(),
            tier2_windows_gpu: default_tier2_win(),
            tier3_codex_wrapper: default_tier3_codex(),
            tier4_amazon_ergo: default_tier4_ergo(),
            tier4_fedora_local: default_tier4_local(),
        }
    }
}
impl Default for ConnectorsConfig {
    fn default() -> Self {
        Self {
            skills_dirs: default_skills_dirs(),
            accounts: Vec::new(),
            probe_enabled: true,
            probe_interval_secs: default_probe_interval(),
            probe_timeout_secs: default_probe_timeout(),
            slack_channels: Vec::new(),
        }
    }
}
impl Default for EvaConfig {
    fn default() -> Self {
        Self {
            owner_name: String::new(),
            live_lookup_words: Vec::new(),
            chat_engine: ChatEngine::Classic,
            chat_mode: None,
            agents: BTreeMap::new(),
            freehand: FreehandConfig::default(),
            terminal: TerminalDaemonConfig::default(),
            harness_choice: HarnessChoiceCell::default(),
            server: ServerConfig::default(),
            workbench: WorkbenchPluginConfig::default(),
            telegram: TelegramConfig::default(),
            routines: RoutinesConfig::default(),
            models: ModelsConfig::default(),
            lanes: Vec::new(),
            lanes_override_models: false,
            lane_secrets: ResolvedLaneSecrets::default(),
            lane_choice: LaneChoiceCell::default(),
            connectors: ConnectorsConfig::default(),
            recordings: crate::notes::RecordingsConfig::default(),
            approvals: ApprovalsConfig::default(),
            runs: RunsConfig::default(),
            web: WebToolsConfig::default(),
            chat: ChatConfig::default(),
            router: RouterConfig::default(),
            evidence_gate: EvidenceGateConfig::default(),
        }
    }
}
impl Default for ApprovalsConfig {
    fn default() -> Self {
        Self { command_timeout_secs: default_command_timeout() }
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn expand_tilde(path: &str) -> PathBuf {
    if let Some(rest) = path.strip_prefix("~/") {
        home_dir().join(rest)
    } else {
        PathBuf::from(path)
    }
}

static HOME_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// Set the CLI `--home` override for the daemon's data directory.
pub fn set_home_override(dir: PathBuf) {
    let _ = HOME_OVERRIDE.set(dir);
}

pub fn default_data_dir() -> PathBuf {
    if let Some(d) = HOME_OVERRIDE.get() {
        if !d.as_os_str().is_empty() {
            return d.clone();
        }
    }
    if let Ok(d) = std::env::var("EVA_HOME") {
        if !d.trim().is_empty() {
            return PathBuf::from(d);
        }
    }
    home_dir().join(".eva-runtime")
}

/// Load secret value from environment OR owner-only `~/.eva-runtime/secrets.env` (`KEY=VALUE`).
pub fn load_secret(key: &str) -> Option<String> {
    if let Ok(v) = std::env::var(key) {
        if !v.trim().is_empty() {
            return Some(v.trim().to_string());
        }
    }
    let p = default_data_dir().join("secrets.env");
    if let Ok(txt) = fs::read_to_string(&p) {
        for line in txt.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = t.split_once('=') {
                if k.trim() == key {
                    let clean = v.trim().trim_matches('"').trim_matches('\'');
                    if !clean.is_empty() {
                        return Some(clean.to_string());
                    }
                }
            }
        }
    }
    None
}

/// Parse `eva.toml` text, recording when `[[lanes]]` overrides a `[models]` section.
pub fn load_config_str(txt: &str) -> Result<EvaConfig, toml::de::Error> {
    let raw: toml::Value = toml::from_str(txt)?;
    let has_models = raw.get("models").is_some();
    let mut cfg: EvaConfig = toml::from_str(txt)?;
    cfg.lanes_override_models = !cfg.lanes.is_empty() && has_models;
    Ok(cfg)
}

/// Atomically persist `chat_engine`, `chat_mode`, and `[freehand]` settings into `<data_dir>/eva.toml`
/// while preserving all unrelated sections and keys.
pub fn persist_harness_settings_to_toml(
    data_dir: &Path,
    chat_engine: ChatEngine,
    chat_mode: &str,
    freehand: &FreehandConfig,
) -> Result<PathBuf, String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("Could not prepare settings folder {}: {e}", data_dir.display()))?;
    let path = data_dir.join("eva.toml");
    let mut root: toml::map::Map<String, toml::Value> = if path.is_file() {
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        if raw.trim().is_empty() {
            toml::map::Map::new()
        } else {
            let val: toml::Value = toml::from_str(&raw)
                .map_err(|e| format_toml_parse_error(&path, &raw, &e))?;
            match val {
                toml::Value::Table(t) => t,
                _ => {
                    return Err(format!(
                        "Settings file {} must contain a TOML table.",
                        path.display()
                    ));
                }
            }
        }
    } else {
        toml::map::Map::new()
    };

    root.insert(
        "chat_engine".to_string(),
        toml::Value::String(chat_engine.as_str().to_string()),
    );
    let clean_mode = normalize_chat_mode(chat_mode).unwrap_or("chat");
    root.insert(
        "chat_mode".to_string(),
        toml::Value::String(clean_mode.to_string()),
    );

    let mut fh_table = match root.remove("freehand") {
        Some(toml::Value::Table(t)) => t,
        _ => toml::map::Map::new(),
    };
    fh_table.insert(
        "enabled".to_string(),
        toml::Value::Boolean(freehand.enabled || chat_engine == ChatEngine::Freehand),
    );
    fh_table.insert(
        "enable_thinking".to_string(),
        toml::Value::Boolean(freehand.enable_thinking),
    );
    fh_table.insert(
        "switch_on_limit".to_string(),
        toml::Value::Boolean(freehand.switch_on_limit),
    );
    set_opt_toml_string(&mut fh_table, "bin", freehand.bin.as_deref());
    set_opt_toml_string(&mut fh_table, "provider", freehand.provider.as_deref());
    set_opt_toml_string(&mut fh_table, "model", freehand.model.as_deref());
    set_opt_toml_string(&mut fh_table, "effort", freehand.effort.as_deref());
    set_opt_toml_string(&mut fh_table, "api_base", freehand.api_base.as_deref());
    set_opt_toml_string(&mut fh_table, "local_lane", freehand.local_lane.as_deref());
    match freehand.context_window {
        Some(cw) if cw > 0 => {
            fh_table.insert("context_window".to_string(), toml::Value::Integer(cw as i64));
        }
        _ => {
            fh_table.remove("context_window");
        }
    }
    root.insert("freehand".to_string(), toml::Value::Table(fh_table));

    let rendered = toml::to_string_pretty(&toml::Value::Table(root))
        .map_err(|e| format!("Could not format eva.toml: {e}"))?;
    let tmp = data_dir.join(format!(".eva.toml.tmp.{}", uuid::Uuid::new_v4().simple()));
    fs::write(&tmp, rendered.as_bytes())
        .map_err(|e| format!("Could not write temporary settings file: {e}"))?;
    if let Err(e) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Could not update {}: {e}", path.display()));
    }
    Ok(path)
}

fn set_opt_toml_string(
    table: &mut toml::map::Map<String, toml::Value>,
    key: &str,
    val: Option<&str>,
) {
    match val.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => {
            table.insert(key.to_string(), toml::Value::String(s.to_string()));
        }
        None => {
            table.remove(key);
        }
    }
}

/// An unknown key found in `eva.toml`, with the nearest known sibling key when one is close.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownKey {
    pub path: String,
    pub nearest: Option<String>,
}

/// Startup status of one configured or legacy model lane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneStatus {
    pub name: String,
    pub target: String,
    pub on: bool,
    pub off_reason: Option<String>,
    pub explicitly_disabled: bool,
}

/// Result of loading `eva.toml` with startup diagnostics.
#[derive(Clone, Debug)]
pub struct LoadedConfig {
    pub config: EvaConfig,
    pub source: Option<PathBuf>,
    pub unknown_keys: Vec<UnknownKey>,
    pub lane_statuses: Vec<LaneStatus>,
}

/// Convert a byte offset into 1-based `(line, column)` within `txt`.
pub fn line_col_from_offset(txt: &str, byte_offset: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut col = 1usize;
    let target = byte_offset.min(txt.len());
    for (idx, ch) in txt.char_indices() {
        if idx >= target {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

/// Format a TOML parse or deserialize error as one plain sentence with path, line, column, and reason.
pub fn format_toml_parse_error(path: &Path, txt: &str, err: &toml::de::Error) -> String {
    let (line, col) = err
        .span()
        .map(|s| line_col_from_offset(txt, s.start))
        .unwrap_or((1, 1));
    let reason = err
        .message()
        .replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let reason = reason.trim_end_matches('.');
    format!(
        "Settings file {} could not be read at line {line}, column {col}: {reason}.",
        path.display()
    )
}

/// Extract only `host[:port]` from a URL, stripping scheme, userinfo, path, query, and fragment.
fn host_only(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return "none".to_string();
    }
    let after_scheme = match trimmed.split_once("://") {
        Some((_, rest)) => rest,
        None => trimmed,
    };
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let host_port = match authority.rsplit_once('@') {
        Some((_, host)) => host,
        None => authority,
    };
    if host_port.is_empty() {
        "none".to_string()
    } else {
        host_port.to_string()
    }
}

fn bin_name_only(raw_bin: &str) -> String {
    let trimmed = raw_bin.trim();
    if trimmed.is_empty() {
        return "none".to_string();
    }
    Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.is_empty() {
        return b_chars.len();
    }
    if b_chars.is_empty() {
        return a_chars.len();
    }
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, &ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn nearest_known_key(unknown: &str, known: &[&str]) -> Option<String> {
    let mut best: Option<(usize, &str)> = None;
    for &cand in known {
        let dist = levenshtein(unknown, cand);
        let max_len = unknown.len().max(cand.len());
        if dist <= 3 && dist * 2 <= max_len {
            match best {
                None => best = Some((dist, cand)),
                Some((best_dist, best_cand))
                    if dist < best_dist || (dist == best_dist && cand < best_cand) =>
                {
                    best = Some((dist, cand));
                }
                _ => {}
            }
        }
    }
    best.map(|(_, s)| s.to_string())
}

const TOP_KEYS: &[&str] = &[
    "owner_name",
    "live_lookup_words",
    "chat_engine",
    "chat_mode",
    "agents",
    "freehand",
    "terminal",
    "server",
    "workbench",
    "telegram",
    "routines",
    "models",
    "lanes",
    "connectors",
    "recordings",
    "approvals",
    "runs",
    "web",
    "chat",
    "router",
    "evidence_gate",
];
const AGENT_KEYS: &[&str] = &["chat_engine", "workspace", "kits", "plugins"];
const FREEHAND_KEYS: &[&str] = &[
    "enabled",
    "bin",
    "model",
    "effort",
    "provider",
    "api_base",
    "local_lane",
    "enable_thinking",
    "context_window",
    "switch_on_limit",
];
const TERMINAL_KEYS: &[&str] = &[
    "enabled",
    "max_sessions",
    "idle_timeout_secs",
    "shell",
    "default_cwd",
    "allowed_cwd_roots",
];
const CHAT_KEYS: &[&str] = &["approval_wait_secs", "fallback_to_classic"];
const ROUTER_KEYS: &[&str] = &["cli_timeout_grace_secs"];
const EVIDENCE_GATE_KEYS: &[&str] = &["judges", "timeout_secs", "small_checks"];
const WEB_KEYS: &[&str] = &[
    "enabled",
    "reader_url",
    "reader_key_env",
    "max_words",
    "timeout_secs",
    "max_response_bytes",
    "max_redirects",
    "allow_hosts",
];
const SERVER_KEYS: &[&str] = &[
    "bind",
    "cf_access_allowed_emails",
    "fast_single_source",
    "local_socket",
    "public_url",
];
const WORKBENCH_KEYS: &[&str] = &[
    "wb_bin",
    "watcher_id",
    "poll_interval_secs",
    "stall_secs",
    "default_repo",
    "scratch_repo",
    "run_folders",
    "run_policy",
    "default_profile",
];
const TELEGRAM_KEYS: &[&str] = &[
    "enabled",
    "bot_username",
    "allowed_user_ids",
    "owner_chat_id",
    "api_base",
    "quiet_hours_start_utc",
    "quiet_hours_end_utc",
];
const ROUTINES_KEYS: &[&str] = &[
    "morning_brief_enabled",
    "morning_brief_hour_utc",
    "adc_health_monitor_enabled",
    "adc_check_interval_mins",
    "morning_brief_minute_utc",
    "late_run_window_mins",
    "morning_brief_timeout_secs",
    "custom_enabled",
    "run_timeout_secs",
    "max_steps",
    "max_custom",
    "keep_runs",
];
const MODELS_KEYS: &[&str] = &[
    "tier1_vertex_adc",
    "tier2_windows_gpu",
    "tier3_codex_wrapper",
    "tier4_amazon_ergo",
    "tier4_fedora_local",
];
const VERTEX_TIER_KEYS: &[&str] = &[
    "enabled",
    "label",
    "project_id",
    "location",
    "model",
    "fast_model",
    "thinking_headroom_tokens",
    "thinking_level",
    "timeout_secs",
];
const ENDPOINT_TIER_KEYS: &[&str] = &["enabled", "label", "base_url", "model", "timeout_secs"];
const CODEX_TIER_KEYS: &[&str] = &[
    "enabled",
    "omp_bin",
    "omp_preset",
    "codex_bin",
    "timeout_secs",
];
const LANE_KEYS: &[&str] = &[
    "id",
    "label",
    "kind",
    "enabled",
    "purposes",
    "read_only",
    "timeout_secs",
    "max_output_tokens",
    "thinking_headroom_tokens",
    "thinking_level",
    "project_id",
    "location",
    "model",
    "fast_model",
    "base_url",
    "api_key",
    "api_key_env",
    "api_key_vault",
    "bin",
    "args",
    "preset",
    "probe_bin",
];
const CONNECTORS_KEYS: &[&str] = &[
    "skills_dirs",
    "accounts",
    "probe_enabled",
    "probe_interval_secs",
    "probe_timeout_secs",
    "slack_channels",
];
const ACCOUNT_KEYS: &[&str] = &[
    "id",
    "label",
    "scope",
    "email",
    "imap_host",
    "imap_port",
    "calendar_ics_url",
    "password_env_key",
    "enabled",
];
const RECORDINGS_KEYS: &[&str] = &[
    "enabled",
    "speech_url",
    "storage_dir",
    "auto_analyse",
    "auto_propose",
    "max_upload_mb",
    "retention_days",
    "speech_timeout_secs",
    "launch_dedupe_secs",
    "workbench_profile",
    "workbench_assistant",
    "templates_dir",
];
const APPROVALS_KEYS: &[&str] = &["command_timeout_secs"];
/// How a full path looks on this system, for messages about paths that are not one.
const FULL_PATH_EXAMPLE: &str = if cfg!(windows) { r"C:\work" } else { "/home/user/work" };

const RUNS_KEYS: &[&str] = &["workspace_roots", "private_folders"];

fn check_table_keys(
    table: &toml::map::Map<String, toml::Value>,
    prefix: &str,
    known: &[&str],
    out: &mut Vec<UnknownKey>,
) {
    for key in table.keys() {
        if !known.contains(&key.as_str()) {
            let path = if prefix.is_empty() {
                key.clone()
            } else {
                format!("{prefix}.{key}")
            };
            out.push(UnknownKey {
                path,
                nearest: nearest_known_key(key, known),
            });
        }
    }
}

/// Inspect a parsed `eva.toml` value and list any unknown keys with their nearest known sibling.
pub fn find_unknown_keys(raw: &toml::Value) -> Vec<UnknownKey> {
    let mut out = Vec::new();
    let Some(root) = raw.as_table() else {
        return out;
    };
    check_table_keys(root, "", TOP_KEYS, &mut out);

    if let Some(t) = root.get("agents").and_then(toml::Value::as_table) {
        for (agent_id, val) in t {
            if let Some(agent_tbl) = val.as_table() {
                check_table_keys(agent_tbl, &format!("agents.{agent_id}"), AGENT_KEYS, &mut out);
            }
        }
    }
    if let Some(t) = root.get("chat").and_then(toml::Value::as_table) {
        check_table_keys(t, "chat", CHAT_KEYS, &mut out);
    }
    if let Some(t) = root.get("web").and_then(toml::Value::as_table) {
        check_table_keys(t, "web", WEB_KEYS, &mut out);
    }
    if let Some(t) = root.get("server").and_then(toml::Value::as_table) {
        check_table_keys(t, "server", SERVER_KEYS, &mut out);
    }
    if let Some(t) = root.get("workbench").and_then(toml::Value::as_table) {
        check_table_keys(t, "workbench", WORKBENCH_KEYS, &mut out);
    }
    if let Some(t) = root.get("telegram").and_then(toml::Value::as_table) {
        check_table_keys(t, "telegram", TELEGRAM_KEYS, &mut out);
    }
    if let Some(t) = root.get("routines").and_then(toml::Value::as_table) {
        check_table_keys(t, "routines", ROUTINES_KEYS, &mut out);
    }
    if let Some(t) = root.get("models").and_then(toml::Value::as_table) {
        check_table_keys(t, "models", MODELS_KEYS, &mut out);
        if let Some(sub) = t.get("tier1_vertex_adc").and_then(toml::Value::as_table) {
            check_table_keys(sub, "models.tier1_vertex_adc", VERTEX_TIER_KEYS, &mut out);
        }
        if let Some(sub) = t.get("tier2_windows_gpu").and_then(toml::Value::as_table) {
            check_table_keys(sub, "models.tier2_windows_gpu", ENDPOINT_TIER_KEYS, &mut out);
        }
        if let Some(sub) = t.get("tier3_codex_wrapper").and_then(toml::Value::as_table) {
            check_table_keys(sub, "models.tier3_codex_wrapper", CODEX_TIER_KEYS, &mut out);
        }
        if let Some(sub) = t.get("tier4_amazon_ergo").and_then(toml::Value::as_table) {
            check_table_keys(sub, "models.tier4_amazon_ergo", CODEX_TIER_KEYS, &mut out);
        }
        if let Some(sub) = t.get("tier4_fedora_local").and_then(toml::Value::as_table) {
            check_table_keys(sub, "models.tier4_fedora_local", ENDPOINT_TIER_KEYS, &mut out);
        }
    }
    if let Some(arr) = root.get("lanes").and_then(toml::Value::as_array) {
        for (idx, item) in arr.iter().enumerate() {
            if let Some(lane_tbl) = item.as_table() {
                check_table_keys(lane_tbl, &format!("lanes[{idx}]"), LANE_KEYS, &mut out);
            }
        }
    }
    if let Some(t) = root.get("connectors").and_then(toml::Value::as_table) {
        check_table_keys(t, "connectors", CONNECTORS_KEYS, &mut out);
        if let Some(arr) = t.get("accounts").and_then(toml::Value::as_array) {
            for (idx, item) in arr.iter().enumerate() {
                if let Some(acc_tbl) = item.as_table() {
                    check_table_keys(
                        acc_tbl,
                        &format!("connectors.accounts[{idx}]"),
                        ACCOUNT_KEYS,
                        &mut out,
                    );
                }
            }
        }
    }
    if let Some(t) = root.get("recordings").and_then(toml::Value::as_table) {
        check_table_keys(t, "recordings", RECORDINGS_KEYS, &mut out);
    }
    if let Some(t) = root.get("approvals").and_then(toml::Value::as_table) {
        check_table_keys(t, "approvals", APPROVALS_KEYS, &mut out);
    }
    if let Some(t) = root.get("runs").and_then(toml::Value::as_table) {
        check_table_keys(t, "runs", RUNS_KEYS, &mut out);
    }
    if let Some(t) = root.get("router").and_then(toml::Value::as_table) {
        check_table_keys(t, "router", ROUTER_KEYS, &mut out);
    }
    if let Some(t) = root.get("evidence_gate").and_then(toml::Value::as_table) {
        check_table_keys(t, "evidence_gate", EVIDENCE_GATE_KEYS, &mut out);
    }
    if let Some(t) = root.get("freehand").and_then(toml::Value::as_table) {
        check_table_keys(t, "freehand", FREEHAND_KEYS, &mut out);
    }
    if let Some(t) = root.get("terminal").and_then(toml::Value::as_table) {
        check_table_keys(t, "terminal", TERMINAL_KEYS, &mut out);
    }

    out
}

fn raw_table_explicitly_disabled(tbl: Option<&toml::map::Map<String, toml::Value>>) -> bool {
    tbl.and_then(|t| t.get("enabled"))
        .and_then(toml::Value::as_bool)
        == Some(false)
}

fn compute_lane_statuses(cfg: &EvaConfig, raw: Option<&toml::Value>) -> Vec<LaneStatus> {
    if !cfg.lanes.is_empty() {
        let raw_lanes = raw
            .and_then(|v| v.get("lanes"))
            .and_then(toml::Value::as_array);
        return cfg
            .lanes
            .iter()
            .enumerate()
            .map(|(idx, lane)| {
                let raw_tbl = raw_lanes
                    .and_then(|arr| arr.get(idx))
                    .and_then(toml::Value::as_table);
                let kind_norm = lane.kind.trim().to_ascii_lowercase();
                let target = match kind_norm.as_str() {
                    "vertex" => {
                        let loc = lane.location.trim();
                        if loc.is_empty() {
                            "vertex (global)".to_string()
                        } else {
                            format!("vertex ({loc})")
                        }
                    }
                    "openai" => host_only(&lane.base_url),
                    "cli" => {
                        let bin = if lane.bin.trim().is_empty() {
                            default_omp_bin()
                        } else {
                            lane.bin.clone()
                        };
                        bin_name_only(&bin)
                    }
                    _ => "unknown".to_string(),
                };
                let explicitly_disabled = raw_table_explicitly_disabled(raw_tbl);
                let (on, off_reason) = if !lane.enabled {
                    (false, Some("switched off in the settings file".to_string()))
                } else if kind_norm == "vertex" && lane.project_id.trim().is_empty() {
                    (false, Some("no project id".to_string()))
                } else if kind_norm == "openai" && lane.base_url.trim().is_empty() {
                    (false, Some("no address".to_string()))
                } else if !matches!(kind_norm.as_str(), "vertex" | "openai" | "cli") {
                    (false, Some("unknown lane kind".to_string()))
                } else if let Some(reason) = cfg.lane_secrets.not_ready.get(&lane.id) {
                    (false, Some(reason.clone()))
                } else {
                    (true, None)
                };
                LaneStatus {
                    name: lane.id.clone(),
                    target,
                    on,
                    off_reason,
                    explicitly_disabled,
                }
            })
            .collect();
    }

    let models_tbl = raw
        .and_then(|v| v.get("models"))
        .and_then(toml::Value::as_table);
    let m = &cfg.models;
    let mut out = Vec::with_capacity(5);

    // 1. tier1_vertex_adc
    let v_tbl = models_tbl
        .and_then(|t| t.get("tier1_vertex_adc"))
        .and_then(toml::Value::as_table);
    let v = &m.tier1_vertex_adc;
    let v_loc = if v.location.trim().is_empty() {
        "global"
    } else {
        v.location.trim()
    };
    let (v_on, v_reason) = if v_tbl.is_none() {
        (false, Some("section missing in the settings file".to_string()))
    } else if !v.enabled {
        (false, Some("switched off in the settings file".to_string()))
    } else if v.project_id.trim().is_empty() {
        (false, Some("no project id".to_string()))
    } else {
        (true, None)
    };
    out.push(LaneStatus {
        name: "tier1_vertex_adc".to_string(),
        target: format!("vertex ({v_loc})"),
        on: v_on,
        off_reason: v_reason,
        explicitly_disabled: raw_table_explicitly_disabled(v_tbl),
    });

    // 2. tier2_windows_gpu
    let t2_tbl = models_tbl
        .and_then(|t| t.get("tier2_windows_gpu"))
        .and_then(toml::Value::as_table);
    let t2 = &m.tier2_windows_gpu;
    let (t2_on, t2_reason) = if t2_tbl.is_none() {
        (false, Some("section missing in the settings file".to_string()))
    } else if !t2.enabled {
        (false, Some("switched off in the settings file".to_string()))
    } else if t2.base_url.trim().is_empty() {
        (false, Some("no address".to_string()))
    } else {
        (true, None)
    };
    out.push(LaneStatus {
        name: "tier2_windows_gpu".to_string(),
        target: host_only(&t2.base_url),
        on: t2_on,
        off_reason: t2_reason,
        explicitly_disabled: raw_table_explicitly_disabled(t2_tbl),
    });

    // 3. tier3_codex_wrapper
    let t3_tbl = models_tbl
        .and_then(|t| t.get("tier3_codex_wrapper"))
        .and_then(toml::Value::as_table);
    let t3 = &m.tier3_codex_wrapper;
    let (t3_on, t3_reason) = if t3_tbl.is_none() {
        (false, Some("section missing in the settings file".to_string()))
    } else if !t3.enabled {
        (false, Some("switched off in the settings file".to_string()))
    } else if t3.omp_bin.trim().is_empty() {
        (false, Some("no address".to_string()))
    } else {
        (true, None)
    };
    out.push(LaneStatus {
        name: "tier3_codex_wrapper".to_string(),
        target: bin_name_only(&t3.omp_bin),
        on: t3_on,
        off_reason: t3_reason,
        explicitly_disabled: raw_table_explicitly_disabled(t3_tbl),
    });

    // 4. tier4_amazon_ergo
    let t4e_tbl = models_tbl
        .and_then(|t| t.get("tier4_amazon_ergo"))
        .and_then(toml::Value::as_table);
    let t4_ergo = &m.tier4_amazon_ergo;
    let ergo_bin = if t4_ergo.omp_bin == "omp" && !t3.omp_bin.trim().is_empty() {
        t3.omp_bin.clone()
    } else {
        t4_ergo.omp_bin.clone()
    };
    let (t4e_on, t4e_reason) = if t4e_tbl.is_none() {
        (false, Some("section missing in the settings file".to_string()))
    } else if !t4_ergo.enabled {
        (false, Some("switched off in the settings file".to_string()))
    } else if ergo_bin.trim().is_empty() {
        (false, Some("no address".to_string()))
    } else {
        (true, None)
    };
    out.push(LaneStatus {
        name: "tier4_amazon_ergo".to_string(),
        target: bin_name_only(&ergo_bin),
        on: t4e_on,
        off_reason: t4e_reason,
        explicitly_disabled: raw_table_explicitly_disabled(t4e_tbl),
    });

    // 5. tier4_fedora_local
    let t4l_tbl = models_tbl
        .and_then(|t| t.get("tier4_fedora_local"))
        .and_then(toml::Value::as_table);
    let t4_local = &m.tier4_fedora_local;
    let (t4l_on, t4l_reason) = if t4l_tbl.is_none() {
        (false, Some("section missing in the settings file".to_string()))
    } else if !t4_local.enabled {
        (false, Some("switched off in the settings file".to_string()))
    } else if t4_local.base_url.trim().is_empty() {
        (false, Some("no address".to_string()))
    } else {
        (true, None)
    };
    out.push(LaneStatus {
        name: "tier4_fedora_local".to_string(),
        target: host_only(&t4_local.base_url),
        on: t4l_on,
        off_reason: t4l_reason,
        explicitly_disabled: raw_table_explicitly_disabled(t4l_tbl),
    });

    out
}

impl LoadedConfig {
    /// Render the one-time startup summary block printed to the daemon log.
    /// Never writes API keys, project IDs, bot usernames, or unknown-key values.
    pub fn startup_report(&self) -> String {
        let mut lines = Vec::new();
        match &self.source {
            Some(p) => lines.push(format!("Settings file: {}", p.display())),
            None => lines.push("Settings file: none, using defaults".to_string()),
        }
        let engine = self.config.effective_chat_engine().as_str();
        lines.push(format!("Chat engine: {engine}"));
        lines.push("Model lanes:".to_string());
        for lane in &self.lane_statuses {
            if lane.on {
                lines.push(format!("  - {} ({}): on", lane.name, lane.target));
            } else {
                let reason = lane
                    .off_reason
                    .as_deref()
                    .unwrap_or("switched off in the settings file");
                lines.push(format!("  - {} ({}): off ({reason})", lane.name, lane.target));
            }
        }
        if self.config.owner_name.trim().is_empty() {
            lines.push(
                "Not set: owner name (affects how Eva addresses you in chat and briefs)".to_string(),
            );
        }
        let repo = self.config.workbench.default_repo.trim();
        if repo.is_empty() || repo == "." {
            lines.push(
                "Not set: default code folder (affects which folder Workbench runs use by default)"
                    .to_string(),
            );
        }
        for entry in crate::run_folders::ignored_entries(&self.config.workbench) {
            lines.push(format!(
                "Not used: '{entry}' under [workbench] run_folders is not a full path (such as {FULL_PATH_EXAMPLE}, or one that starts with ~/)."
            ));
        }
        if !self.config.telegram.enabled {
            lines.push(
                "Not set: message bot (affects Telegram chat, morning briefs, and approval alerts)"
                    .to_string(),
            );
        }
        for uk in &self.unknown_keys {
            match &uk.nearest {
                Some(near) => lines.push(format!(
                    "Key '{}' is not understood (nearest known key: '{}').",
                    uk.path, near
                )),
                None => lines.push(format!("Key '{}' is not understood.", uk.path)),
            }
        }
        lines.join("\n")
    }
}

/// Parse `eva.toml` text with strict error reporting, unknown-key inspection, and lane statuses.
/// Does not access the system credential vault or environment variables.
pub fn load_config_from_str_checked(path: &Path, txt: &str) -> Result<LoadedConfig, String> {
    let raw: toml::Value =
        toml::from_str(txt).map_err(|e| format_toml_parse_error(path, txt, &e))?;
    let has_models = raw.get("models").is_some();
    let mut cfg: EvaConfig =
        toml::from_str(txt).map_err(|e| format_toml_parse_error(path, txt, &e))?;
    cfg.lanes_override_models = !cfg.lanes.is_empty() && has_models;
    let unknown_keys = find_unknown_keys(&raw);
    let lane_statuses = compute_lane_statuses(&cfg, Some(&raw));
    Ok(LoadedConfig {
        config: cfg,
        source: Some(path.to_path_buf()),
        unknown_keys,
        lane_statuses,
    })
}

/// Load `<data_dir>/eva.toml` strictly: absent file returns defaults, parse/read error returns
/// one plain sentence with path, line, column, and reason.
pub fn load_config_from_dir(data_dir: &Path) -> Result<LoadedConfig, String> {
    let p = data_dir.join("eva.toml");
    let txt = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let cfg = EvaConfig::default();
            let lane_statuses = compute_lane_statuses(&cfg, None);
            return Ok(LoadedConfig {
                config: cfg,
                source: None,
                unknown_keys: Vec::new(),
                lane_statuses,
            });
        }
        Err(e) => {
            return Err(format!(
                "Settings file {} could not be read: {e}.",
                p.display()
            ));
        }
    };
    let raw: toml::Value =
        toml::from_str(&txt).map_err(|e| format_toml_parse_error(&p, &txt, &e))?;
    let mut loaded = load_config_from_str_checked(&p, &txt)?;
    loaded.config.reload_lane_keys();
    loaded.lane_statuses = compute_lane_statuses(&loaded.config, Some(&raw));
    Ok(loaded)
}

/// Load `<EVA_HOME>/eva.toml` strictly with startup diagnostics.
pub fn load_config_checked() -> Result<LoadedConfig, String> {
    load_config_from_dir(&default_data_dir())
}

#[allow(dead_code)]
pub fn load_config() -> EvaConfig {
    load_config_checked()
        .map(|l| l.config)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_engine_defaults_to_classic_and_supports_per_agent_override() {
        let def = EvaConfig::default();
        assert_eq!(def.chat_engine, ChatEngine::Classic);
        assert_eq!(def.chat_engine_for("eva"), ChatEngine::Classic);
        assert_eq!(def.chat_engine_for("forge"), ChatEngine::Classic);

        let cfg = load_config_str(
            r#"
chat_engine = "classic"

[agents.forge]
chat_engine = "harness"
workspace = "/tmp/demo-forge-ws"
"#,
        )
        .unwrap();
        assert_eq!(cfg.chat_engine_for("eva"), ChatEngine::Classic);
        assert_eq!(cfg.chat_engine_for("forge"), ChatEngine::Harness);

        let global_harness = load_config_str(
            r#"
chat_engine = "harness"

[agents.scout]
chat_engine = "classic"
"#,
        )
        .unwrap();
        assert_eq!(global_harness.chat_engine_for("eva"), ChatEngine::Harness);
        assert_eq!(global_harness.chat_engine_for("scout"), ChatEngine::Classic);
    }

    #[test]
    fn agent_workspace_uses_scratch_default_and_forbids_data_dir_or_home() {
        let root = std::env::temp_dir().join(format!("eva-ws-test-{}", uuid::Uuid::new_v4().simple()));
        let data_dir = root.join("data");
        let custom_ws = root.join("repo");
        fs::create_dir_all(&data_dir).unwrap();

        let mut cfg = EvaConfig::default();
        // Default: per-agent scratch folder inside data_dir, never data_dir itself.
        let scratch = cfg.agent_workspace("forge", &data_dir).unwrap();
        assert_eq!(scratch, data_dir.join("workspaces").join("forge"));
        assert!(scratch.is_dir());
        assert_ne!(scratch, data_dir);

        // Configured workspace works.
        cfg.agents.insert(
            "forge".into(),
            AgentConfig {
                chat_engine: Some(ChatEngine::Harness),
                workspace: Some(custom_ws.display().to_string()),
                kits: None,
                plugins: None,
            },
        );
        assert_eq!(cfg.agent_workspace("forge", &data_dir).unwrap(), custom_ws);
        assert!(custom_ws.is_dir());

        // Data folder itself is refused.
        cfg.agents.get_mut("forge").unwrap().workspace = Some(data_dir.display().to_string());
        assert!(cfg.agent_workspace("forge", &data_dir).is_err());

        // Home folder is refused.
        cfg.agents.get_mut("forge").unwrap().workspace = Some(home_dir().display().to_string());
        assert!(cfg.agent_workspace("forge", &data_dir).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_omp_tier_uses_agent_default_unless_a_preset_is_explicit() {
        for (setting, expected) in [
            ("", ""),
            (r#"omp_preset = """#, ""),
            (r#"omp_preset = "personal-plan""#, "personal-plan"),
        ] {
            let cfg = load_config_str(&format!("[models.tier3_codex_wrapper]\nenabled = true\n{setting}")).unwrap();
            let lane = cfg.effective_lanes().pop().unwrap();
            assert_eq!(lane.id, "tier3_codex_wrapper");
            let eva_router::LaneKind::Cli { args, preset, .. } = lane.kind else { panic!() };
            assert_eq!(preset, expected);
            if expected.is_empty() {
                assert_eq!(lane.label, "OMP (agent default)");
                assert_eq!(args, ["-p", "--no-session", "--mode", "text"]);
            } else {
                assert_eq!(lane.label, "OMP (personal-plan)");
                assert!(args.is_empty(), "the router must supply the selected preset");
            }
        }
    }

    #[test]
    fn default_config_has_no_unconfigured_lanes_and_vertex_label_is_neutral() {
        let mut cfg = EvaConfig::default();
        assert!(
            cfg.effective_lanes().is_empty(),
            "fresh default config must not include unconfigured tiers or hardcoded addresses"
        );
        assert!(cfg.models.tier2_windows_gpu.base_url.is_empty());
        assert!(cfg.models.tier4_fedora_local.base_url.is_empty());

        cfg.models.tier1_vertex_adc.project_id = "demo-proj".into();
        let lanes = cfg.effective_lanes();
        let v = lanes.iter().find(|l| l.id == "tier1_vertex_adc").unwrap();
        assert_eq!(v.label, "Google Vertex AI (gemini-4-neon)");
        assert_ne!(v.display_label(&v.id), "tier1_vertex_adc");

        cfg.models.tier1_vertex_adc.model = String::new();
        let lanes_no_model = cfg.effective_lanes();
        let v2 = lanes_no_model.iter().find(|l| l.id == "tier1_vertex_adc").unwrap();
        assert_eq!(v2.label, "Google Vertex AI");

        cfg.models.tier1_vertex_adc.label = "Custom Vertex".into();
        let lanes_custom = cfg.effective_lanes();
        let v3 = lanes_custom.iter().find(|l| l.id == "tier1_vertex_adc").unwrap();
        assert_eq!(v3.label, "Custom Vertex");
    }

    #[test]
    fn web_config_defaults_and_agent_kits_resolution() {
        let def = EvaConfig::default();
        assert!(def.web.enabled);
        assert!(def.web.reader_url.is_empty());
        assert!(def.web.reader_key_env.is_empty());
        assert!(def.web.allow_hosts.is_empty());
        assert_eq!(def.web.max_words, eva_webtools::DEFAULT_MAX_WORDS);
        assert!(def.web.to_webtools_config().firecrawl.is_none());

        let parsed = load_config_str(
            r#"
[web]
enabled = true
reader_url = "http://127.0.0.1:3002"
reader_key_env = "DEMO_READER_KEY"
max_words = 2500
timeout_secs = 20
allow_hosts = ["docs.internal"]

[agents.scout]
kits = ["general", "research-writing"]
"#,
        )
        .unwrap();
        assert_eq!(parsed.web.reader_url, "http://127.0.0.1:3002");
        assert_eq!(parsed.web.reader_key_env, "DEMO_READER_KEY");
        assert_eq!(parsed.web.max_words, 2500);
        assert_eq!(parsed.web.allow_hosts, vec!["docs.internal"]);
        let wt = parsed.web.to_webtools_config();
        assert!(wt.firecrawl.is_some());
        assert_eq!(wt.allowed_hosts, vec!["docs.internal"]);

        let ws = std::env::temp_dir().join(format!("eva-kits-cfg-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("package.json"), r#"{"name":"demo-app","dependencies":{"react":"18.0.0"}}"#).unwrap();

        // Main assistant and research agent default to ["general"].
        assert_eq!(
            def.kits_for_agent("eva", crate::policy::CapabilityLevel::Orchestrator, &ws),
            vec!["general"]
        );
        assert_eq!(
            def.kits_for_agent("scout", crate::policy::CapabilityLevel::ReadOnly, &ws),
            vec!["general"]
        );
        // Coding agent gets general + detected kit for its workspace.
        let forge_kits = def.kits_for_agent("forge", crate::policy::CapabilityLevel::WorktreeWrite, &ws);
        assert_eq!(forge_kits[0], "general");
        assert!(forge_kits.contains(&"web".to_string()), "expected detected web kit: {forge_kits:?}");
        // Explicit per-agent override wins.
        assert_eq!(
            parsed.kits_for_agent("scout", crate::policy::CapabilityLevel::ReadOnly, &ws),
            vec!["general", "research-writing"]
        );

        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn chat_approval_wait_and_agent_plugins_defaults_and_overrides() {
        let def = EvaConfig::default();
        assert_eq!(def.chat.approval_wait_secs, 180);

        assert_eq!(
            def.plugins_for_agent("eva", crate::policy::CapabilityLevel::Orchestrator),
            PluginSelection::All
        );
        assert_eq!(
            def.plugins_for_agent("scout", crate::policy::CapabilityLevel::ReadOnly),
            PluginSelection::All
        );
        assert_eq!(
            def.plugins_for_agent("sentinel", crate::policy::CapabilityLevel::ReadOnly),
            PluginSelection::None
        );
        assert_eq!(
            def.plugins_for_agent("forge", crate::policy::CapabilityLevel::WorktreeWrite),
            PluginSelection::None
        );

        let raw = r#"
[chat]
approval_wait_secs = 45

[agents.eva]
plugins = []

[agents.forge]
plugins = ["acct-1", "acct-2"]

[agents.sentinel]
plugins = ["all"]
"#;
        let parsed: EvaConfig = toml::from_str(raw).unwrap();
        assert_eq!(parsed.chat.approval_wait_secs, 45);
        assert_eq!(
            parsed.plugins_for_agent("eva", crate::policy::CapabilityLevel::Orchestrator),
            PluginSelection::None
        );
        assert_eq!(
            parsed.plugins_for_agent("forge", crate::policy::CapabilityLevel::WorktreeWrite),
            PluginSelection::Accounts(vec!["acct-1".into(), "acct-2".into()])
        );
        assert_eq!(
            parsed.plugins_for_agent("sentinel", crate::policy::CapabilityLevel::ReadOnly),
            PluginSelection::All
        );
    }

    #[test]
    fn lane_key_resolution_handles_env_vault_missing_conflict_reload_and_redaction() {
        use eva_plugins::{MemoryVault, UnavailableVault, Vault, VAULT_SERVICE};

        let planted_env = "sk-planted-env-key-112233";
        let planted_vault = "sk-planted-vault-key-445566";
        let rotated_vault = "sk-planted-vault-key-778899";

        let toml_txt = r#"
[[lanes]]
id = "env-ok"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:18100/v1"
model = "m-env"
api_key_env = "DEMO_ENV_OK"

[[lanes]]
id = "env-missing"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:18101/v1"
model = "m-env-miss"
api_key_env = "DEMO_ENV_MISSING"

[[lanes]]
id = "vault-ok"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:18102/v1"
model = "m-vault"
api_key_vault = "lane:vault-ok"

[[lanes]]
id = "vault-missing"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:18103/v1"
model = "m-vault-miss"
api_key_vault = "lane:vault-missing"

[[lanes]]
id = "both-sources"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:18104/v1"
model = "m-both"
api_key_env = "DEMO_ENV_OK"
api_key_vault = "lane:vault-ok"
"#;

        let vault = MemoryVault::new();
        vault
            .put(VAULT_SERVICE, "lane:vault-ok", planted_vault)
            .unwrap();

        let mut cfg = load_config_str(toml_txt).unwrap();
        cfg.resolve_lane_keys_with(
            |k| if k == "DEMO_ENV_OK" { Some(planted_env.to_string()) } else { None },
            &vault,
        );

        let reasons = cfg.lane_not_ready_reasons();
        assert!(!reasons.contains_key("env-ok"));
        assert!(!reasons.contains_key("vault-ok"));
        assert_eq!(
            reasons.get("env-missing").map(String::as_str),
            Some("the key variable DEMO_ENV_MISSING is not set")
        );
        assert_eq!(
            reasons.get("vault-missing").map(String::as_str),
            Some("the vault key 'lane:vault-missing' is not set")
        );
        assert_eq!(
            reasons.get("both-sources").map(String::as_str),
            Some("cannot use both api_key_env and api_key_vault on the same lane")
        );

        let ready = cfg.ready_lanes();
        let ready_ids: Vec<&str> = ready.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ready_ids, vec!["env-ok", "vault-ok"]);
        match &ready[0].kind {
            eva_router::LaneKind::OpenAi { api_key, .. } => assert_eq!(api_key, planted_env),
            other => panic!("unexpected kind: {other:?}"),
        }
        match &ready[1].kind {
            eva_router::LaneKind::OpenAi { api_key, .. } => assert_eq!(api_key, planted_vault),
            other => panic!("unexpected kind: {other:?}"),
        }

        // Never leaks in Debug or serialized TOML.
        let debug_str = format!("{cfg:?}");
        assert!(!debug_str.contains(planted_env), "env secret leaked in Debug!");
        assert!(!debug_str.contains(planted_vault), "vault secret leaked in Debug!");
        let serialized = toml::to_string(&cfg).unwrap();
        assert!(!serialized.contains(planted_env), "env secret leaked in TOML!");
        assert!(!serialized.contains(planted_vault), "vault secret leaked in TOML!");

        // Deleting a mirrored account retires its cached key immediately in
        // every clone without changing the environment lane or the file.
        let other_view = cfg.clone();
        cfg.forget_lane_vault_slot("lane:vault-ok");
        assert!(other_view.lane_key_forgotten("vault-ok"));
        assert!(!other_view.lane_key_forgotten("env-ok"));
        assert_eq!(other_view.ready_lanes().len(), 1);
        assert!(other_view.file_lanes().iter().all(|l| l.id != "vault-ok"));

        // Settings reload picks up updated vault value in memory.
        vault
            .put(VAULT_SERVICE, "lane:vault-ok", rotated_vault)
            .unwrap();
        cfg.reload_from_str_with(
            toml_txt,
            |k| if k == "DEMO_ENV_OK" { Some(planted_env.to_string()) } else { None },
            &vault,
        )
        .unwrap();
        let ready_after = cfg.ready_lanes();
        match &ready_after[1].kind {
            eva_router::LaneKind::OpenAi { api_key, .. } => assert_eq!(api_key, rotated_vault),
            other => panic!("unexpected kind: {other:?}"),
        }

        // Unavailable vault marks vault lane not ready with plain reason.
        cfg.resolve_lane_keys_with(|_| None, &UnavailableVault);
        assert_eq!(
            cfg.lane_not_ready_reasons().get("vault-ok").map(String::as_str),
            Some("the credential vault is not available on this computer")
        );
    }

    #[test]
    fn unparseable_settings_file_returns_plain_sentence_with_path_line_col_reason() {
        let dir = std::env::temp_dir().join(format!(
            "eva-cfg-bad-toml-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        let cfg_path = dir.join("eva.toml");
        fs::write(&cfg_path, "owner_name = \"Alex\"\n[server\nbind = \"127.0.0.1:4310\"\n")
            .unwrap();

        let err = load_config_from_dir(&dir).unwrap_err();
        assert!(err.contains(&cfg_path.display().to_string()), "missing path: {err}");
        assert!(err.contains("line 2"), "missing line 2: {err}");
        assert!(err.contains("column "), "missing column: {err}");
        assert!(!err.contains('\n'), "expected one plain sentence: {err}");
        assert!(err.ends_with('.'), "expected sentence ending with period: {err}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn absent_settings_file_uses_defaults_and_reports_none() {
        let dir = std::env::temp_dir().join(format!(
            "eva-cfg-absent-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();

        let loaded = load_config_from_dir(&dir).unwrap();
        assert!(loaded.source.is_none());
        assert_eq!(loaded.config.chat_engine, ChatEngine::Classic);
        assert!(loaded.unknown_keys.is_empty());
        let report = loaded.startup_report();
        assert!(report.contains("Settings file: none, using defaults"));
        assert!(report.contains("Chat engine: classic"));
        assert!(report.contains("Not set: owner name"));
        assert!(report.contains("Not set: default code folder"));
        assert!(report.contains("Not set: message bot"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_report_for_full_empty_and_two_lanes_off_for_different_reasons() {
        // 1. Full file
        let full_path = PathBuf::from("/tmp/demo-full/eva.toml");
        let full_txt = r#"
owner_name = "Alex"
chat_engine = "harness"

[workbench]
default_repo = "/home/user/demo-repo"

[telegram]
enabled = true
bot_username = "demo_helper_bot"
owner_chat_id = 424242

[[lanes]]
id = "primary"
kind = "vertex"
enabled = true
project_id = "demo-proj-full"
location = "global"
model = "gemini-4-neon"

[[lanes]]
id = "local-gpu"
kind = "openai"
enabled = true
base_url = "http://192.0.2.10:8080/v1"
model = "local-demo-model"
"#;
        let full = load_config_from_str_checked(&full_path, full_txt).unwrap();
        let full_report = full.startup_report();
        assert!(full_report.contains("Settings file: /tmp/demo-full/eva.toml"));
        assert!(full_report.contains("Chat engine: harness"));
        assert!(full_report.contains("primary (vertex (global)): on"));
        assert!(full_report.contains("local-gpu (192.0.2.10:8080): on"));
        assert!(!full_report.contains("Not set:"));
        assert!(!full_report.contains("demo-proj-full"));
        assert!(!full_report.contains("demo_helper_bot"));

        // 2. Empty file
        let empty_path = PathBuf::from("/tmp/demo-empty/eva.toml");
        let empty = load_config_from_str_checked(&empty_path, "").unwrap();
        let empty_report = empty.startup_report();
        assert!(empty_report.contains("Settings file: /tmp/demo-empty/eva.toml"));
        assert!(empty_report.contains("Chat engine: classic"));
        assert!(empty_report.contains("tier1_vertex_adc (vertex (global)): off (section missing in the settings file)"));
        assert!(empty_report.contains("Not set: owner name"));
        assert!(empty_report.contains("Not set: default code folder"));
        assert!(empty_report.contains("Not set: message bot"));

        // 3. Two lanes off for different reasons
        let two_off_path = PathBuf::from("/tmp/demo-two-off/eva.toml");
        let two_off_txt = r#"
[[lanes]]
id = "cloud-vertex"
kind = "vertex"
enabled = true
project_id = ""
location = "us-central1"

[[lanes]]
id = "remote-openai"
kind = "openai"
enabled = true
base_url = ""

[[lanes]]
id = "disabled-lane"
kind = "openai"
enabled = false
base_url = "http://192.0.2.20:9000/v1"
"#;
        let two_off = load_config_from_str_checked(&two_off_path, two_off_txt).unwrap();
        let two_off_report = two_off.startup_report();
        assert!(two_off_report.contains("cloud-vertex (vertex (us-central1)): off (no project id)"));
        assert!(two_off_report.contains("remote-openai (none): off (no address)"));
        assert!(two_off_report.contains("disabled-lane (192.0.2.20:9000): off (switched off in the settings file)"));
    }

    #[test]
    fn startup_report_never_leaks_secrets_or_project_ids() {
        let secret_api_key = "sk-invented-secret-key-99887766";
        let secret_project = "invented-gcp-project-554433";
        let secret_url_user = "secretuser:secretpass99";
        let secret_url_query = "token=invented-query-token-7766";
        let secret_bot = "invented_private_bot_name";
        let secret_unknown_val = "invented-unknown-secret-value-1122";
        let secret_cli_arg = "sk-cli-arg-secret-3344";

        let txt = format!(
            r#"
owner_name = "Jordan"
mystery_secret_field = "{secret_unknown_val}"

[workbench]
default_repo = "/home/user/demo-repo"

[telegram]
enabled = true
bot_username = "{secret_bot}"
owner_chat_id = 987654321

[[lanes]]
id = "v1"
kind = "vertex"
enabled = true
project_id = "{secret_project}"
location = "global"
model = "gemini-4-neon"

[[lanes]]
id = "o1"
kind = "openai"
enabled = true
base_url = "https://{secret_url_user}@api.example.com:8443/v1?{secret_url_query}"
api_key = "{secret_api_key}"
model = "demo-model"

[[lanes]]
id = "c1"
kind = "cli"
enabled = true
bin = "/usr/local/bin/omp"
args = ["--token", "{secret_cli_arg}"]
"#
        );
        let loaded =
            load_config_from_str_checked(Path::new("/tmp/demo-secrets/eva.toml"), &txt).unwrap();
        let report = loaded.startup_report();
        for secret in [
            secret_api_key,
            secret_project,
            secret_url_user,
            "secretpass99",
            secret_url_query,
            secret_bot,
            secret_unknown_val,
            secret_cli_arg,
        ] {
            assert!(
                !report.contains(secret),
                "secret '{secret}' leaked into startup report:\n{report}"
            );
        }
        assert!(report.contains("o1 (api.example.com:8443): on"));
        assert!(report.contains("c1 (omp): on"));
    }

    #[test]
    fn unknown_keys_reported_with_and_without_nearest_match() {
        let txt = r#"
owner_nam = "Alex"
zzz_removed_legacy_flag = true

[server]
bnd = "127.0.0.1:4310"
completely_unknown_option = 42
"#;
        let loaded =
            load_config_from_str_checked(Path::new("/tmp/demo-unknown/eva.toml"), txt).unwrap();
        assert_eq!(loaded.unknown_keys.len(), 4);
        let report = loaded.startup_report();
        assert!(
            report.contains("Key 'owner_nam' is not understood (nearest known key: 'owner_name')."),
            "report:\n{report}"
        );
        assert!(
            report.contains("Key 'zzz_removed_legacy_flag' is not understood."),
            "report:\n{report}"
        );
        assert!(
            !report.contains("zzz_removed_legacy_flag' is not understood (nearest"),
            "unexpected near match:\n{report}"
        );
        assert!(
            report.contains("Key 'server.bnd' is not understood (nearest known key: 'bind')."),
            "report:\n{report}"
        );
        assert!(
            report.contains("Key 'server.completely_unknown_option' is not understood."),
            "report:\n{report}"
        );
    }

    #[test]
    fn older_form_models_file_turns_on_expected_lanes_in_order_and_reports_omitted_tier() {
        let older_form = r#"
owner_name = "Sam"

[workbench]
default_repo = "/home/user/demo-repo"

[telegram]
enabled = true
bot_username = "demo_eva_bot"
owner_chat_id = 10001

[models.tier1_vertex_adc]
enabled = true
project_id = "demo-vertex-project"
location = "global"
model = "gemini-4-neon"
fast_model = "gemini-4-hydrogen"

[models.tier2_windows_gpu]
enabled = true
label = "Demo GPU"
base_url = "http://192.0.2.10:8080/v1"
model = "demo-gpu-32b"

[models.tier3_codex_wrapper]
enabled = true
omp_bin = "omp"
omp_preset = "codex-sol"

[models.tier4_fedora_local]
enabled = true
label = "Demo Local Backup"
base_url = "http://127.0.0.1:10532/v1"
model = "demo-local-9b"
"#;
        // Note: [models.tier4_amazon_ergo] is intentionally left out.
        let loaded = load_config_from_str_checked(
            Path::new("/home/user/.eva-runtime/eva.toml"),
            older_form,
        )
        .unwrap();
        assert!(loaded.unknown_keys.is_empty(), "unexpected unknown keys: {:?}", loaded.unknown_keys);

        let active_ids: Vec<String> = loaded
            .config
            .effective_lanes()
            .into_iter()
            .map(|l| l.id)
            .collect();
        assert_eq!(
            active_ids,
            vec![
                "tier1_vertex_adc",
                "tier2_windows_gpu",
                "tier3_codex_wrapper",
                "tier4_fedora_local",
            ]
        );

        let report = loaded.startup_report();
        assert!(report.contains("tier1_vertex_adc (vertex (global)): on"));
        assert!(report.contains("tier2_windows_gpu (192.0.2.10:8080): on"));
        assert!(report.contains("tier3_codex_wrapper (omp): on"));
        assert!(report.contains("tier4_amazon_ergo (omp): off (section missing in the settings file)"));
        assert!(report.contains("tier4_fedora_local (127.0.0.1:10532): on"));
        assert!(!report.contains("demo-vertex-project"));
        assert!(!report.contains("demo_eva_bot"));
        assert!(!report.contains("Not set:"));
    }

    #[test]
    fn old_settings_without_new_keys_keep_4cec22b_defaults_and_new_settings_apply_them() {
        let old_toml = r#"
[[lanes]]
id = "cli-demo"
label = "Demo CLI"
kind = "cli"
enabled = true
bin = "demo-cli"
timeout_secs = 45
"#;
        let old_loaded = load_config_from_str_checked(
            Path::new("/home/user/.eva-runtime/eva.toml"),
            old_toml,
        )
        .unwrap();
        assert!(old_loaded.unknown_keys.is_empty(), "{:?}", old_loaded.unknown_keys);
        // (a) Omitted cli_timeout_grace_secs -> unbounded CLI lane (timeout_secs == 0).
        assert_eq!(old_loaded.config.router.cli_timeout_grace_secs, None);
        let old_lanes = old_loaded.config.effective_lanes();
        assert_eq!(old_lanes[0].limits.timeout_secs, 0);
        // (b) Omitted [evidence_gate] -> 1 judge, no overall timeout, small checks enabled.
        assert_eq!(old_loaded.config.evidence_gate.judges, 1);
        assert_eq!(old_loaded.config.evidence_gate.timeout_secs, None);
        assert!(old_loaded.config.evidence_gate.small_checks);
        // (c) Omitted live_lookup_words -> empty.
        assert!(old_loaded.config.live_lookup_words.is_empty());

        let new_toml = r#"
live_lookup_words = ["zara", "northstar"]

[router]
cli_timeout_grace_secs = 20

[evidence_gate]
judges = 2
timeout_secs = 60
small_checks = false

[[lanes]]
id = "cli-demo"
label = "Demo CLI"
kind = "cli"
enabled = true
bin = "demo-cli"
timeout_secs = 45
"#;
        let new_loaded = load_config_from_str_checked(
            Path::new("/home/user/.eva-runtime/eva.toml"),
            new_toml,
        )
        .unwrap();
        assert!(new_loaded.unknown_keys.is_empty(), "{:?}", new_loaded.unknown_keys);
        // (a) Present cli_timeout_grace_secs = 20 -> 45.max(15) + 20 = 65s.
        assert_eq!(new_loaded.config.router.cli_timeout_grace_secs, Some(20));
        let new_lanes = new_loaded.config.effective_lanes();
        assert_eq!(new_lanes[0].limits.timeout_secs, 65);
        // (b) Present [evidence_gate] settings honored.
        assert_eq!(new_loaded.config.evidence_gate.judges, 2);
        assert_eq!(new_loaded.config.evidence_gate.timeout_secs, Some(60));
        assert!(!new_loaded.config.evidence_gate.small_checks);
        // (c) Present live_lookup_words loaded.
        assert_eq!(new_loaded.config.live_lookup_words, vec!["zara", "northstar"]);
    }

    #[test]
    fn slack_channels_default_empty_and_load_as_a_known_key() {
        assert!(EvaConfig::default().connectors.slack_channels.is_empty());
        let loaded = load_config_from_str_checked(
            Path::new("/home/user/.eva-runtime/eva.toml"),
            "[connectors]\nslack_channels = [\"general\", \"#bugs\", \"two words\"]\n",
        )
        .unwrap();
        assert!(loaded.unknown_keys.is_empty(), "{:?}", loaded.unknown_keys);
        assert_eq!(loaded.config.connectors.slack_channels, vec!["general", "#bugs", "two words"]);
        assert_eq!(clean_slack_channels(&loaded.config.connectors.slack_channels), vec!["general", "bugs"]);
    }

    #[test]
    fn the_scratch_folder_has_a_default_and_takes_a_configured_path() {
        let d = WorkbenchPluginConfig::default();
        assert_eq!(d.effective_scratch_repo(), expand_tilde("~/eva-scratch"));
        let blank = WorkbenchPluginConfig { scratch_repo: "  ".into(), ..Default::default() };
        assert_eq!(blank.effective_scratch_repo(), expand_tilde("~/eva-scratch"));
        let set = WorkbenchPluginConfig { scratch_repo: "/srv/jobs".into(), ..Default::default() };
        assert_eq!(set.effective_scratch_repo(), PathBuf::from("/srv/jobs"));
        let cfg: EvaConfig = toml::from_str("[workbench]\nscratch_repo = \"~/one-off\"\n").unwrap();
        assert_eq!(cfg.workbench.effective_scratch_repo(), expand_tilde("~/one-off"));
    }

    #[test]
    fn run_folders_is_a_known_key_empty_by_default_and_a_relative_entry_is_reported() {
        assert!(WorkbenchPluginConfig::default().run_folders.is_empty());
        // A full path as this system writes one.
        let full = if cfg!(windows) { r"C:\work" } else { "/home/user/work" };
        let txt = format!("[workbench]\nrun_folders = [{}, \"~/experiments\", \"notes\"]\nrun_folder = []\n", toml::Value::from(full));
        let loaded = load_config_from_str_checked(Path::new("/home/user/.eva-runtime/eva.toml"), &txt).unwrap();
        assert_eq!(loaded.config.workbench.run_folders, [full, "~/experiments", "notes"]);
        // The key is known; a misspelling of it is pointed back to it.
        let unknown: Vec<(&str, Option<&str>)> = loaded.unknown_keys.iter().map(|k| (k.path.as_str(), k.nearest.as_deref())).collect();
        assert_eq!(unknown, [("workbench.run_folder", Some("run_folders"))]);
        let report = loaded.startup_report();
        assert!(
            report.contains(&format!("Not used: 'notes' under [workbench] run_folders is not a full path (such as {FULL_PATH_EXAMPLE}, or one that starts with ~/).")),
            "{report}"
        );
        assert!(!report.contains(&format!("'{full}'")) && !report.contains("'~/experiments'"), "{report}");
    }

    #[test]
    fn empty_owner_name_and_default_repo_resolve_safely_to_none() {
        let toml = r#"
owner_name = "   "

[workbench]
default_repo = ""
"#;
        let cfg = load_config_str(toml).unwrap();
        assert_eq!(cfg.owner_display_name(), None);
        assert_eq!(cfg.workbench.effective_default_repo(), None);

        let populated = r#"
owner_name = "  Sam  "

[workbench]
default_repo = "/home/user/demo-repo"
"#;
        let cfg2 = load_config_str(populated).unwrap();
        assert_eq!(cfg2.owner_display_name(), Some("Sam"));
        assert_eq!(
            cfg2.workbench.effective_default_repo(),
            Some(PathBuf::from("/home/user/demo-repo"))
        );
    }

    #[test]
    fn setup_generated_config_parses_with_zero_unknown_keys_and_present_defaults() {
        let setup_toml = r#"
# Default Eva configuration created by first-time setup.
# Listening on this computer only; no chat services are connected.

# Chat engine for conversations: "harness" uses Eva's own harness ("classic" is the other choice).
chat_engine = "harness"

# Extra words or names that start a live tool look-up (added to the built-in general words).
live_lookup_words = []

[router]
# Extra seconds a command-line model lane may run past its own limit (0 stops at the limit).
cli_timeout_grace_secs = 0

[evidence_gate]
# Number of final judge calls run by the automatic evidence check.
judges = 1
# Overall time limit in seconds for one evidence check before it holds the draft.
timeout_secs = 60
# Run the two extra Stage 1 small check agents before the final judge.
small_checks = false

[server]
bind = "127.0.0.1:4310"
local_socket = true

[telegram]
enabled = false

[[lanes]]
id = "local"
label = "Local model"
kind = "openai"
enabled = false
base_url = "http://127.0.0.1:11434/v1"
model = ""
timeout_secs = 60
"#;
        let loaded = load_config_from_str_checked(
            Path::new("/home/user/.eva-runtime/eva.toml"),
            setup_toml,
        )
        .unwrap();
        assert!(loaded.unknown_keys.is_empty(), "{:?}", loaded.unknown_keys);
        assert_eq!(loaded.config.chat_engine, ChatEngine::Harness);
        assert!(loaded.config.live_lookup_words.is_empty());
        assert_eq!(loaded.config.router.cli_timeout_grace_secs, Some(0));
        assert_eq!(loaded.config.evidence_gate.judges, 1);
        assert_eq!(loaded.config.evidence_gate.timeout_secs, Some(60));
        assert!(!loaded.config.evidence_gate.small_checks);
    }
}

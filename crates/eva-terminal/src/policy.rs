//! Security policies, configuration, shell resolution, working-directory sanitization, and safe
//! quick-command presets for Eva's web terminal.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::TerminalError;

/// Default maximum number of concurrent interactive terminal sessions.
pub const DEFAULT_MAX_SESSIONS: usize = 4;
/// Default idle timeout before an inactive session is reaped (30 minutes).
pub const DEFAULT_IDLE_TIMEOUT_SECS: u64 = 1800;
/// Default time-to-live for a single-use WebSocket attach ticket (15 seconds).
pub const DEFAULT_TICKET_TTL_SECS: u64 = 15;

fn default_enabled() -> bool {
    true
}

fn default_max_sessions() -> usize {
    DEFAULT_MAX_SESSIONS
}

fn default_idle_timeout_secs() -> u64 {
    DEFAULT_IDLE_TIMEOUT_SECS
}

fn default_ticket_ttl_secs() -> u64 {
    DEFAULT_TICKET_TTL_SECS
}

/// Configuration for [`crate::TerminalManager`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalConfig {
    /// Whether interactive web terminal sessions are permitted.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Hard cap on simultaneously open terminal sessions.
    #[serde(default = "default_max_sessions")]
    pub max_sessions: usize,
    /// Seconds of inactivity before an open session is automatically closed (`0` disables idle
    /// reaping for attached sessions; expired unattached tickets are still reaped).
    #[serde(default = "default_idle_timeout_secs")]
    pub idle_timeout_secs: u64,
    /// Seconds a single-use WebSocket attach ticket remains valid after session creation.
    #[serde(default = "default_ticket_ttl_secs")]
    pub ticket_ttl_secs: u64,
    /// Default working directory used when a request does not specify one.
    #[serde(default)]
    pub default_cwd: Option<PathBuf>,
    /// Default shell override (if unset, resolved from the operating system safely).
    #[serde(default)]
    pub shell: Option<String>,
    /// Optional allowlist of directory roots that terminal working directories must stay inside.
    /// When empty, any existing directory without `..` traversal segments is permitted.
    #[serde(default)]
    pub allowed_cwd_roots: Vec<PathBuf>,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            enabled: default_enabled(),
            max_sessions: default_max_sessions(),
            idle_timeout_secs: default_idle_timeout_secs(),
            ticket_ttl_secs: default_ticket_ttl_secs(),
            default_cwd: None,
            shell: None,
            allowed_cwd_roots: Vec::new(),
        }
    }
}

/// Safe, fixed-argument presets exposed in the Web Terminal toolbar so users can run interactive
/// sign-ins and diagnostics without crafting raw shell commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuickCommand {
    /// Interactive login shell.
    Shell,
    /// Sign in to FreeHand with a ChatGPT account (`freehand login --no-browser`).
    FreehandLoginChatgpt,
    /// Configure FreeHand with an Anthropic API key (`freehand login anthropic`).
    FreehandLoginAnthropic,
    /// Configure FreeHand with an OpenAI API key (`freehand login openai`).
    FreehandLoginOpenai,
    /// Sign in to FreeHand with GitHub Copilot (`freehand login copilot`).
    FreehandLoginCopilot,
    /// Configure FreeHand with Google Cloud Vertex AI ADC (`freehand login vertex --default`).
    FreehandLoginVertex,
    /// Check FreeHand sign-in and provider status (`freehand status`).
    FreehandStatus,
    /// Run FreeHand environment diagnostics (`freehand doctor`).
    FreehandDoctor,
    /// List configured Eva plugins (`eva plugins list`).
    EvaPluginsList,
    /// Run Eva environment diagnostics (`eva doctor`).
    EvaDoctor,
    /// Log in to OMP with OpenAI Codex (`omp login openai-codex`).
    OmpLoginCodex,
    /// Log in to OMP with Anthropic (`omp login anthropic`).
    OmpLoginAnthropic,
    /// Log in to OMP with Google Gemini CLI (`omp login google-gemini-cli`).
    OmpLoginGoogle,
    /// Log in to OMP with GitHub Copilot (`omp login github-copilot`).
    OmpLoginCopilot,
    /// Sign in to Codex (`codex login`).
    CodexLogin,
    /// Sign in to Claude Code (`claude auth login`).
    ClaudeLogin,
    /// Sign in to Antigravity (`agy login --no-browser`).
    AgyLogin,
    /// Sign in to a coding agent that speaks the Agent Client Protocol, with its own command.
    CopilotLogin,
    GrokLogin,
    CursorLogin,
    KimiLogin,
    QwenLogin,
    OpencodeLogin,
    GooseLogin,
    GeminiLogin,
}

/// The sign-in of such an agent.
struct AgentLogin {
    id: &'static str,
    label: &'static str,
    about: &'static str,
    preview: &'static str,
    program: &'static str,
    args: &'static [&'static str],
}

/// User-facing metadata describing a [`QuickCommand`] for the Web Terminal toolbar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickCommandInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub command_preview: &'static str,
}

impl QuickCommand {
    /// Every supported quick-command preset in toolbar display order.
    pub const ALL: &'static [QuickCommand] = &[
        QuickCommand::Shell,
        QuickCommand::FreehandLoginChatgpt,
        QuickCommand::FreehandLoginAnthropic,
        QuickCommand::FreehandLoginOpenai,
        QuickCommand::FreehandLoginCopilot,
        QuickCommand::FreehandLoginVertex,
        QuickCommand::FreehandStatus,
        QuickCommand::FreehandDoctor,
        QuickCommand::EvaPluginsList,
        QuickCommand::EvaDoctor,
        QuickCommand::OmpLoginCodex,
        QuickCommand::OmpLoginAnthropic,
        QuickCommand::OmpLoginGoogle,
        QuickCommand::OmpLoginCopilot,
        QuickCommand::CodexLogin,
        QuickCommand::ClaudeLogin,
        QuickCommand::AgyLogin,
        QuickCommand::CopilotLogin,
        QuickCommand::GrokLogin,
        QuickCommand::CursorLogin,
        QuickCommand::KimiLogin,
        QuickCommand::QwenLogin,
        QuickCommand::OpencodeLogin,
        QuickCommand::GooseLogin,
        QuickCommand::GeminiLogin,
    ];

    const fn agent(self) -> Option<AgentLogin> {
        const fn of(id: &'static str, label: &'static str, about: &'static str, preview: &'static str, program: &'static str, args: &'static [&'static str]) -> Option<AgentLogin> {
            Some(AgentLogin { id, label, about, preview, program, args })
        }
        const OWN: &str = "Sign in with the agent's own login command.";
        match self {
            QuickCommand::CopilotLogin => of("copilot-login", "GitHub Copilot Login", OWN, "copilot login", "copilot", &["login"]),
            QuickCommand::GrokLogin => of("grok-login", "Grok Build Login", OWN, "grok login --device-code", "grok", &["login", "--device-code"]),
            QuickCommand::CursorLogin => of("cursor-login", "Cursor Login", OWN, "cursor-agent login", "cursor-agent", &["login"]),
            QuickCommand::KimiLogin => of("kimi-login", "Kimi Code Login", OWN, "kimi login", "kimi", &["login"]),
            QuickCommand::QwenLogin => of("qwen-login", "Qwen Code Login", "Opens Qwen Code. Type /auth in it to sign in.", "qwen", "qwen", &[]),
            QuickCommand::OpencodeLogin => of("opencode-login", "OpenCode Login", OWN, "opencode auth login", "opencode", &["auth", "login"]),
            QuickCommand::GooseLogin => of("goose-login", "Goose Setup", "Choose a provider in Goose's own setup.", "goose configure", "goose", &["configure"]),
            QuickCommand::GeminiLogin => of("gemini-login", "Gemini CLI Login", "Opens Gemini CLI. Type /auth in it to sign in.", "gemini", "gemini", &[]),
            _ => None,
        }
    }

    /// Static user-facing name of the helper program launched by this preset, or `None` for the
    /// interactive shell preset.
    pub const fn program_label(self) -> Option<&'static str> {
        match self {
            QuickCommand::Shell => None,
            QuickCommand::FreehandLoginChatgpt
            | QuickCommand::FreehandLoginAnthropic
            | QuickCommand::FreehandLoginOpenai
            | QuickCommand::FreehandLoginCopilot
            | QuickCommand::FreehandLoginVertex
            | QuickCommand::FreehandStatus
            | QuickCommand::FreehandDoctor => Some("FreeHand"),
            QuickCommand::EvaPluginsList | QuickCommand::EvaDoctor => Some("Eva CLI"),
            QuickCommand::OmpLoginCodex
            | QuickCommand::OmpLoginAnthropic
            | QuickCommand::OmpLoginGoogle
            | QuickCommand::OmpLoginCopilot => Some("OMP"),
            QuickCommand::CodexLogin => Some("Codex"),
            QuickCommand::ClaudeLogin => Some("Claude Code"),
            QuickCommand::AgyLogin => Some("Antigravity"),
            QuickCommand::CopilotLogin => Some("GitHub Copilot"),
            QuickCommand::GrokLogin => Some("Grok Build"),
            QuickCommand::CursorLogin => Some("Cursor"),
            QuickCommand::KimiLogin => Some("Kimi Code"),
            QuickCommand::QwenLogin => Some("Qwen Code"),
            QuickCommand::OpencodeLogin => Some("OpenCode"),
            QuickCommand::GooseLogin => Some("Goose"),
            QuickCommand::GeminiLogin => Some("Gemini CLI"),
        }
    }

    /// Parse a preset identifier (kebab-case or snake_case, case-insensitive).
    pub fn parse(raw: &str) -> Result<Self, TerminalError> {
        let key = raw.trim().to_ascii_lowercase().replace('_', "-");
        match key.as_str() {
            "shell" => Ok(QuickCommand::Shell),
            "freehand-login-chatgpt" => Ok(QuickCommand::FreehandLoginChatgpt),
            "freehand-login-anthropic" => Ok(QuickCommand::FreehandLoginAnthropic),
            "freehand-login-openai" => Ok(QuickCommand::FreehandLoginOpenai),
            "freehand-login-copilot" => Ok(QuickCommand::FreehandLoginCopilot),
            "freehand-login-vertex" => Ok(QuickCommand::FreehandLoginVertex),
            "freehand-status" => Ok(QuickCommand::FreehandStatus),
            "freehand-doctor" => Ok(QuickCommand::FreehandDoctor),
            "eva-plugins-list" => Ok(QuickCommand::EvaPluginsList),
            "eva-doctor" => Ok(QuickCommand::EvaDoctor),
            "omp-login-codex" => Ok(QuickCommand::OmpLoginCodex),
            "omp-login-anthropic" => Ok(QuickCommand::OmpLoginAnthropic),
            "omp-login-google" => Ok(QuickCommand::OmpLoginGoogle),
            "omp-login-copilot" => Ok(QuickCommand::OmpLoginCopilot),
            "codex-login" => Ok(QuickCommand::CodexLogin),
            "claude-login" => Ok(QuickCommand::ClaudeLogin),
            "agy-login" => Ok(QuickCommand::AgyLogin),
            other => Self::ALL.iter().copied().find(|one| one.agent().is_some_and(|agent| agent.id == other))
                .ok_or_else(|| TerminalError::UnknownQuickCommand(raw.trim().to_string())),
        }
    }

    /// Stable kebab-case identifier used in API requests and audit logs.
    pub fn id(self) -> &'static str {
        if let Some(agent) = self.agent() {
            return agent.id;
        }
        match self {
            QuickCommand::Shell => "shell",
            QuickCommand::FreehandLoginChatgpt => "freehand-login-chatgpt",
            QuickCommand::FreehandLoginAnthropic => "freehand-login-anthropic",
            QuickCommand::FreehandLoginOpenai => "freehand-login-openai",
            QuickCommand::FreehandLoginCopilot => "freehand-login-copilot",
            QuickCommand::FreehandLoginVertex => "freehand-login-vertex",
            QuickCommand::FreehandStatus => "freehand-status",
            QuickCommand::FreehandDoctor => "freehand-doctor",
            QuickCommand::EvaPluginsList => "eva-plugins-list",
            QuickCommand::EvaDoctor => "eva-doctor",
            QuickCommand::OmpLoginCodex => "omp-login-codex",
            QuickCommand::OmpLoginAnthropic => "omp-login-anthropic",
            QuickCommand::OmpLoginGoogle => "omp-login-google",
            QuickCommand::OmpLoginCopilot => "omp-login-copilot",
            QuickCommand::CodexLogin => "codex-login",
            QuickCommand::ClaudeLogin => "claude-login",
            QuickCommand::AgyLogin => "agy-login",
            _ => "",
        }
    }

    /// Plain-word button label for the Web Terminal UI.
    pub fn label(self) -> &'static str {
        if let Some(agent) = self.agent() {
            return agent.label;
        }
        match self {
            QuickCommand::Shell => "Shell",
            QuickCommand::FreehandLoginChatgpt => "FreeHand Login (ChatGPT)",
            QuickCommand::FreehandLoginAnthropic => "FreeHand Login (Anthropic)",
            QuickCommand::FreehandLoginOpenai => "FreeHand Login (OpenAI)",
            QuickCommand::FreehandLoginCopilot => "FreeHand Login (Copilot)",
            QuickCommand::FreehandLoginVertex => "FreeHand Login (Vertex AI)",
            QuickCommand::FreehandStatus => "FreeHand Status",
            QuickCommand::FreehandDoctor => "FreeHand Doctor",
            QuickCommand::EvaPluginsList => "Eva Plugins",
            QuickCommand::EvaDoctor => "Eva Doctor",
            QuickCommand::OmpLoginCodex => "OMP Login (ChatGPT/Codex)",
            QuickCommand::OmpLoginAnthropic => "OMP Login (Anthropic)",
            QuickCommand::OmpLoginGoogle => "OMP Login (Google/Vertex)",
            QuickCommand::OmpLoginCopilot => "OMP Login (GitHub Copilot)",
            QuickCommand::CodexLogin => "Codex Login",
            QuickCommand::ClaudeLogin => "Claude Code Login",
            QuickCommand::AgyLogin => "Antigravity Login",
            _ => "",
        }
    }

    /// Short plain-word explanation of what this preset runs.
    pub fn description(self) -> &'static str {
        if let Some(agent) = self.agent() {
            return agent.about;
        }
        match self {
            QuickCommand::Shell => "Open an interactive shell session.",
            QuickCommand::FreehandLoginChatgpt => {
                "Sign in to FreeHand with ChatGPT without launching a server browser (forward port 1455 over SSH if connecting remotely)."
            }
            QuickCommand::FreehandLoginAnthropic => {
                "Configure FreeHand with an Anthropic API key."
            }
            QuickCommand::FreehandLoginOpenai => "Configure FreeHand with an OpenAI API key.",
            QuickCommand::FreehandLoginCopilot => "Sign in to FreeHand with GitHub Copilot.",
            QuickCommand::FreehandLoginVertex => {
                "Configure FreeHand with Google Cloud Vertex AI using gcloud application default credentials."
            }
            QuickCommand::FreehandStatus => "Show FreeHand sign-in and active provider status.",
            QuickCommand::FreehandDoctor => "Check FreeHand prerequisites and health.",
            QuickCommand::EvaPluginsList => "List connected Eva plugin accounts.",
            QuickCommand::EvaDoctor => "Check Eva's local setup and connected tools.",
            QuickCommand::OmpLoginCodex => "Sign in to OMP using OpenAI Codex / ChatGPT OAuth.",
            QuickCommand::OmpLoginAnthropic => "Sign in to OMP using Anthropic OAuth.",
            QuickCommand::OmpLoginGoogle => "Sign in to OMP using Google Gemini CLI OAuth.",
            QuickCommand::OmpLoginCopilot => "Sign in to OMP using GitHub Copilot device/OAuth.",
            QuickCommand::CodexLogin => "Sign in to Codex with its own login command.",
            QuickCommand::ClaudeLogin => "Sign in to Claude Code with its own login command.",
            QuickCommand::AgyLogin => "Sign in to Antigravity. It shows a link and asks for the code.",
            _ => "",
        }
    }

    /// Safe human-readable preview of the command that will be executed.
    pub fn command_preview(self) -> &'static str {
        if let Some(agent) = self.agent() {
            return agent.preview;
        }
        match self {
            QuickCommand::Shell => "<shell>",
            QuickCommand::FreehandLoginChatgpt => "freehand login --no-browser",
            QuickCommand::FreehandLoginAnthropic => "freehand login anthropic",
            QuickCommand::FreehandLoginOpenai => "freehand login openai",
            QuickCommand::FreehandLoginCopilot => "freehand login copilot",
            QuickCommand::FreehandLoginVertex => "freehand login vertex --default",
            QuickCommand::FreehandStatus => "freehand status",
            QuickCommand::FreehandDoctor => "freehand doctor",
            QuickCommand::EvaPluginsList => "eva plugins list",
            QuickCommand::EvaDoctor => "eva doctor",
            QuickCommand::OmpLoginCodex => "omp login openai-codex",
            QuickCommand::OmpLoginAnthropic => "omp login anthropic",
            QuickCommand::OmpLoginGoogle => "omp login google-gemini-cli",
            QuickCommand::OmpLoginCopilot => "omp login github-copilot",
            QuickCommand::CodexLogin => "codex login",
            QuickCommand::ClaudeLogin => "claude auth login",
            QuickCommand::AgyLogin => "agy login --no-browser",
            _ => "",
        }
    }

    /// Toolbar metadata for this preset.
    pub fn info(self) -> QuickCommandInfo {
        QuickCommandInfo {
            id: self.id(),
            label: self.label(),
            description: self.description(),
            command_preview: self.command_preview(),
        }
    }

    /// Toolbar metadata for every preset.
    pub fn all_infos() -> Vec<QuickCommandInfo> {
        Self::ALL.iter().copied().map(Self::info).collect()
    }

    /// Resolve the exact `(program, args)` tuple to spawn for this preset.
    pub fn resolve_command(self, shell: &str) -> (String, Vec<String>) {
        self.resolve_command_with_probe(shell, &OsEnvProbe)
    }

    /// Resolve `(program, args)` using a custom [`EnvProbe`] for deterministic testing.
    pub fn resolve_command_with_probe(
        self,
        shell: &str,
        probe: &dyn EnvProbe,
    ) -> (String, Vec<String>) {
        if let Some(agent) = self.agent() {
            return (resolve_helper_binary(agent.program, probe), agent.args.iter().map(|arg| arg.to_string()).collect());
        }
        match self {
            QuickCommand::Shell => (shell.to_string(), Vec::new()),
            QuickCommand::FreehandLoginChatgpt => (
                resolve_helper_binary("freehand", probe),
                vec!["login".into(), "--no-browser".into()],
            ),
            QuickCommand::FreehandLoginAnthropic => (
                resolve_helper_binary("freehand", probe),
                vec!["login".into(), "anthropic".into()],
            ),
            QuickCommand::FreehandLoginOpenai => (
                resolve_helper_binary("freehand", probe),
                vec!["login".into(), "openai".into()],
            ),
            QuickCommand::FreehandLoginCopilot => (
                resolve_helper_binary("freehand", probe),
                vec!["login".into(), "copilot".into()],
            ),
            QuickCommand::FreehandLoginVertex => (
                resolve_helper_binary("freehand", probe),
                vec!["login".into(), "vertex".into(), "--default".into()],
            ),
            QuickCommand::FreehandStatus => (
                resolve_helper_binary("freehand", probe),
                vec!["status".into()],
            ),
            QuickCommand::FreehandDoctor => (
                resolve_helper_binary("freehand", probe),
                vec!["doctor".into()],
            ),
            QuickCommand::EvaPluginsList => (
                resolve_helper_binary("eva", probe),
                vec!["plugins".into(), "list".into()],
            ),
            QuickCommand::EvaDoctor => (resolve_helper_binary("eva", probe), vec!["doctor".into()]),
            QuickCommand::OmpLoginCodex => (
                resolve_helper_binary("omp", probe),
                vec!["login".into(), "openai-codex".into()],
            ),
            QuickCommand::OmpLoginAnthropic => (
                resolve_helper_binary("omp", probe),
                vec!["login".into(), "anthropic".into()],
            ),
            QuickCommand::OmpLoginGoogle => (
                resolve_helper_binary("omp", probe),
                vec!["login".into(), "google-gemini-cli".into()],
            ),
            QuickCommand::OmpLoginCopilot => (
                resolve_helper_binary("omp", probe),
                vec!["login".into(), "github-copilot".into()],
            ),
            QuickCommand::CodexLogin => (resolve_helper_binary("codex", probe), vec!["login".into()]),
            QuickCommand::ClaudeLogin => (
                resolve_helper_binary("claude", probe),
                vec!["auth".into(), "login".into()],
            ),
            QuickCommand::AgyLogin => (
                resolve_helper_binary("agy", probe),
                vec!["login".into(), "--no-browser".into()],
            ),
            _ => (shell.to_string(), Vec::new()),
        }
    }
}

fn resolve_helper_binary(name: &str, probe: &dyn EnvProbe) -> String {
    if let Some(found) = probe.find_in_path(name) {
        return found.to_string_lossy().into_owned();
    }
    let exe_name = format!("{name}{}", env::consts::EXE_SUFFIX);
    if name == "eva" {
        if let Some(dir) = probe.current_exe_dir() {
            let sibling = dir.join(&exe_name);
            if probe.is_executable_file(&sibling) {
                return sibling.to_string_lossy().into_owned();
            }
        }
    }
    if let Some(home) = probe.home_dir() {
        let candidates = if name == "freehand" {
            vec![home.join(".local/bin").join(&exe_name)]
        } else {
            vec![
                home.join(".cargo/bin").join(&exe_name),
                home.join(".local/bin").join(&exe_name),
            ]
        };
        for candidate in candidates {
            if probe.is_executable_file(&candidate) {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    name.to_string()
}

/// Host environment probe trait so shell and path resolution can be tested deterministically
/// without mutating process environment variables or touching the OS.
pub trait EnvProbe: Send + Sync {
    fn env_var(&self, name: &str) -> Option<String>;
    fn is_executable_file(&self, path: &Path) -> bool;
    fn find_in_path(&self, binary: &str) -> Option<PathBuf>;
    fn home_dir(&self) -> Option<PathBuf>;
    fn current_dir(&self) -> Option<PathBuf>;
    fn current_exe_dir(&self) -> Option<PathBuf>;
}

/// Real host [`EnvProbe`] backed by `std::env` and `std::fs`.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsEnvProbe;

impl EnvProbe for OsEnvProbe {
    fn env_var(&self, name: &str) -> Option<String> {
        env::var(name).ok().filter(|v| !v.trim().is_empty())
    }

    fn is_executable_file(&self, path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.is_file() && (meta.permissions().mode() & 0o111) != 0
        }
        #[cfg(not(unix))]
        {
            meta.is_file()
        }
    }

    fn find_in_path(&self, binary: &str) -> Option<PathBuf> {
        let path_var = env::var_os("PATH")?;
        let has_ext = Path::new(binary).extension().is_some();
        for dir in env::split_paths(&path_var) {
            let direct = dir.join(binary);
            if self.is_executable_file(&direct) {
                return Some(direct);
            }
            #[cfg(windows)]
            if !has_ext {
                for ext in [".exe", ".cmd", ".bat", ".com"] {
                    let with_ext = dir.join(format!("{binary}{ext}"));
                    if self.is_executable_file(&with_ext) {
                        return Some(with_ext);
                    }
                }
            }
        }
        let _ = has_ext;
        None
    }

    fn home_dir(&self) -> Option<PathBuf> {
        env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    fn current_dir(&self) -> Option<PathBuf> {
        env::current_dir().ok()
    }

    fn current_exe_dir(&self) -> Option<PathBuf> {
        env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
    }
}

/// Validate a shell binary name or path, rejecting control characters and shell metacharacters.
pub fn validate_shell_name(raw: &str) -> Result<String, TerminalError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(TerminalError::InvalidShell("shell name is empty.".into()));
    }
    if trimmed.starts_with('-') {
        return Err(TerminalError::InvalidShell(
            "shell name cannot start with `-`.".into(),
        ));
    }
    if trimmed.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                ';' | '|' | '&' | '`' | '$' | '<' | '>' | '(' | ')' | '\n' | '\r'
            )
    }) {
        return Err(TerminalError::InvalidShell(
            "shell contains disallowed control or shell characters.".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Resolve the interactive shell for this host.
///
/// Precedence:
/// 1. Explicit `request_shell` override (if provided)
/// 2. Configured `config_shell` (if provided)
/// 3. Unix: `$SHELL` -> `/bin/bash` -> `/bin/sh`
/// 4. Windows: `pwsh` -> `powershell.exe` -> `cmd.exe`
pub fn resolve_shell(
    request_shell: Option<&str>,
    config_shell: Option<&str>,
) -> Result<String, TerminalError> {
    resolve_shell_with_probe(request_shell, config_shell, &OsEnvProbe, cfg!(windows))
}

/// Platform-parameterized shell resolver for deterministic unit tests across Unix and Windows.
pub fn resolve_shell_with_probe(
    request_shell: Option<&str>,
    config_shell: Option<&str>,
    probe: &dyn EnvProbe,
    is_windows: bool,
) -> Result<String, TerminalError> {
    if let Some(shell) = request_shell {
        return validate_shell_name(shell);
    }
    if let Some(shell) = config_shell {
        return validate_shell_name(shell);
    }

    if is_windows {
        for candidate in ["pwsh.exe", "pwsh", "powershell.exe"] {
            if let Some(found) = probe.find_in_path(candidate) {
                return Ok(found.to_string_lossy().into_owned());
            }
        }
        return Ok("cmd.exe".to_string());
    }

    if let Some(env_shell) = probe.env_var("SHELL") {
        if let Ok(valid) = validate_shell_name(&env_shell) {
            let p = Path::new(&valid);
            if probe.is_executable_file(p) || probe.find_in_path(&valid).is_some() {
                return Ok(valid);
            }
        }
    }
    if probe.is_executable_file(Path::new("/bin/bash")) {
        return Ok("/bin/bash".to_string());
    }
    Ok("/bin/sh".to_string())
}

/// Strip Windows verbatim drive prefix (`\\?\C:\...` -> `C:\...`) so `cmd.exe` and other Windows
/// programs accept the resolved working directory cleanly.
fn strip_verbatim_drive_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(raw) = path.to_str() {
            if let Some(rest) = raw.strip_prefix(r"\\?\") {
                let bytes = rest.as_bytes();
                if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
                    return PathBuf::from(rest);
                }
            }
        }
    }
    path
}

/// Lexically normalize `.` and `..` components without touching the filesystem.
fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut has_root = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => {
                has_root = true;
                out.push(comp.as_os_str());
            }
            Component::CurDir => {}
            Component::ParentDir => {
                let can_pop = matches!(out.components().next_back(), Some(Component::Normal(_)));
                if can_pop {
                    out.pop();
                } else if !has_root {
                    out.push(comp.as_os_str());
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

fn contains_parent_dir(path: &Path) -> bool {
    path.components().any(|c| matches!(c, Component::ParentDir))
}

fn validate_path_chars(path: &Path) -> Result<(), TerminalError> {
    let raw = path.to_string_lossy();
    if raw.trim().is_empty() {
        return Err(TerminalError::InvalidCwd(
            "working directory path is empty.".into(),
        ));
    }
    if raw.chars().any(|c| c.is_control()) {
        return Err(TerminalError::InvalidCwd(
            "working directory contains control characters.".into(),
        ));
    }
    Ok(())
}

/// Canonicalize the longest existing ancestor of `path` and re-append any non-existing trailing
/// components. This ensures paths using OS aliases (macOS `/var` -> `/private/var`, Windows 8.3
/// short names like `RUNNER~1` -> `runneradmin`, or symlinked `/tmp`) compare accurately against
/// canonicalized `allowed_cwd_roots` even when the final leaf does not exist.
fn canonicalize_best_effort(path: &Path) -> PathBuf {
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path;
    loop {
        if let Ok(canon) = fs::canonicalize(cur) {
            let mut out = strip_verbatim_drive_prefix(canon);
            for part in tail.into_iter().rev() {
                out.push(part);
            }
            return normalize_lexical(&out);
        }
        let Some(name) = cur.file_name() else {
            return normalize_lexical(&strip_verbatim_drive_prefix(path.to_path_buf()));
        };
        tail.push(name.to_os_string());
        let Some(parent) = cur.parent() else {
            return normalize_lexical(&strip_verbatim_drive_prefix(path.to_path_buf()));
        };
        if parent == cur {
            return normalize_lexical(&strip_verbatim_drive_prefix(path.to_path_buf()));
        }
        cur = parent;
    }
}

/// Resolve and sanitize a session's working directory against `config.default_cwd` and
/// `config.allowed_cwd_roots`.
///
/// Guarantees:
/// - Control characters and empty paths are rejected.
/// - When `allowed_cwd_roots` is non-empty, both lexical `..` escapes and symlink escapes outside
///   the canonicalized roots are rejected with [`TerminalError::CwdNotAllowed`].
/// - When `allowed_cwd_roots` is empty, caller-supplied `..` parent traversal segments are
///   rejected with [`TerminalError::CwdNotAllowed`].
/// - The returned path is an existing canonical directory (with Windows `\\?\` drive prefix
///   stripped for shell compatibility).
pub fn resolve_cwd(
    request_cwd: Option<&Path>,
    config: &TerminalConfig,
) -> Result<PathBuf, TerminalError> {
    resolve_cwd_with_probe(request_cwd, config, &OsEnvProbe)
}

/// Working-directory resolver parameterized by [`EnvProbe`] for deterministic testing.
pub fn resolve_cwd_with_probe(
    request_cwd: Option<&Path>,
    config: &TerminalConfig,
    probe: &dyn EnvProbe,
) -> Result<PathBuf, TerminalError> {
    if let Some(req) = request_cwd {
        validate_path_chars(req)?;
    }

    if !config.allowed_cwd_roots.is_empty() {
        let mut canon_roots = Vec::new();
        let mut clean_roots = Vec::new();
        for root in &config.allowed_cwd_roots {
            if let Ok(canon) = fs::canonicalize(root) {
                if canon.is_dir() {
                    clean_roots.push(normalize_lexical(&strip_verbatim_drive_prefix(canon.clone())));
                    canon_roots.push(canon);
                }
            }
        }
        if canon_roots.is_empty() {
            return Err(TerminalError::CwdNotAllowed(
                "none of the configured allowed_cwd_roots exist as directories.".into(),
            ));
        }

        let candidate = if let Some(req) = request_cwd {
            if req.is_absolute() {
                req.to_path_buf()
            } else {
                let base = config
                    .default_cwd
                    .as_deref()
                    .filter(|p| p.is_absolute())
                    .unwrap_or_else(|| clean_roots[0].as_path());
                base.join(req)
            }
        } else if let Some(default_cwd) = &config.default_cwd {
            default_cwd.clone()
        } else {
            clean_roots[0].clone()
        };

        // Check lexical containment first (resolving OS path aliases like macOS `/var` ->
        // `/private/var` and Windows 8.3 short paths on the nearest existing ancestor) so
        // `root/sub/../../nonexistent` is explicitly rejected as `CwdNotAllowed` rather than
        // merely "not found".
        let lexical = normalize_lexical(&strip_verbatim_drive_prefix(candidate.clone()));
        let resolved_lex = canonicalize_best_effort(&lexical);
        let lex_inside = clean_roots
            .iter()
            .any(|root| resolved_lex.starts_with(root));
        if !lex_inside {
            return Err(TerminalError::CwdNotAllowed(format!(
                "`{}` is outside the configured allowed roots.",
                candidate.display()
            )));
        }

        let canon = fs::canonicalize(&candidate).map_err(|e| {
            TerminalError::InvalidCwd(format!(
                "could not open `{}`: {e}",
                candidate.display()
            ))
        })?;
        if !canon.is_dir() {
            return Err(TerminalError::InvalidCwd(format!(
                "`{}` is not a directory.",
                candidate.display()
            )));
        }
        let canon_inside = canon_roots.iter().any(|root| canon.starts_with(root));
        if !canon_inside {
            return Err(TerminalError::CwdNotAllowed(format!(
                "`{}` resolves outside the configured allowed roots.",
                candidate.display()
            )));
        }
        return Ok(strip_verbatim_drive_prefix(canon));
    }

    // No explicit root allowlist configured: still reject `..` traversal segments supplied by
    // callers so relative path escapes cannot sneak through.
    if let Some(req) = request_cwd {
        if contains_parent_dir(req) {
            return Err(TerminalError::CwdNotAllowed(
                "parent directory segments (`..`) are not allowed in terminal working directories."
                    .into(),
            ));
        }
    }

    let candidate = if let Some(req) = request_cwd {
        req.to_path_buf()
    } else if let Some(default_cwd) = &config.default_cwd {
        default_cwd.clone()
    } else if let Some(home) = probe.home_dir().filter(|p| p.is_dir()) {
        home
    } else if let Some(curr) = probe.current_dir() {
        curr
    } else {
        return Err(TerminalError::InvalidCwd(
            "could not determine a default working directory.".into(),
        ));
    };

    let canon = fs::canonicalize(&candidate).map_err(|e| {
        TerminalError::InvalidCwd(format!("could not open `{}`: {e}", candidate.display()))
    })?;
    if !canon.is_dir() {
        return Err(TerminalError::InvalidCwd(format!(
            "`{}` is not a directory.",
            candidate.display()
        )));
    }
    Ok(strip_verbatim_drive_prefix(canon))
}

/// Environment variable keys that callers may never inject into a terminal session.
const BLOCKED_ENV_KEYS: &[&str] = &[
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "LD_AUDIT",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "DYLD_FRAMEWORK_PATH",
    "BASH_ENV",
    "ENV",
    "IFS",
    "PROMPT_COMMAND",
    "ZDOTDIR",
    "SHELLOPTS",
    "PS4",
];

/// Validate caller-provided extra environment variables.
pub fn sanitize_env(
    env: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, TerminalError> {
    let mut clean = BTreeMap::new();
    for (key, value) in env {
        let trimmed = key.trim();
        if trimmed.is_empty()
            || trimmed.contains('=')
            || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(TerminalError::InvalidEnvironment(format!(
                "invalid environment variable name `{key}`."
            )));
        }
        if BLOCKED_ENV_KEYS
            .iter()
            .any(|blocked| blocked.eq_ignore_ascii_case(trimmed))
        {
            return Err(TerminalError::InvalidEnvironment(format!(
                "environment variable `{trimmed}` is not allowed."
            )));
        }
        if value.contains('\0') {
            return Err(TerminalError::InvalidEnvironment(format!(
                "environment variable `{trimmed}` contains a NUL byte."
            )));
        }
        clean.insert(trimmed.to_string(), value.clone());
    }
    Ok(clean)
}

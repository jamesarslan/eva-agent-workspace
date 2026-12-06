//! Manage model lanes (`[[lanes]]`) in `eva.toml`
//! (`eva lanes [list|add|remove|on|off|move]`, which change the file and need a restart), and the
//! order the running Eva uses (`eva lanes order|use|skip|unskip`, which take effect at once and are
//! shared with `wb order` through `eva-control`).

use std::env;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use clap::Subcommand;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use eva_plugins::{Vault, VaultError, VAULT_SERVICE};
use eva_setup::{autostart_status_for, AutostartStatus, RealHost, SetupHost, CONFIG_FILE_NAME};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};

use crate::setup_cmd::daemon_data_dir;
use crate::{confirm_yes_no, emit_error, out_line, print_json, Style};

/// Timeout for the pre-save lane connectivity check.
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);

/// Maximum number of offered models listed in plain-text error output.
const MAX_OFFERED_DISPLAY: usize = 20;

/// Known hosted OpenAI-compatible services whose base URLs are defined in this repository.
const KNOWN_SERVICES: &[(&str, &str)] = &[("openrouter", "https://openrouter.ai/api/v1")];

/// Single plain sentence shown when `--key-from-vault` is used on a machine without a usable vault.
const NO_VAULT_MESSAGE: &str =
    "This computer has no usable credential vault, so nothing was stored; use --key-env VAR instead.";

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Subcommand)]
pub(crate) enum LanesAction {
    /// List configured model lanes in order.
    List {
        /// Probe each enabled OpenAI-style lane and show whether it answers.
        #[arg(long)]
        check: bool,
    },

    /// Add an OpenAI-compatible model lane.
    Add {
        /// Short name (id) for this lane.
        name: String,

        /// Base URL for an OpenAI-compatible service (for example: https://api.example.com/v1).
        #[arg(long, value_name = "ADDRESS", conflicts_with = "service")]
        url: Option<String>,

        /// Short name of a known service (for example: openrouter).
        #[arg(long, value_name = "NAME", conflicts_with = "url")]
        service: Option<String>,

        /// Model identifier to request from this service.
        #[arg(long, value_name = "MODEL")]
        model: String,

        /// Environment variable that holds the API key (only the variable name is saved).
        #[arg(long = "key-env", value_name = "VAR", conflicts_with = "key_from_vault")]
        key_env: Option<String>,

        /// Store the API key in the system credential vault instead of an environment variable.
        #[arg(long = "key-from-vault", conflicts_with = "key_env")]
        key_from_vault: bool,

        /// Skip the live check against the service before saving.
        #[arg(long = "no-check")]
        no_check: bool,

        /// Save the lane even if the live check fails.
        #[arg(long = "save-anyway")]
        save_anyway: bool,
    },

    /// Remove a lane from eva.toml (and delete its vault key if any).
    Remove {
        /// Lane name (id) to remove.
        name: String,

        /// Remove without asking for confirmation.
        #[arg(long)]
        yes: bool,
    },

    /// Enable a lane.
    On {
        /// Lane name (id) to enable.
        name: String,
    },

    /// Disable a lane without removing it.
    Off {
        /// Lane name (id) to disable.
        name: String,
    },

    /// Show the order the running Eva uses now and what answers first, or set it (no restart).
    Order(eva_control::OrderArgs),

    /// This model answers first from now on (no restart).
    Use {
        /// Model name (id), as `eva lanes order` shows it.
        name: String,
    },

    /// Leave this model out for now (no restart; `eva lanes unskip` brings it back).
    Skip {
        /// Model name (id), as `eva lanes order` shows it.
        name: String,
    },

    /// Bring a model you left out back (no restart).
    Unskip {
        /// Model name (id), as `eva lanes order` shows it.
        name: String,
    },

    /// Move a lane earlier or later in the fallback order in eva.toml (takes effect after a restart).
    Move {
        /// Lane name (id) to move.
        name: String,

        /// Move this lane to the front of the list.
        #[arg(long, conflicts_with = "after")]
        first: bool,

        /// Place this lane immediately after another lane.
        #[arg(long, value_name = "OTHER", conflicts_with = "first")]
        after: Option<String>,
    },
}

/// Where a lane's API key comes from (never holds a secret value).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum KeySourceInfo {
    None,
    Env { var: String },
    Vault { key: String },
    Both { var: String, key: String },
    Inline,
}

impl KeySourceInfo {
    fn display_text(&self) -> String {
        match self {
            KeySourceInfo::None => "none".to_string(),
            KeySourceInfo::Env { var } => format!("env {var}"),
            KeySourceInfo::Vault { key } => format!("vault {key}"),
            KeySourceInfo::Both { var, key } => format!("env {var} and vault {key}"),
            KeySourceInfo::Inline => "inline (in eva.toml)".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct LaneView {
    pub(crate) name: String,
    pub(crate) kind: String,
    pub(crate) target: String,
    pub(crate) model: String,
    pub(crate) enabled: bool,
    pub(crate) key_source: KeySourceInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) vault_present: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) not_ready: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) check: Option<CheckJsonOutput>,
}

impl LaneView {
    fn display_key_text(&self) -> String {
        match (&self.key_source, self.vault_present) {
            (KeySourceInfo::Vault { key }, Some(true)) => format!("vault {key} (present)"),
            (KeySourceInfo::Vault { key }, Some(false)) => format!("vault {key} (missing)"),
            (KeySourceInfo::Vault { key }, None) => format!("vault {key} (vault unavailable)"),
            _ => self.key_source.display_text(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct LanesConfigFile {
    #[serde(default)]
    lanes: Vec<RawLaneEntry>,
}

#[derive(Debug, Deserialize)]
struct RawLaneEntry {
    #[serde(default)]
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    kind: String,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    project_id: String,
    #[serde(default)]
    bin: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    api_key: String,
    #[serde(default)]
    api_key_env: String,
    #[serde(default)]
    vault_key: String,
    #[serde(default)]
    api_key_vault: String,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CheckOutcome {
    Works,
    KeyRefused {
        env_unset: Option<String>,
        no_key_sent: bool,
    },
    NoAnswer,
    ModelNotOffered { offered: Vec<String> },
}

impl CheckOutcome {
    fn passed(&self) -> bool {
        matches!(self, CheckOutcome::Works)
    }

    fn status_code(&self) -> &'static str {
        match self {
            CheckOutcome::Works => "works",
            CheckOutcome::KeyRefused { .. } => "key_refused",
            CheckOutcome::NoAnswer => "no_answer",
            CheckOutcome::ModelNotOffered { .. } => "model_not_offered",
        }
    }

    fn plain_message(&self, model: &str) -> String {
        match self {
            CheckOutcome::Works => {
                format!("Check passed: the service answered and offers model '{model}'.")
            }
            CheckOutcome::KeyRefused {
                env_unset: Some(var),
                ..
            } => format!(
                "Check failed: the key was refused by the service (environment variable '{var}' is not set in this shell)."
            ),
            CheckOutcome::KeyRefused {
                env_unset: None,
                no_key_sent: true,
            } => crate::serve_cmd::SERVER_KEY_REQUIRED_MSG.to_string(),
            CheckOutcome::KeyRefused {
                env_unset: None,
                no_key_sent: false,
            } => "Check failed: the key was refused by the service.".to_string(),
            CheckOutcome::NoAnswer => {
                "Check failed: the address did not answer within 15 seconds.".to_string()
            }
            CheckOutcome::ModelNotOffered { offered } => {
                if offered.is_empty() {
                    format!("Check failed: model '{model}' is not offered by this service.")
                } else {
                    let shown: Vec<&str> = offered
                        .iter()
                        .take(MAX_OFFERED_DISPLAY)
                        .map(String::as_str)
                        .collect();
                    let extra = offered.len().saturating_sub(shown.len());
                    if extra > 0 {
                        format!(
                            "Check failed: model '{model}' is not offered by this service. Offered models: {}, and {extra} more.",
                            shown.join(", ")
                        )
                    } else {
                        format!(
                            "Check failed: model '{model}' is not offered by this service. Offered models: {}.",
                            shown.join(", ")
                        )
                    }
                }
            }
        }
    }
}

#[derive(Serialize)]
struct LanesListOutput {
    config_path: String,
    lanes: Vec<LaneView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct CheckJsonOutput {
    status: &'static str,
    message: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    offered_models: Vec<String>,
}

#[derive(Serialize)]
struct LaneAddOutput {
    config_path: String,
    saved: bool,
    lane: LaneView,
    #[serde(skip_serializing_if = "Option::is_none")]
    check: Option<CheckJsonOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart_hint: Option<String>,
}

#[derive(Serialize)]
struct LaneRemoveOutput {
    config_path: String,
    name: String,
    removed: bool,
    vault_key_removed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart_hint: Option<String>,
}

#[derive(Serialize)]
struct LaneToggleOutput {
    config_path: String,
    name: String,
    enabled: bool,
    restart_hint: String,
}

#[derive(Serialize)]
struct LaneMoveOutput {
    config_path: String,
    name: String,
    order: Vec<String>,
    restart_hint: String,
}

pub(crate) fn run_lanes(
    action: Option<LanesAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let host = RealHost::new();
    let data_dir = daemon_data_dir(&host.home_dir());
    let config_path = data_dir.join(CONFIG_FILE_NAME);
    let vault = crate::serve_cmd::CliVault::open(&data_dir);

    match action.unwrap_or(LanesAction::List { check: false }) {
        LanesAction::List { check } => run_list(&config_path, &vault, check, json, style),
        LanesAction::Add {
            name,
            url,
            service,
            model,
            key_env,
            key_from_vault,
            no_check,
            save_anyway,
        } => {
            let stdin = io::stdin();
            let is_tty = stdin.is_terminal();
            let mut reader = stdin.lock();
            run_add(
                &host,
                &data_dir,
                &config_path,
                &vault,
                is_tty,
                &mut reader,
                AddRequest {
                    name,
                    url,
                    service,
                    model,
                    key_env,
                    key_from_vault,
                    no_check,
                    save_anyway,
                },
                json,
                style,
            )
        }
        LanesAction::Remove { name, yes } => {
            let stdin = io::stdin();
            let is_tty = stdin.is_terminal();
            let mut reader = stdin.lock();
            run_remove(
                &host,
                &data_dir,
                &config_path,
                &vault,
                &name,
                yes,
                is_tty,
                &mut reader,
                json,
                style,
            )
        }
        LanesAction::On { name } => {
            run_toggle(&host, &data_dir, &config_path, &name, true, json, style)
        }
        LanesAction::Off { name } => {
            run_toggle(&host, &data_dir, &config_path, &name, false, json, style)
        }
        LanesAction::Move { name, first, after } => run_move(
            &host,
            &data_dir,
            &config_path,
            &name,
            first,
            after.as_deref(),
            json,
            style,
        ),
        // The running Eva's order: nothing in eva.toml changes, no restart.
        LanesAction::Order(args) => {
            crate::route_cmd::run_order(eva_control::OrderCommand::from_args(args), json)
        }
        LanesAction::Use { name } => {
            crate::route_cmd::run_order(eva_control::OrderCommand::Use(name), json)
        }
        LanesAction::Skip { name } => {
            crate::route_cmd::run_order(eva_control::OrderCommand::Skip(name), json)
        }
        LanesAction::Unskip { name } => {
            crate::route_cmd::run_order(eva_control::OrderCommand::Unskip(name), json)
        }
    }
}

struct AddRequest {
    name: String,
    url: Option<String>,
    service: Option<String>,
    model: String,
    key_env: Option<String>,
    key_from_vault: bool,
    no_check: bool,
    save_anyway: bool,
}

fn daemon_restart_hint(host: &dyn SetupHost, data_dir: &Path) -> String {
    match autostart_status_for(host, data_dir) {
        AutostartStatus::Owned { .. } => {
            "The daemon reads its settings when it starts. Restart it with `eva service restart`."
                .to_string()
        }
        AutostartStatus::OtherCopy { .. } | AutostartStatus::NotRegistered => {
            "The daemon reads its settings when it starts. Restart it with `eva service restart` (or restart `eva-d` if you run it directly)."
                .to_string()
        }
    }
}

fn resolve_known_service(name: &str) -> Option<&'static str> {
    let needle = name.trim().to_ascii_lowercase();
    KNOWN_SERVICES
        .iter()
        .find(|(service, _)| *service == needle)
        .map(|(_, url)| *url)
}

fn known_service_names() -> String {
    KNOWN_SERVICES
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>()
        .join(", ")
}

fn validate_lane_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Lane name cannot be empty.".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(
            "Lane name must be a single word with no spaces or control characters.".to_string(),
        );
    }
    Ok(trimmed.to_string())
}

fn validate_model_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Model name cannot be empty.".to_string());
    }
    if trimmed.chars().any(char::is_control) {
        return Err("Model name must be a single line of text.".to_string());
    }
    Ok(trimmed.to_string())
}

fn validate_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("Service address cannot be empty.".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Service address must not contain spaces or control characters.".to_string());
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(
            "Service address must start with http:// or https:// (for example: https://api.example.com/v1)."
                .to_string(),
        );
    }
    Ok(trimmed.to_string())
}

fn validate_env_var_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Environment variable name cannot be empty.".to_string());
    }
    let mut chars = trimmed.chars();
    let first = chars.next().unwrap();
    if !(first.is_ascii_alphabetic() || first == '_')
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(format!(
            "Invalid environment variable name '{trimmed}'. Use letters, digits, and underscores, starting with a letter or underscore (for example: OPENAI_API_KEY)."
        ));
    }
    Ok(trimmed.to_string())
}

fn lane_vault_account(lane_name: &str) -> String {
    format!("lane:{lane_name}")
}

struct RawModeGuard;

impl RawModeGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
    }
}

fn read_secret_tty(prompt: &str) -> Result<String, String> {
    let mut err = io::stderr();
    write!(err, "{prompt}").map_err(|e| format!("Could not write prompt: {e}"))?;
    err.flush()
        .map_err(|e| format!("Could not flush prompt: {e}"))?;

    let _guard = RawModeGuard::enter()
        .map_err(|e| format!("Could not turn off terminal echo: {e}"))?;

    let mut value = String::new();
    loop {
        let ev = event::read().map_err(|e| format!("Could not read secret from terminal: {e}"))?;
        if let Event::Key(key) = ev {
            if key.kind == KeyEventKind::Release {
                continue;
            }
            match key.code {
                KeyCode::Enter => {
                    drop(_guard);
                    let _ = writeln!(io::stderr());
                    return Ok(value);
                }
                KeyCode::Backspace => {
                    value.pop();
                }
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    drop(_guard);
                    let _ = writeln!(io::stderr());
                    return Err("Cancelled.".to_string());
                }
                KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    drop(_guard);
                    let _ = writeln!(io::stderr());
                    return Ok(value);
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    value.push(c);
                }
                _ => {}
            }
        }
    }
}

fn read_secret_value<R: BufRead>(
    prompt: &str,
    is_tty: bool,
    reader: &mut R,
) -> Result<String, String> {
    let raw = if is_tty {
        read_secret_tty(prompt)?
    } else {
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("Could not read API key from input: {e}"))?;
        if n == 0 {
            return Err("No API key was provided.".to_string());
        }
        line
    };
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        return Err("API key cannot be empty.".to_string());
    }
    Ok(trimmed)
}

fn key_source_from_raw(entry: &RawLaneEntry) -> KeySourceInfo {
    let env_name = entry.api_key_env.trim();
    let vault_name = if !entry.api_key_vault.trim().is_empty() {
        entry.api_key_vault.trim()
    } else {
        entry.vault_key.trim()
    };
    if !env_name.is_empty() && !vault_name.is_empty() {
        return KeySourceInfo::Both {
            var: env_name.to_string(),
            key: vault_name.to_string(),
        };
    }
    if !env_name.is_empty() {
        return KeySourceInfo::Env {
            var: env_name.to_string(),
        };
    }
    if !vault_name.is_empty() {
        return KeySourceInfo::Vault {
            key: vault_name.to_string(),
        };
    }
    let raw_key = entry.api_key.trim();
    if let Some(var) = raw_key.strip_prefix("env:").map(str::trim) {
        if !var.is_empty() {
            return KeySourceInfo::Env {
                var: var.to_string(),
            };
        }
    }
    if let Some(key) = raw_key.strip_prefix("vault:").map(str::trim) {
        if !key.is_empty() {
            return KeySourceInfo::Vault {
                key: key.to_string(),
            };
        }
    }
    if !raw_key.is_empty() {
        return KeySourceInfo::Inline;
    }
    KeySourceInfo::None
}

fn lane_target(entry: &RawLaneEntry) -> String {
    match entry.kind.trim().to_ascii_lowercase().as_str() {
        "vertex" => entry.project_id.trim().to_string(),
        "cli" => entry.bin.trim().to_string(),
        _ => {
            if !entry.base_url.trim().is_empty() {
                entry.base_url.trim().to_string()
            } else if !entry.project_id.trim().is_empty() {
                entry.project_id.trim().to_string()
            } else {
                entry.bin.trim().to_string()
            }
        }
    }
}

pub(crate) fn read_lanes(config_path: &Path) -> Result<Vec<LaneView>, String> {
    if !config_path.is_file() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(config_path)
        .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?;
    let parsed: LanesConfigFile = toml::from_str(&raw)
        .map_err(|e| crate::settings_cmd::format_toml_parse_error(config_path, &raw, &e))?;
    Ok(parsed
        .lanes
        .iter()
        .enumerate()
        .map(|(idx, entry)| {
            let name = if !entry.id.trim().is_empty() {
                entry.id.trim().to_string()
            } else if !entry.label.trim().is_empty() {
                entry.label.trim().to_string()
            } else {
                format!("lane-{}", idx + 1)
            };
            let kind = if entry.kind.trim().is_empty() {
                "unknown".to_string()
            } else {
                entry.kind.trim().to_string()
            };
            LaneView {
                name,
                kind,
                target: lane_target(entry),
                model: entry.model.trim().to_string(),
                enabled: entry.enabled,
                key_source: key_source_from_raw(entry),
                vault_present: None,
                not_ready: None,
                check: None,
            }
        })
        .collect())
}

fn read_lanes_with_status<F>(
    config_path: &Path,
    mut lookup_env: F,
    vault: &dyn Vault,
) -> Result<Vec<LaneView>, String>
where
    F: FnMut(&str) -> Option<String>,
{
    let mut lanes = read_lanes(config_path)?;
    for lane in &mut lanes {
        match &lane.key_source {
            KeySourceInfo::Both { .. } => {
                lane.not_ready = Some(
                    "cannot use both api_key_env and api_key_vault on the same lane".to_string(),
                );
            }
            KeySourceInfo::Env { var } => {
                if lane.enabled {
                    let present = lookup_env(var)
                        .map(|v| !v.trim().is_empty())
                        .unwrap_or(false);
                    if !present {
                        lane.not_ready = Some(format!("the key variable {var} is not set"));
                    }
                }
            }
            KeySourceInfo::Vault { key } => match vault.has(VAULT_SERVICE, key) {
                Ok(true) => {
                    lane.vault_present = Some(true);
                }
                Ok(false) | Err(VaultError::NotFound) => {
                    lane.vault_present = Some(false);
                    if lane.enabled {
                        lane.not_ready = Some(format!("the vault key '{key}' is not set"));
                    }
                }
                Err(VaultError::Unavailable) => {
                    lane.vault_present = None;
                    if lane.enabled {
                        lane.not_ready = Some(
                            "the credential vault is not available on this computer".to_string(),
                        );
                    }
                }
                Err(VaultError::Backend(_)) => {
                    lane.vault_present = None;
                    if lane.enabled {
                        lane.not_ready = Some("the credential vault could not be opened".to_string());
                    }
                }
            },
            KeySourceInfo::None | KeySourceInfo::Inline => {}
        }
    }
    Ok(lanes)
}

fn run_list(
    config_path: &Path,
    vault: &dyn Vault,
    check: bool,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    run_list_with_check_io(
        config_path,
        |k| env::var(k).ok(),
        vault,
        check,
        json,
        style,
        &mut stdout,
        &mut stderr,
    )
}

#[allow(dead_code)]
fn run_list_with_io<F>(
    config_path: &Path,
    lookup_env: F,
    vault: &dyn Vault,
    json: bool,
    style: &Style,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode>
where
    F: FnMut(&str) -> Option<String>,
{
    run_list_with_check_io(config_path, lookup_env, vault, false, json, style, out, err)
}

#[allow(clippy::too_many_arguments)]
fn run_list_with_check_io<F>(
    config_path: &Path,
    mut lookup_env: F,
    vault: &dyn Vault,
    check: bool,
    json: bool,
    style: &Style,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode>
where
    F: FnMut(&str) -> Option<String>,
{
    let mut lanes = match read_lanes_with_status(config_path, &mut lookup_env, vault) {
        Ok(l) => l,
        Err(msg) => return write_error_to(out, err, &msg, json, 1),
    };

    if check {
        for lane in &mut lanes {
            let kind = lane.kind.trim().to_ascii_lowercase();
            if !lane.enabled || (kind != "openai" && kind != "local") || lane.target.is_empty() {
                continue;
            }
            let (api_key, env_var) = match &lane.key_source {
                KeySourceInfo::Env { var } => (
                    lookup_env(var).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                    Some(var.as_str()),
                ),
                KeySourceInfo::Vault { key } => (
                    vault
                        .get(VAULT_SERVICE, key)
                        .ok()
                        .flatten()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                    None,
                ),
                _ => (None, None),
            };
            let outcome = check_openai_lane(
                &lane.target,
                &lane.model,
                api_key.as_deref(),
                env_var,
                CHECK_TIMEOUT,
            );
            let offered_models = match &outcome {
                CheckOutcome::ModelNotOffered { offered } => offered.clone(),
                _ => Vec::new(),
            };
            lane.check = Some(CheckJsonOutput {
                status: outcome.status_code(),
                message: outcome.plain_message(&lane.model),
                offered_models,
            });
        }
    }

    if json {
        let payload = LanesListOutput {
            config_path: config_path.to_string_lossy().into_owned(),
            lanes,
        };
        let text = serde_json::to_string_pretty(&payload)
            .map_err(|e| io::Error::other(e.to_string()))?;
        writeln!(out, "{text}")?;
        return Ok(ExitCode::SUCCESS);
    }
    if lanes.is_empty() {
        writeln!(out, "No lanes configured in {}.", config_path.display())?;
        writeln!(
            out,
            "Add one with `eva lanes add NAME --url ADDRESS --model MODEL`."
        )?;
        return Ok(ExitCode::SUCCESS);
    }

    writeln!(out, "Lanes in {}:", config_path.display())?;
    for (idx, lane) in lanes.iter().enumerate() {
        let state = if lane.enabled {
            style.green("on")
        } else {
            style.yellow("off")
        };
        let target = if lane.target.is_empty() {
            "-"
        } else {
            lane.target.as_str()
        };
        let model = if lane.model.is_empty() {
            "-"
        } else {
            lane.model.as_str()
        };
        let not_ready_suffix = match &lane.not_ready {
            Some(reason) => format!("  [not ready: {reason}]"),
            None => String::new(),
        };
        writeln!(
            out,
            "  {}. {}  [{}]  {}  {}  model: {}  key: {}{}",
            idx + 1,
            lane.name,
            state,
            lane.kind,
            target,
            model,
            lane.display_key_text(),
            not_ready_suffix,
        )?;
        if let Some(check_info) = &lane.check {
            let rendered = if check_info.status == "works" {
                style.green(&check_info.message)
            } else {
                style.yellow(&check_info.message)
            };
            writeln!(out, "     {rendered}")?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn write_error_to(
    out: &mut dyn Write,
    err: &mut dyn Write,
    msg: &str,
    json: bool,
    code: u8,
) -> io::Result<ExitCode> {
    if json {
        let text = serde_json::to_string_pretty(&json!({ "error": msg }))
            .map_err(|e| io::Error::other(e.to_string()))?;
        writeln!(out, "{text}")?;
    } else {
        writeln!(err, "{msg}")?;
    }
    Ok(ExitCode::from(code))
}

fn check_openai_lane(
    base_url: &str,
    model: &str,
    api_key: Option<&str>,
    env_var_name: Option<&str>,
    timeout: Duration,
) -> CheckOutcome {
    let start = Instant::now();
    let trimmed = base_url.trim_end_matches('/');
    let env_unset = match (env_var_name, api_key) {
        (Some(var), None) => Some(var.to_string()),
        _ => None,
    };

    let models_url = format!("{trimmed}/models");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout_write(timeout)
        .build();

    let mut req = agent.get(&models_url);
    if let Some(key) = api_key {
        req = req.set("Authorization", &format!("Bearer {key}"));
    }

    match req.call() {
        Ok(resp) => {
            if let Ok(body) = resp.into_json::<Value>() {
                if let Some(offered) = parse_models_list(&body) {
                    if offered.iter().any(|m| m == model) {
                        return CheckOutcome::Works;
                    }
                    if !offered.is_empty() {
                        return CheckOutcome::ModelNotOffered { offered };
                    }
                }
            }
            // `/models` answered 200 without a usable model list: fall through to a 1-token check.
        }
        Err(ureq::Error::Status(401 | 403, _)) => {
            return CheckOutcome::KeyRefused {
                env_unset,
                no_key_sent: api_key.is_none(),
            };
        }
        Err(ureq::Error::Status(404 | 405 | 501, _)) => {
            // Service does not expose `/models`; fall through to a 1-token chat completion check.
        }
        Err(ureq::Error::Status(_, _)) => {
            // Unexpected HTTP status on `/models`; try the 1-token completion check if time remains.
        }
        Err(ureq::Error::Transport(_)) => {
            return CheckOutcome::NoAnswer;
        }
    }

    let Some(remaining) = timeout.checked_sub(start.elapsed()) else {
        return CheckOutcome::NoAnswer;
    };
    if remaining.is_zero() {
        return CheckOutcome::NoAnswer;
    }

    let chat_url = format!("{trimmed}/chat/completions");
    let chat_agent = ureq::AgentBuilder::new()
        .timeout_connect(remaining)
        .timeout_read(remaining)
        .timeout_write(remaining)
        .build();
    let mut chat_req = chat_agent
        .post(&chat_url)
        .set("Content-Type", "application/json");
    if let Some(key) = api_key {
        chat_req = chat_req.set("Authorization", &format!("Bearer {key}"));
    }
    let payload = json!({
        "model": model,
        "messages": [{ "role": "user", "content": "hi" }],
        "max_tokens": 1,
    });

    match chat_req.send_json(payload) {
        Ok(_) => CheckOutcome::Works,
        Err(ureq::Error::Status(401 | 403, _)) => CheckOutcome::KeyRefused {
            env_unset,
            no_key_sent: api_key.is_none(),
        },
        Err(ureq::Error::Status(400 | 404, _)) => CheckOutcome::ModelNotOffered {
            offered: Vec::new(),
        },
        Err(ureq::Error::Status(_, _)) | Err(ureq::Error::Transport(_)) => CheckOutcome::NoAnswer,
    }
}

fn parse_models_list(body: &Value) -> Option<Vec<String>> {
    let data = body.get("data")?.as_array()?;
    let mut ids = Vec::with_capacity(data.len());
    for item in data {
        if let Some(id) = item.get("id").and_then(Value::as_str) {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                ids.push(trimmed.to_string());
            }
        }
    }
    Some(ids)
}

fn read_doc(config_path: &Path) -> Result<DocumentMut, String> {
    let existing = if config_path.is_file() {
        fs::read_to_string(config_path)
            .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?
    } else {
        String::new()
    };
    existing
        .parse::<DocumentMut>()
        .map_err(|e| crate::settings_cmd::format_toml_edit_parse_error(config_path, &existing, &e))
}

/// Write `content` to `config_path` through a sibling temporary file and atomic rename.
pub(crate) fn write_file_atomic(config_path: &Path, content: &str) -> Result<(), String> {
    let parent = config_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|e| {
        format!(
            "Could not create config folder '{}': {e}",
            parent.display()
        )
    })?;

    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(CONFIG_FILE_NAME);
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));

    let write_res = (|| -> io::Result<()> {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Could not write temporary config file '{}': {err}",
            tmp_path.display()
        ));
    }

    if let Err(err) = fs::rename(&tmp_path, config_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Could not replace config file '{}': {err}",
            config_path.display()
        ));
    }
    Ok(())
}

fn table_lane_id(table: &Table) -> Option<&str> {
    table
        .get("id")
        .and_then(Item::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn find_lane_index(aot: &ArrayOfTables, name: &str) -> Option<usize> {
    aot.iter()
        .enumerate()
        .find(|(_, t)| table_lane_id(t) == Some(name))
        .map(|(idx, _)| idx)
}

fn table_vault_key(table: &Table) -> Option<String> {
    for field in ["vault_key", "api_key_vault"] {
        if let Some(val) = table
            .get(field)
            .and_then(Item::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(val.to_string());
        }
    }
    if let Some(raw) = table.get("api_key").and_then(Item::as_str).map(str::trim) {
        if let Some(key) = raw.strip_prefix("vault:").map(str::trim) {
            if !key.is_empty() {
                return Some(key.to_string());
            }
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AddKeySource<'a> {
    None,
    Env(&'a str),
    Vault(&'a str),
}

pub(crate) fn add_lane_to_config(
    config_path: &Path,
    name: &str,
    base_url: &str,
    model: &str,
    key_source: AddKeySource<'_>,
) -> Result<(), String> {
    let mut doc = read_doc(config_path)?;
    if let Some(aot) = doc.get("lanes").and_then(Item::as_array_of_tables) {
        if find_lane_index(aot, name).is_some() {
            return Err(format!(
                "A lane named '{name}' already exists in {}.",
                config_path.display()
            ));
        }
    }

    let mut table = Table::new();
    table["id"] = toml_edit::value(name);
    table["kind"] = toml_edit::value("openai");
    table["enabled"] = toml_edit::value(true);
    table["base_url"] = toml_edit::value(base_url);
    table["model"] = toml_edit::value(model);
    match key_source {
        AddKeySource::None => {}
        AddKeySource::Env(var) => {
            table["api_key_env"] = toml_edit::value(var);
        }
        AddKeySource::Vault(account) => {
            table["api_key_vault"] = toml_edit::value(account);
        }
    }
    match doc.get_mut("lanes") {
        Some(Item::ArrayOfTables(aot)) => {
            aot.push(table);
        }
        None => {
            let mut aot = ArrayOfTables::new();
            aot.push(table);
            doc["lanes"] = Item::ArrayOfTables(aot);
        }
        Some(_) => {
            return Err(format!(
                "'lanes' in {} is not a list of tables (`[[lanes]]`).",
                config_path.display()
            ));
        }
    }

    write_file_atomic(config_path, &doc.to_string())
}

pub(crate) fn remove_lane_from_config(
    config_path: &Path,
    name: &str,
    vault: &dyn Vault,
) -> Result<(bool, Option<String>), String> {
    let mut doc = read_doc(config_path)?;
    let (idx, vault_key) = {
        let Some(aot) = doc.get("lanes").and_then(Item::as_array_of_tables) else {
            return Err(format!(
                "Lane '{name}' was not found in {}.",
                config_path.display()
            ));
        };
        let Some(idx) = find_lane_index(aot, name) else {
            return Err(format!(
                "Lane '{name}' was not found in {}.",
                config_path.display()
            ));
        };
        let vault_key = aot.get(idx).and_then(table_vault_key);
        (idx, vault_key)
    };

    if let Some(Item::ArrayOfTables(aot)) = doc.get_mut("lanes") {
        aot.remove(idx);
        if aot.is_empty() {
            doc.remove("lanes");
        }
    }

    write_file_atomic(config_path, &doc.to_string())?;

    let mut vault_removed = false;
    let mut vault_warning = None;
    if let Some(account) = vault_key.filter(|k| k != eva_engines::SERVE_VAULT_KEY) {
        match vault.delete(VAULT_SERVICE, &account) {
            Ok(()) => vault_removed = true,
            Err(VaultError::NotFound) => {}
            Err(VaultError::Unavailable) => {
                vault_warning = Some(format!(
                    "Removed lane '{name}', but the system credential vault is unavailable so vault entry '{account}' could not be deleted."
                ));
            }
            Err(VaultError::Backend(_)) => {
                vault_warning = Some(format!(
                    "Removed lane '{name}', but the credential vault refused to delete entry '{account}'."
                ));
            }
        }
    }

    Ok((vault_removed, vault_warning))
}

pub(crate) fn set_lane_enabled_in_config(
    config_path: &Path,
    name: &str,
    enabled: bool,
) -> Result<(), String> {
    let mut doc = read_doc(config_path)?;
    let Some(Item::ArrayOfTables(aot)) = doc.get_mut("lanes") else {
        return Err(format!(
            "Lane '{name}' was not found in {}.",
            config_path.display()
        ));
    };
    let Some(idx) = find_lane_index(aot, name) else {
        return Err(format!(
            "Lane '{name}' was not found in {}.",
            config_path.display()
        ));
    };
    if let Some(table) = aot.get_mut(idx) {
        table["enabled"] = toml_edit::value(enabled);
    }
    write_file_atomic(config_path, &doc.to_string())
}

pub(crate) fn move_lane_in_config(
    config_path: &Path,
    name: &str,
    first: bool,
    after: Option<&str>,
) -> Result<Vec<String>, String> {
    if !first && after.is_none() {
        return Err("Specify either --first or --after OTHER.".to_string());
    }
    let mut doc = read_doc(config_path)?;
    let Some(Item::ArrayOfTables(aot)) = doc.get_mut("lanes") else {
        return Err(format!(
            "Lane '{name}' was not found in {}.",
            config_path.display()
        ));
    };
    let Some(src_idx) = find_lane_index(aot, name) else {
        return Err(format!(
            "Lane '{name}' was not found in {}.",
            config_path.display()
        ));
    };

    if let Some(other) = after {
        let other = other.trim();
        if other == name {
            return Err(format!("Cannot move lane '{name}' after itself."));
        }
        if find_lane_index(aot, other).is_none() {
            return Err(format!(
                "Lane '{other}' was not found in {}.",
                config_path.display()
            ));
        }
    }

    let positions: Vec<Option<usize>> = aot.iter().map(Table::position).collect();
    let mut tables: Vec<Table> = aot.iter().cloned().collect();
    let moved = tables.remove(src_idx);
    let dst_idx = if first {
        0
    } else {
        let other = after.unwrap().trim();
        let after_idx = tables
            .iter()
            .position(|t| table_lane_id(t) == Some(other))
            .ok_or_else(|| {
                format!(
                    "Lane '{other}' was not found in {}.",
                    config_path.display()
                )
            })?;
        after_idx + 1
    };
    tables.insert(dst_idx, moved);

    aot.clear();
    let mut order = Vec::with_capacity(tables.len());
    for (idx, (mut table, pos)) in tables.into_iter().zip(positions).enumerate() {
        if let Some(p) = pos {
            table.set_position(p);
        }
        let id = table_lane_id(&table)
            .map(str::to_string)
            .unwrap_or_else(|| format!("lane-{}", idx + 1));
        order.push(id);
        aot.push(table);
    }
    write_file_atomic(config_path, &doc.to_string())?;
    Ok(order)
}

#[allow(clippy::too_many_arguments)]
fn run_add<R: BufRead>(
    host: &dyn SetupHost,
    data_dir: &Path,
    config_path: &Path,
    vault: &dyn Vault,
    is_tty: bool,
    reader: &mut R,
    req: AddRequest,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    run_add_with_io(
        host,
        data_dir,
        config_path,
        vault,
        is_tty,
        reader,
        req,
        json,
        style,
        &mut stdout,
        &mut stderr,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_add_with_io<R: BufRead>(
    host: &dyn SetupHost,
    data_dir: &Path,
    config_path: &Path,
    vault: &dyn Vault,
    is_tty: bool,
    reader: &mut R,
    req: AddRequest,
    json: bool,
    style: &Style,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    let name = match validate_lane_name(&req.name) {
        Ok(n) => n,
        Err(msg) => return write_error_to(out, err, &msg, json, 2),
    };
    let model = match validate_model_name(&req.model) {
        Ok(m) => m,
        Err(msg) => return write_error_to(out, err, &msg, json, 2),
    };

    let base_url = match (req.url.as_deref(), req.service.as_deref()) {
        (Some(raw_url), None) => match validate_url(raw_url) {
            Ok(u) => u,
            Err(msg) => return write_error_to(out, err, &msg, json, 2),
        },
        (None, Some(service)) => match resolve_known_service(service) {
            Some(u) => u.to_string(),
            None => {
                return write_error_to(
                    out,
                    err,
                    &format!(
                        "Unknown service '{}'. Known services: {}. Pass --url ADDRESS for any other OpenAI-style service.",
                        service.trim(),
                        known_service_names()
                    ),
                    json,
                    2,
                )
            }
        },
        (None, None) => {
            return write_error_to(
                out,
                err,
                &format!(
                    "Pass either --url ADDRESS or --service NAME (known services: {}).",
                    known_service_names()
                ),
                json,
                2,
            );
        }
        (Some(_), Some(_)) => {
            return write_error_to(out, err, "Pass either --url or --service, not both.", json, 2);
        }
    };

    let key_env = match req.key_env.as_deref() {
        Some(raw) => match validate_env_var_name(raw) {
            Ok(v) => Some(v),
            Err(msg) => return write_error_to(out, err, &msg, json, 2),
        },
        None => None,
    };

    if req.key_from_vault && key_env.is_some() {
        return write_error_to(
            out,
            err,
            "Choose either --key-env or --key-from-vault, not both.",
            json,
            2,
        );
    }

    // Fail early before contacting the vault or network if the lane name already exists.
    match read_lanes(config_path) {
        Ok(existing) => {
            if existing.iter().any(|l| l.name == name) {
                return write_error_to(
                    out,
                    err,
                    &format!(
                        "A lane named '{name}' already exists in {}.",
                        config_path.display()
                    ),
                    json,
                    1,
                );
            }
        }
        Err(msg) => return write_error_to(out, err, &msg, json, 1),
    }

    let mut vault_key: Option<String> = None;
    let mut vault_secret: Option<String> = None;
    let mut store_vault_secret = false;
    if req.key_from_vault {
        let account = lane_vault_account(&name);
        // Probe vault usability before asking for a secret or storing anything.
        match vault.has(VAULT_SERVICE, &account) {
            Ok(_) | Err(VaultError::NotFound) => {}
            Err(VaultError::Unavailable) => {
                return write_error_to(out, err, NO_VAULT_MESSAGE, json, 2);
            }
            Err(VaultError::Backend(_)) => {
                return write_error_to(
                    out,
                    err,
                    "The credential vault could not be opened, so nothing was stored; unlock it or use --key-env VAR instead.",
                    json,
                    2,
                );
            }
        }
        let prompt = format!("API key for lane '{name}' (input hidden): ");
        let secret = match read_secret_value(&prompt, is_tty, reader) {
            Ok(s) => s,
            Err(msg) => return write_error_to(out, err, &msg, json, 2),
        };
        vault_key = Some(account);
        vault_secret = Some(secret);
        store_vault_secret = true;
    } else if key_env.is_none() {
        if let Some(account) =
            crate::serve_cmd::managed_server_vault_account_for_url(data_dir, &base_url)
        {
            vault_key = Some(account);
            vault_secret = crate::serve_cmd::managed_server_key_for_url(data_dir, &base_url);
        }
    }
    let check_outcome = if req.no_check {
        None
    } else if let Some(secret) = vault_secret.as_deref() {
        Some(check_openai_lane(
            &base_url,
            &model,
            Some(secret),
            None,
            CHECK_TIMEOUT,
        ))
    } else {
        let env_secret = key_env
            .as_deref()
            .and_then(|var| env::var(var).ok())
            .filter(|v| !v.trim().is_empty());
        Some(check_openai_lane(
            &base_url,
            &model,
            env_secret.as_deref(),
            key_env.as_deref(),
            CHECK_TIMEOUT,
        ))
    };

    let (key_source, add_key_source) = match (&key_env, &vault_key) {
        (Some(var), None) => (
            KeySourceInfo::Env { var: var.clone() },
            AddKeySource::Env(var.as_str()),
        ),
        (None, Some(account)) => (
            KeySourceInfo::Vault {
                key: account.clone(),
            },
            AddKeySource::Vault(account.as_str()),
        ),
        _ => (KeySourceInfo::None, AddKeySource::None),
    };
    let lane_view = LaneView {
        name: name.clone(),
        kind: "openai".to_string(),
        target: base_url.clone(),
        model: model.clone(),
        enabled: true,
        key_source,
        vault_present: vault_key.as_ref().map(|_| true),
        not_ready: None,
        check: None,
    };

    let check_failed = check_outcome
        .as_ref()
        .map(|o| !o.passed())
        .unwrap_or(false);

    if check_failed && !req.save_anyway {
        let outcome = check_outcome.as_ref().unwrap();
        let message = outcome.plain_message(&model);
        if json {
            let offered_models = match outcome {
                CheckOutcome::ModelNotOffered { offered } => offered.clone(),
                _ => Vec::new(),
            };
            let payload = LaneAddOutput {
                config_path: config_path.to_string_lossy().into_owned(),
                saved: false,
                lane: lane_view,
                check: Some(CheckJsonOutput {
                    status: outcome.status_code(),
                    message,
                    offered_models,
                }),
                restart_hint: None,
            };
            let text = serde_json::to_string_pretty(&payload)
                .map_err(|e| io::Error::other(e.to_string()))?;
            writeln!(out, "{text}")?;
            return Ok(ExitCode::from(1));
        }
        writeln!(err, "{}", style.red(&message))?;
        writeln!(
            err,
            "Nothing was saved. Pass --save-anyway to save the lane anyway, or --no-check to skip the check."
        )?;
        return Ok(ExitCode::from(1));
    }

    if store_vault_secret {
        if let (Some(account), Some(secret)) = (vault_key.as_deref(), vault_secret.as_deref()) {
            match vault.put(VAULT_SERVICE, account, secret) {
                Ok(()) => {}
                Err(VaultError::Unavailable) => {
                    return write_error_to(out, err, NO_VAULT_MESSAGE, json, 2);
                }
                Err(VaultError::Backend(_) | VaultError::NotFound) => {
                    return write_error_to(
                        out,
                        err,
                        "The credential vault refused to store the key, so nothing was saved; unlock it or use --key-env VAR instead.",
                        json,
                        1,
                    );
                }
            }
        }
    }

    if let Err(msg) = add_lane_to_config(config_path, &name, &base_url, &model, add_key_source) {
        if store_vault_secret {
            if let Some(account) = vault_key.as_deref() {
                let _ = vault.delete(VAULT_SERVICE, account);
            }
        }
        return write_error_to(out, err, &msg, json, 1);
    }

    let restart_hint = daemon_restart_hint(host, data_dir);

    if json {
        let check = check_outcome.map(|o| {
            let message = o.plain_message(&model);
            let offered_models = match &o {
                CheckOutcome::ModelNotOffered { offered } => offered.clone(),
                _ => Vec::new(),
            };
            CheckJsonOutput {
                status: o.status_code(),
                message,
                offered_models,
            }
        });
        let payload = LaneAddOutput {
            config_path: config_path.to_string_lossy().into_owned(),
            saved: true,
            lane: lane_view,
            check,
            restart_hint: Some(restart_hint),
        };
        let text = serde_json::to_string_pretty(&payload)
            .map_err(|e| io::Error::other(e.to_string()))?;
        writeln!(out, "{text}")?;
        return Ok(ExitCode::SUCCESS);
    }

    if let Some(outcome) = &check_outcome {
        let msg = outcome.plain_message(&model);
        if outcome.passed() {
            writeln!(out, "{}", style.green(&msg))?;
        } else {
            writeln!(out, "{}", style.yellow(&msg))?;
        }
    }
    writeln!(
        out,
        "{}",
        style.green(&format!(
            "Added lane '{}' ({}, model '{}', key: {}) to {}.",
            lane_view.name,
            lane_view.target,
            lane_view.model,
            lane_view.key_source.display_text(),
            config_path.display()
        ))
    )?;
    writeln!(out, "{restart_hint}")?;
    Ok(ExitCode::SUCCESS)
}

#[allow(clippy::too_many_arguments)]
fn run_remove<R: BufRead>(
    host: &dyn SetupHost,
    data_dir: &Path,
    config_path: &Path,
    vault: &dyn Vault,
    raw_name: &str,
    yes: bool,
    is_tty: bool,
    reader: &mut R,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let name = raw_name.trim();
    if name.is_empty() {
        return emit_error("Lane name cannot be empty.", json, 2);
    }

    // Verify the lane exists before prompting.
    match read_lanes(config_path) {
        Ok(lanes) => {
            if !lanes.iter().any(|l| l.name == name) {
                return emit_error(
                    &format!("Lane '{name}' was not found in {}.", config_path.display()),
                    json,
                    1,
                );
            }
        }
        Err(msg) => return emit_error(&msg, json, 1),
    }

    if !yes {
        let prompt = format!("Remove lane '{name}'? [y/N]: ");
        match confirm_yes_no(&prompt, "remove the lane", is_tty, json, reader) {
            Ok(true) => {}
            Ok(false) => {
                if json {
                    return print_json(&LaneRemoveOutput {
                        config_path: config_path.to_string_lossy().into_owned(),
                        name: name.to_string(),
                        removed: false,
                        vault_key_removed: false,
                        restart_hint: None,
                    });
                }
                out_line("Cancelled. No changes were made.")?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(err) => return emit_error(err.message(), json, err.exit_code()),
        }
    }

    let (vault_key_removed, vault_warning) = match remove_lane_from_config(config_path, name, vault)
    {
        Ok(res) => res,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let restart_hint = daemon_restart_hint(host, data_dir);

    if json {
        return print_json(&LaneRemoveOutput {
            config_path: config_path.to_string_lossy().into_owned(),
            name: name.to_string(),
            removed: true,
            vault_key_removed,
            restart_hint: Some(restart_hint),
        });
    }

    out_line(&style.green(&format!(
        "Removed lane '{name}' from {}.",
        config_path.display()
    )))?;
    if vault_key_removed {
        out_line("Removed its saved key from the credential vault.")?;
    }
    if let Some(warn) = vault_warning {
        let _ = writeln!(io::stderr(), "{}", style.yellow(&warn));
    }
    out_line(&restart_hint)?;
    Ok(ExitCode::SUCCESS)
}

fn run_toggle(
    host: &dyn SetupHost,
    data_dir: &Path,
    config_path: &Path,
    raw_name: &str,
    enabled: bool,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let name = raw_name.trim();
    if name.is_empty() {
        return emit_error("Lane name cannot be empty.", json, 2);
    }
    if let Err(msg) = set_lane_enabled_in_config(config_path, name, enabled) {
        return emit_error(&msg, json, 1);
    }
    let restart_hint = daemon_restart_hint(host, data_dir);
    if json {
        return print_json(&LaneToggleOutput {
            config_path: config_path.to_string_lossy().into_owned(),
            name: name.to_string(),
            enabled,
            restart_hint,
        });
    }
    let state_word = if enabled { "on" } else { "off" };
    out_line(&style.green(&format!(
        "Turned lane '{name}' {state_word} in {}.",
        config_path.display()
    )))?;
    out_line(&restart_hint)?;
    Ok(ExitCode::SUCCESS)
}

#[allow(clippy::too_many_arguments)]
fn run_move(
    host: &dyn SetupHost,
    data_dir: &Path,
    config_path: &Path,
    raw_name: &str,
    first: bool,
    after: Option<&str>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let name = raw_name.trim();
    if name.is_empty() {
        return emit_error("Lane name cannot be empty.", json, 2);
    }
    let order = match move_lane_in_config(config_path, name, first, after) {
        Ok(o) => o,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let restart_hint = daemon_restart_hint(host, data_dir);
    if json {
        return print_json(&LaneMoveOutput {
            config_path: config_path.to_string_lossy().into_owned(),
            name: name.to_string(),
            order,
            restart_hint,
        });
    }
    out_line(&style.green(&format!(
        "Updated lane order in {}: {}.",
        config_path.display(),
        order.join(", ")
    )))?;
    out_line(&restart_hint)?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_plugins::MemoryVault;
    use std::path::PathBuf;

    fn temp_config(label: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!(
            "eva-lanes-unit-{label}-{}-{}",
            std::process::id(),
            TMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir.join(CONFIG_FILE_NAME)
    }

    const SAMPLE_TOML: &str = "\
# Top-level comment that must stay byte for byte.
chat_engine = \"harness\"

[server]
# Server section comment
bind = \"127.0.0.1\"
port = 18790

[[lanes]]
id = \"alpha\"
kind = \"openai\"
enabled = true
base_url = \"https://api.example.com/v1\"
model = \"demo-a\"
api_key_env = \"ALPHA_KEY\"

[[lanes]]
id = \"beta\"
kind = \"openai\"
enabled = true
base_url = \"https://beta.example.com/v1\"
model = \"demo-b\"
vault_key = \"lane:beta\"

[[lanes]]
id = \"gamma\"
kind = \"vertex\"
enabled = false
project_id = \"demo-project\"
model = \"gemini-demo\"
";

    #[test]
    fn remove_deletes_vault_key_and_preserves_comments_and_unrelated_section() {
        let path = temp_config("remove-vault");
        fs::write(&path, SAMPLE_TOML).expect("write sample");

        let vault = MemoryVault::new();
        vault
            .put(VAULT_SERVICE, "lane:beta", "sk-standin-secret-never-logged")
            .expect("seed vault");
        assert!(vault.has(VAULT_SERVICE, "lane:beta").unwrap());

        let (vault_removed, warning) =
            remove_lane_from_config(&path, "beta", &vault).expect("remove beta");
        assert!(vault_removed);
        assert!(warning.is_none());
        assert!(!vault.has(VAULT_SERVICE, "lane:beta").unwrap());

        let updated = fs::read_to_string(&path).expect("read updated");
        let header_and_server = "\
# Top-level comment that must stay byte for byte.
chat_engine = \"harness\"

[server]
# Server section comment
bind = \"127.0.0.1\"
port = 18790
";
        assert!(
            updated.starts_with(header_and_server),
            "prefix changed:\n{updated}"
        );
        let lanes = read_lanes(&path).expect("read lanes");
        let names: Vec<&str> = lanes.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, vec!["alpha", "gamma"]);
        assert!(!updated.contains("sk-standin-secret-never-logged"));

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn on_off_and_move_preserve_comments_and_unrelated_sections_byte_for_byte() {
        let path = temp_config("toggle-move");
        fs::write(&path, SAMPLE_TOML).expect("write sample");

        set_lane_enabled_in_config(&path, "alpha", false).expect("off alpha");
        set_lane_enabled_in_config(&path, "gamma", true).expect("on gamma");
        let order = move_lane_in_config(&path, "gamma", true, None).expect("move first");
        assert_eq!(order, vec!["gamma", "alpha", "beta"]);
        let order2 = move_lane_in_config(&path, "gamma", false, Some("alpha")).expect("move after");
        assert_eq!(order2, vec!["alpha", "gamma", "beta"]);

        let updated = fs::read_to_string(&path).expect("read updated");
        let expected_prefix = "\
# Top-level comment that must stay byte for byte.
chat_engine = \"harness\"

[server]
# Server section comment
bind = \"127.0.0.1\"
port = 18790
";
        assert!(
            updated.starts_with(expected_prefix),
            "unrelated section/comments modified:\n{updated}"
        );

        let lanes = read_lanes(&path).expect("read lanes");
        assert_eq!(lanes[0].name, "alpha");
        assert!(!lanes[0].enabled);
        assert_eq!(lanes[1].name, "gamma");
        assert!(lanes[1].enabled);
        assert_eq!(lanes[2].name, "beta");
        assert!(lanes[2].enabled);
        assert_eq!(
            lanes[2].key_source,
            KeySourceInfo::Vault {
                key: "lane:beta".to_string()
            }
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn key_source_never_exposes_inline_secret_value() {
        let entry = RawLaneEntry {
            id: "legacy".to_string(),
            label: String::new(),
            kind: "openai".to_string(),
            enabled: true,
            base_url: "https://api.example.com/v1".to_string(),
            project_id: String::new(),
            bin: String::new(),
            model: "demo".to_string(),
            api_key: "sk-planted-sentinel-value-9999".to_string(),
            api_key_env: String::new(),
            vault_key: String::new(),
            api_key_vault: String::new(),
        };
        let src = key_source_from_raw(&entry);
        assert_eq!(src, KeySourceInfo::Inline);
        assert!(!src.display_text().contains("sk-planted-sentinel-value-9999"));
        let json_str = serde_json::to_string(&src).unwrap();
        assert!(!json_str.contains("sk-planted-sentinel-value-9999"));
    }

    #[test]
    fn add_list_and_remove_with_vault_checks_key_and_never_leaks_secret() {
        use std::io::Read;
        use std::net::TcpListener;

        let planted = "sk-planted-cli-vault-778899";
        let path = temp_config("vault-flow");
        let data_dir = path.parent().unwrap().to_path_buf();
        let host = RealHost::new();
        let vault = MemoryVault::new();
        let style = Style::plain();

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let base_url = format!("http://127.0.0.1:{}/v1", addr.port());
        let expected_auth = format!("Authorization: Bearer {planted}");
        let srv = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(
                req.contains(&expected_auth),
                "stand-in server did not receive vault bearer key:\n{req}"
            );
            let body = r#"{"data":[{"id":"demo-vault-model"}]}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
        });

        let mut input = io::Cursor::new(format!("{planted}\n"));
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_add_with_io(
            &host,
            &data_dir,
            &path,
            &vault,
            false,
            &mut input,
            AddRequest {
                name: "cloud-v".to_string(),
                url: Some(base_url),
                service: None,
                model: "demo-vault-model".to_string(),
                key_env: None,
                key_from_vault: true,
                no_check: false,
                save_anyway: false,
            },
            false,
            &style,
            &mut out,
            &mut err,
        )
        .expect("run_add_with_io");
        srv.join().expect("server thread");
        assert_eq!(code, ExitCode::SUCCESS, "stderr: {}", String::from_utf8_lossy(&err));

        // Secret stored in vault under lane:<name>, never written to eva.toml or stdout/stderr.
        assert_eq!(
            vault.get(VAULT_SERVICE, "lane:cloud-v").unwrap().as_deref(),
            Some(planted)
        );
        let saved_toml = fs::read_to_string(&path).expect("read eva.toml");
        assert!(saved_toml.contains("api_key_vault = \"lane:cloud-v\""), "toml:\n{saved_toml}");
        assert!(!saved_toml.contains(planted), "secret leaked to eva.toml!");
        assert!(!String::from_utf8_lossy(&out).contains(planted), "secret leaked to stdout!");
        assert!(!String::from_utf8_lossy(&err).contains(planted), "secret leaked to stderr!");

        // List plain and JSON show vault source + present status, never the secret.
        let mut list_out = Vec::new();
        let mut list_err = Vec::new();
        let list_code = run_list_with_io(
            &path,
            |_| None,
            &vault,
            false,
            &style,
            &mut list_out,
            &mut list_err,
        )
        .unwrap();
        assert_eq!(list_code, ExitCode::SUCCESS);
        let list_txt = String::from_utf8_lossy(&list_out);
        assert!(list_txt.contains("key: vault lane:cloud-v (present)"), "list:\n{list_txt}");
        assert!(!list_txt.contains(planted), "secret leaked to list stdout!");

        let mut json_out = Vec::new();
        let mut json_err = Vec::new();
        let json_code = run_list_with_io(
            &path,
            |_| None,
            &vault,
            true,
            &style,
            &mut json_out,
            &mut json_err,
        )
        .unwrap();
        assert_eq!(json_code, ExitCode::SUCCESS);
        let json_txt = String::from_utf8_lossy(&json_out);
        assert!(!json_txt.contains(planted), "secret leaked to list --json!");
        let parsed: Value = serde_json::from_str(&json_txt).unwrap();
        assert_eq!(parsed["lanes"][0]["key_source"]["kind"], "vault");
        assert_eq!(parsed["lanes"][0]["key_source"]["key"], "lane:cloud-v");
        assert_eq!(parsed["lanes"][0]["vault_present"], true);

        // Delete vault entry externally -> list reports missing and not_ready reason.
        vault.delete(VAULT_SERVICE, "lane:cloud-v").unwrap();
        let mut miss_out = Vec::new();
        let mut miss_err = Vec::new();
        let miss_code = run_list_with_io(&path, |_| None, &vault, false, &style, &mut miss_out, &mut miss_err)
            .unwrap();
        assert_eq!(miss_code, ExitCode::SUCCESS);
        let miss_txt = String::from_utf8_lossy(&miss_out);
        assert!(miss_txt.contains("key: vault lane:cloud-v (missing)"), "list:\n{miss_txt}");
        assert!(miss_txt.contains("not ready:"), "list:\n{miss_txt}");

        // Re-seed vault and remove lane -> removes vault entry too.
        vault.put(VAULT_SERVICE, "lane:cloud-v", planted).unwrap();
        let (removed_vault, warning) = remove_lane_from_config(&path, "cloud-v", &vault).unwrap();
        assert!(removed_vault);
        assert!(warning.is_none());
        assert!(!vault.has(VAULT_SERVICE, "lane:cloud-v").unwrap());

        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn key_from_vault_with_unavailable_vault_prints_one_plain_sentence_and_stores_nothing() {
        use eva_plugins::UnavailableVault;

        let path = temp_config("no-vault");
        let data_dir = path.parent().unwrap().to_path_buf();
        let host = RealHost::new();
        let style = Style::plain();
        let mut input = io::Cursor::new("sk-should-never-be-read\n");
        let mut out = Vec::new();
        let mut err = Vec::new();

        let code = run_add_with_io(
            &host,
            &data_dir,
            &path,
            &UnavailableVault,
            false,
            &mut input,
            AddRequest {
                name: "server-lane".to_string(),
                url: Some("https://api.example.com/v1".to_string()),
                service: None,
                model: "demo-model".to_string(),
                key_env: None,
                key_from_vault: true,
                no_check: true,
                save_anyway: false,
            },
            false,
            &style,
            &mut out,
            &mut err,
        )
        .expect("run_add_with_io");

        assert_eq!(code, ExitCode::from(2));
        assert!(!path.exists(), "eva.toml must not be created when vault is unavailable");
        let err_txt = String::from_utf8_lossy(&err);
        let trimmed = err_txt.trim();
        assert_eq!(trimmed, NO_VAULT_MESSAGE);
        assert!(trimmed.contains("--key-env"), "must name --key-env: {trimmed}");
        assert_eq!(
            trimmed.lines().count(),
            1,
            "must be one plain sentence: {trimmed}"
        );
        assert!(!err_txt.contains("sk-should-never-be-read"));

        let _ = fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn list_reports_missing_env_var_and_dual_source_conflict() {
        let path = temp_config("list-reasons");
        fs::write(
            &path,
            "\
[[lanes]]
id = \"env-miss\"
kind = \"openai\"
enabled = true
base_url = \"https://api.example.com/v1\"
model = \"m1\"
api_key_env = \"MISSING_DEMO_VAR\"

[[lanes]]
id = \"conflict\"
kind = \"openai\"
enabled = true
base_url = \"https://api.example.com/v1\"
model = \"m2\"
api_key_env = \"SOME_VAR\"
api_key_vault = \"lane:conflict\"
",
        )
        .unwrap();
        let vault = MemoryVault::new();
        let style = Style::plain();
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_list_with_io(&path, |_| None, &vault, false, &style, &mut out, &mut err)
            .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let txt = String::from_utf8_lossy(&out);
        assert!(
            txt.contains("the key variable MISSING_DEMO_VAR is not set"),
            "stdout:\n{txt}"
        );
        assert!(
            txt.contains("cannot use both api_key_env and api_key_vault on the same lane"),
            "stdout:\n{txt}"
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}

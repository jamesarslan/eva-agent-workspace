//! Manage model lanes (`[[lanes]]`) in `eva.toml`
//! (`eva lanes [list|add|remove|on|off|move]`, which change the file and need a restart), and the
//! order the running Eva uses (`eva lanes order|use|skip|unskip`, which take effect at once and are
//! shared with `wb order` through `eva-control`).

use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::Subcommand;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use eva_plugins::{Vault, VaultError, VAULT_SERVICE};
#[cfg(feature = "full")]
use eva_setup::{autostart_status_for, AutostartStatus, RealHost};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table};

use crate::base::{self, CONFIG_FILE_NAME};
use crate::{confirm_yes_no, emit_error, out_line, print_json, Style};

/// Timeout for the pre-save lane connectivity check.
const CHECK_TIMEOUT: Duration = Duration::from_secs(15);

/// Maximum number of offered models listed in plain-text error output.
const MAX_OFFERED_DISPLAY: usize = 20;

const ANTHROPIC: &str = "https://api.anthropic.com/v1";

/// Known hosted services whose base URLs are defined in this repository.
const KNOWN_SERVICES: &[(&str, &str)] = &[
    ("anthropic", ANTHROPIC),
    ("openai", "https://api.openai.com/v1"),
    ("openrouter", "https://openrouter.ai/api/v1"),
];

const VERTEX_SERVICE: &str = "vertex";
const VERTEX_BASE_URL_ENV: &str = "EVA_VERTEX_BASE_URL";
#[cfg(feature = "full")]
const VERTEX_KEY_REQUIRED_MESSAGE: &str = "Google Vertex AI needs a key or service account here. Add --key-file PATH, --credentials-file PATH, --key-from-vault, or --key-env VAR. For Google Cloud sign-in, see docs/models-and-lanes.md.";
#[cfg(not(feature = "full"))]
const VERTEX_KEY_REQUIRED_MESSAGE: &str = "Google Vertex AI needs a key or service account here. Add --key-file PATH, --credentials-file PATH, --key-from-vault, or --key-env VAR. For the sign-in of gcloud, set model.provider to vertex, vertex.project and vertex.model with eva settings set.";

/// Single plain sentence shown when `--key-from-vault` is used on a machine without a usable vault.
const NO_VAULT_MESSAGE: &str =
    "This computer has no usable credential vault, so nothing was stored; use --key-env VAR instead.";


#[derive(Subcommand)]
pub(crate) enum LanesAction {
    /// Show or change the model lane for new terminal chats in folders with no saved choice.
    Default {
        /// ID of an enabled lane on this computer.
        #[arg(value_name = "ID", conflicts_with = "clear")]
        id: Option<String>,
        /// Return to the usual order without changing any folder choices.
        #[arg(long)]
        clear: bool,
    },
    /// List configured model lanes in order.
    List {
        /// Ask each switched-on lane with an address or an API key whether it answers.
        #[arg(long)]
        check: bool,
    },

    /// Add a model: an OpenAI-compatible service, or Google Vertex AI with an API key.
    Add {
        /// Short name (id) for this lane.
        name: String,

        /// Base URL for an OpenAI-compatible service (for example: https://api.example.com/v1).
        #[arg(long, value_name = "ADDRESS", conflicts_with = "service")]
        url: Option<String>,

        /// Short name of a known service: anthropic, openai, openrouter or vertex.
        #[arg(long, value_name = "NAME", conflicts_with = "url")]
        service: Option<String>,

        /// Model identifier to request from this service. Vertex begins with gemini-4-neon when it is
        /// left out, and one key has Gemini 4 Neon, Carbon and Hydrogen.
        #[arg(long, value_name = "MODEL")]
        model: Option<String>,

        /// Environment variable that holds the API key (only the variable name is saved).
        #[arg(long = "key-env", value_name = "VAR", conflicts_with_all = ["key_from_vault", "key_file", "credentials_file"])]
        key_env: Option<String>,

        /// Store the API key in the system credential vault instead of an environment variable.
        #[arg(long = "key-from-vault", conflicts_with_all = ["key_env", "key_file", "credentials_file"])]
        key_from_vault: bool,

        /// Path to a file with one line holding the API key (only the path is saved).
        #[arg(long = "key-file", value_name = "PATH", conflicts_with_all = ["key_env", "key_from_vault", "credentials_file"])]
        key_file: Option<String>,

        /// Path to a Google Cloud service account JSON file (only the path is saved; Vertex only).
        #[arg(long = "credentials-file", value_name = "PATH", conflicts_with_all = ["key_env", "key_from_vault", "key_file"])]
        credentials_file: Option<String>,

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

    #[cfg(feature = "full")]
    /// Show what new chats start with and what takes over, or set the order (no restart).
    Order(eva_control::OrderArgs),

    #[cfg(feature = "full")]
    /// Make this model the default for chats (no restart).
    Use {
        /// Model name (id), as `eva lanes order` shows it.
        name: String,
    },

    #[cfg(feature = "full")]
    /// Turn this model off for now (no restart; `eva lanes unskip` uses it again).
    Skip {
        /// Model name (id), as `eva lanes order` shows it.
        name: String,
    },

    #[cfg(feature = "full")]
    /// Use a model again that you turned off (no restart).
    Unskip {
        /// Model name (id), as `eva lanes order` shows it.
        name: String,
    },

    /// Move a lane earlier or later in the order in eva.toml. A running Eva takes it on after a restart.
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

/// Secret file path held only for local reads/checks; never serialized or shown in `Debug`.
#[derive(Clone, Default, PartialEq, Eq)]
struct RedactedPath(String);

impl fmt::Debug for RedactedPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<file>")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum GoogleFileKind {
    ApiKey,
    ServiceAccount,
}

pub(crate) struct PreparedGoogleFile {
    pub(crate) stored: String,
    pub(crate) expanded: PathBuf,
    pub(crate) secret: Option<String>,
    pub(crate) project_id: String,
}

impl PreparedGoogleFile {
    pub(crate) fn open_warning(&self) -> Option<String> {
        eva_router::file_too_open_warning(&self.expanded)
            .map(|w| redact_file_path(w, &self.stored, &self.expanded))
    }
}

/// Remove a credential file's raw or expanded path from user-facing warnings or errors.
pub(crate) fn redact_file_path(mut text: String, raw: &str, expanded: &Path) -> String {
    let exp = expanded.to_string_lossy();
    for needle in [exp.as_ref(), eva_router::clean_path_text(raw)] {
        if !needle.is_empty() {
            text = text.replace(needle, "this file");
        }
    }
    text
}

/// Validate a local key or service account file and register it with `eva-approvals`.
pub(crate) fn prepare_google_file(kind: GoogleFileKind, raw_path: &str, home: &Path) -> Result<PreparedGoogleFile, String> {
    let stored = eva_router::clean_path_text(raw_path).to_string();
    let (secret, project_id) = match kind {
        GoogleFileKind::ApiKey => (Some(eva_router::read_api_key_file(&stored, Some(home))?.expose().to_string()), String::new()),
        GoogleFileKind::ServiceAccount => (None, eva_router::inspect_service_account_file(&stored, Some(home))?.project_id),
    };
    let expanded = eva_router::expand_user_path(&stored, Some(home));
    eva_approvals::protect_secret_file(&expanded);
    Ok(PreparedGoogleFile { stored, expanded, secret, project_id })
}

/// Save a validated Vertex key-file or service-account lane to `eva.toml` under a free `gemini` id.
pub(crate) fn save_vertex_file_lane(data_dir: &Path, kind: GoogleFileKind, file: &PreparedGoogleFile, project_id: &str, model: &str) -> Result<String, String> {
    let config = data_dir.join(CONFIG_FILE_NAME);
    let name = crate::login::key::free_name(&config, "gemini")?;
    let source = match kind {
        GoogleFileKind::ApiKey => AddKeySource::KeyFile(&file.stored),
        GoogleFileKind::ServiceAccount => AddKeySource::CredentialsFile(&file.stored),
    };
    add_vertex_lane_to_config(&config, &name, model, project_id, source)?;
    eva_approvals::protect_secret_file(&file.expanded);
    Ok(name)
}

fn lane_has_working_durable_google_auth(data_dir: &Path, lane: &crate::ConfiguredLane, home: &Path) -> bool {
    if lane.kind != "vertex" {
        return false;
    }
    match lane.key_spec.as_ref().map(|s| &s.source) {
        Some(eva_doctor::LaneKeySource::KeyFile(raw)) => eva_router::read_api_key_file(raw, Some(home)).is_ok(),
        Some(eva_doctor::LaneKeySource::CredentialsFile(raw)) => {
            eva_router::inspect_service_account_file(raw, Some(home))
                .is_ok_and(|meta| !lane.reach.project_id.is_empty() || !meta.project_id.is_empty())
        }
        Some(eva_doctor::LaneKeySource::EnvVar(name)) => crate::env_or_secret(data_dir, name).is_some(),
        Some(eva_doctor::LaneKeySource::Vault(_) | eva_doctor::LaneKeySource::InlinePresent) => true,
        None => false,
    }
}

/// Return a validated env service account file with a project ID when no working lasting Vertex
/// lane exists yet. Local file checks only: never runs `gcloud`, network, or daemon calls.
pub(crate) fn env_service_account_offer(data_dir: &Path, raw_env: Option<&str>, home: &Path) -> Option<PreparedGoogleFile> {
    let raw = raw_env?;
    let has_durable = crate::load_configured_lanes(data_dir, false)
        .into_iter()
        .chain(crate::front::google::saved(data_dir))
        .any(|l| lane_has_working_durable_google_auth(data_dir, &l, home));
    if has_durable {
        return None;
    }
    prepare_google_file(GoogleFileKind::ServiceAccount, raw, home)
        .ok()
        .filter(|file| !file.project_id.is_empty())
}

/// Shared offer, confirmation, verification, and save path for `GOOGLE_APPLICATION_CREDENTIALS`
/// used by both `eva doctor` and interactive startup / mid-turn reauth.
/// Verifies only after user confirmation, never saves before checks pass, and redacts paths.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_env_service_account_offer<C, A, V, S>(
    data_dir: &Path,
    env_path: Option<&str>,
    home: &Path,
    ctx: &mut C,
    ask: A,
    verify: V,
    mut say: S,
    kept_word: &str,
) -> io::Result<Option<String>>
where
    A: FnOnce(&mut C) -> io::Result<bool>,
    V: FnOnce(&mut C, PathBuf) -> io::Result<Option<Result<(), String>>>,
    S: FnMut(&mut C, &str, fn(eva_tui::Paint, &str) -> String) -> io::Result<()>,
{
    let Some(file) = env_service_account_offer(data_dir, env_path, home) else {
        return Ok(None);
    };
    if !ask(ctx)? {
        crate::front::models::mark_google_signin_offer_declined(data_dir);
        return Ok(None);
    }
    let Some(checked) = verify(ctx, file.expanded.clone())? else {
        say(ctx, &format!("The check was left. Nothing was {kept_word}."), eva_tui::Paint::bad)?;
        return Ok(None);
    };
    let redact = |why| redact_file_path(why, &file.stored, &file.expanded);
    if let Err(why) = checked {
        say(ctx, &format!("{} Nothing was {kept_word}.", redact(why).trim_end()), eva_tui::Paint::bad)?;
        return Ok(None);
    }
    let model = eva_model_vertex::GEMINI_CHOICES[0];
    match save_vertex_file_lane(data_dir, GoogleFileKind::ServiceAccount, &file, &file.project_id, model) {
        Ok(lane) => {
            crate::front::models::clear_google_signin_expired(data_dir);
            if let Some(warn) = file.open_warning() {
                say(ctx, &warn, eva_tui::Paint::warn)?;
            }
            say(ctx, &format!("Saved lane '{lane}'. Gemini will use this service account file now."), eva_tui::Paint::ok)?;
            Ok(Some(lane))
        }
        Err(why) => {
            say(ctx, &format!("Could not save lane: {} Nothing was {kept_word}.", redact(why).trim_end()), eva_tui::Paint::bad)?;
            Ok(None)
        }
    }
}

/// Where a lane's API key comes from (never holds a secret value or local file path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum KeySourceInfo {
    None,
    Env { var: String },
    Vault { key: String },
    KeyFile,
    CredentialsFile,
    Both { var: String, key: String },
    Inline,
}

impl KeySourceInfo {
    fn display_text(&self) -> String {
        match self {
            KeySourceInfo::None => "none".to_string(),
            KeySourceInfo::Env { var } => format!("env {var}"),
            KeySourceInfo::Vault { key } => format!("vault {key}"),
            KeySourceInfo::KeyFile => "key file".to_string(),
            KeySourceInfo::CredentialsFile => "service account file".to_string(),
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
    #[serde(skip)]
    location: String,
    #[serde(skip)]
    inline_key: Option<eva_router::ApiKey>,
    #[serde(skip)]
    file_path: RedactedPath,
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
    fn read_key_file(&self) -> Option<String> {
        eva_router::read_api_key_file(&self.file_path.0, Some(&base::home_dir()))
            .ok()
            .map(|k| k.expose().to_string())
    }

    fn display_key_text(&self) -> String {
        match (&self.key_source, self.vault_present) {
            (KeySourceInfo::None, _) if self.kind.eq_ignore_ascii_case("vertex") => {
                "Google Cloud sign-in".to_string()
            }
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

/// Restrictions that must survive a handoff from a configured lane to a terminal worker.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct LanePolicy {
    #[serde(skip)]
    pub(crate) preset_eligible: bool,
    pub(crate) purposes: Vec<eva_router::ModelPurpose>,
    pub(crate) read_only: bool,
    pub(crate) max_output_tokens: Option<u32>,
    pub(crate) thinking_headroom_tokens: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RawLaneEntry {
    #[serde(flatten)]
    pub(crate) policy: LanePolicy,
    #[serde(default)]
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) label: String,
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default = "default_true")]
    pub(crate) enabled: bool,
    #[serde(default)]
    pub(crate) base_url: String,
    #[serde(default)]
    pub(crate) project_id: String,
    #[serde(default)]
    pub(crate) location: String,
    #[serde(default)]
    pub(crate) bin: String,
    #[serde(default)]
    pub(crate) model: String,
    #[serde(default)]
    pub(crate) thinking_level: Option<String>,
    #[serde(default)]
    pub(crate) timeout_secs: Option<u64>,
    #[serde(default)]
    pub(crate) api_key: String,
    #[serde(default)]
    pub(crate) api_key_env: String,
    #[serde(default)]
    pub(crate) vault_key: String,
    #[serde(default)]
    pub(crate) api_key_vault: String,
    #[serde(default)]
    pub(crate) api_key_file: String,
    #[serde(default)]
    pub(crate) credentials_file: String,
}

impl RawLaneEntry {
    /// A shared preset must resolve to one explicit ID and one source of credentials
    /// on the service as well as in the terminal.
    pub(crate) fn lane_policy(&self) -> LanePolicy {
        let sources = [&self.api_key, &self.api_key_env, &self.api_key_vault, &self.api_key_file];
        let preset_eligible = self.vault_key.trim().is_empty() && eva_helpers::presets::eligible(
            &self.id, &self.kind, &self.model, sources.iter().filter(|s| !s.trim().is_empty()).count(),
            !self.credentials_file.trim().is_empty(),
        );
        LanePolicy { preset_eligible, ..self.policy.clone() }
    }

    fn vault_name(&self) -> &str {
        let primary = self.api_key_vault.trim();
        if !primary.is_empty() { primary } else { self.vault_key.trim() }
    }

    pub(crate) fn key_source(&self, allow_inline: bool) -> Option<eva_doctor::LaneKeySource> {
        use eva_doctor::LaneKeySource;
        let raw_key = self.api_key.trim();
        let non_empty = |s: &str| (!s.is_empty()).then(|| s.to_string());
        non_empty(self.api_key_file.trim())
            .map(LaneKeySource::KeyFile)
            .or_else(|| non_empty(self.credentials_file.trim()).map(LaneKeySource::CredentialsFile))
            .or_else(|| non_empty(self.api_key_env.trim()).map(LaneKeySource::EnvVar))
            .or_else(|| non_empty(self.vault_name()).map(LaneKeySource::Vault))
            .or_else(|| raw_key.strip_prefix("env:").map(str::trim).and_then(&non_empty).map(LaneKeySource::EnvVar))
            .or_else(|| raw_key.strip_prefix("vault:").map(str::trim).and_then(&non_empty).map(LaneKeySource::Vault))
            .or_else(|| (allow_inline && !raw_key.is_empty()).then_some(LaneKeySource::InlinePresent))
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CheckOutcome {
    Works,
    VertexWorks,
    VertexRateLimited,
    KeyRefused {
        env_unset: Option<String>,
        no_key_sent: bool,
    },
    VertexKeyFailed(String),
    VertexFailed(String),
    NoAnswer,
    ModelNotOffered { offered: Vec<String> },
}

impl CheckOutcome {
    fn passed(&self) -> bool {
        matches!(
            self,
            CheckOutcome::Works | CheckOutcome::VertexWorks | CheckOutcome::VertexRateLimited
        )
    }

    fn status_code(&self) -> &'static str {
        match self {
            CheckOutcome::Works | CheckOutcome::VertexWorks | CheckOutcome::VertexRateLimited => {
                "works"
            }
            CheckOutcome::KeyRefused { .. } | CheckOutcome::VertexKeyFailed(_) => "key_refused",
            CheckOutcome::VertexFailed(_) | CheckOutcome::NoAnswer => "no_answer",
            CheckOutcome::ModelNotOffered { .. } => "model_not_offered",
        }
    }

    fn plain_message(&self, model: &str) -> String {
        match self {
            CheckOutcome::Works => {
                format!("Check passed: the service answered and offers model '{model}'.")
            }
            CheckOutcome::VertexWorks => {
                format!("Check passed: Google took the key for model '{model}'.")
            }
            CheckOutcome::VertexRateLimited => {
                "Check passed: the key works, but Google limits requests now.".to_string()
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
            } => base::SERVER_KEY_REQUIRED_MSG.to_string(),
            CheckOutcome::KeyRefused {
                env_unset: None,
                no_key_sent: false,
            } => "Check failed: the key was refused by the service.".to_string(),
            CheckOutcome::VertexKeyFailed(text) | CheckOutcome::VertexFailed(text) => {
                format!("Check failed: {text}")
            }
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

    fn to_json(&self, model: &str) -> CheckJsonOutput {
        let offered_models = match self {
            CheckOutcome::ModelNotOffered { offered } => offered.clone(),
            _ => Vec::new(),
        };
        CheckJsonOutput {
            status: self.status_code(),
            message: self.plain_message(model),
            offered_models,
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
    warning: Option<String>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    restart_hint: Option<String>,
}

#[derive(Serialize)]
struct LaneMoveOutput {
    config_path: String,
    name: String,
    order: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart_hint: Option<String>,
}

pub(crate) fn run_lanes(
    action: Option<LanesAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let data_dir = base::resolve_eva_home();
    let config_path = data_dir.join(CONFIG_FILE_NAME);
    let action = action.unwrap_or(LanesAction::List { check: false });
    let changes_the_file = matches!(
        action,
        LanesAction::Add { .. }
            | LanesAction::Remove { .. }
            | LanesAction::On { .. }
            | LanesAction::Off { .. }
            | LanesAction::Move { .. }
    );
    if changes_the_file {
        if let Err(problem) = crate::doctor_repair::refuse_unusable_settings(&config_path) {
            return write_error_to(&mut io::stdout(), &mut io::stderr(), &problem, json, 1);
        }
    }

    match action {
        LanesAction::Default { id, clear } => crate::front::preference::run(&crate::eva_data_dir(), id.as_deref(), clear, json),
        LanesAction::List { check } => run_list(&data_dir, &config_path, &base::CliVault::open(&data_dir), check, json, style),
        LanesAction::Add {
            name,
            url,
            service,
            model,
            key_env,
            key_from_vault,
            key_file,
            credentials_file,
            no_check,
            save_anyway,
        } => {
            let on_vertex = service.as_deref().is_some_and(|name| name.trim().eq_ignore_ascii_case(VERTEX_SERVICE));
            let Some(model) = model.or_else(|| on_vertex.then(|| eva_model_vertex::GEMINI_CHOICES[0].into())) else {
                return emit_error("Name the model of this service with --model.", json, 2);
            };
            let stdin = io::stdin();
            let is_tty = stdin.is_terminal();
            let mut reader = stdin.lock();
            run_add(
                &data_dir,
                &config_path,
                &base::CliVault::open(&data_dir),
                is_tty,
                &mut reader,
                AddRequest {
                    name,
                    url,
                    service,
                    model,
                    key_env,
                    key_from_vault,
                    key_file,
                    credentials_file,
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
                &data_dir,
                &config_path,
                &base::CliVault::open(&data_dir),
                &name,
                yes,
                is_tty,
                &mut reader,
                json,
                style,
            )
        }
        LanesAction::On { name } => {
            run_toggle(&data_dir, &config_path, &name, true, json, style)
        }
        LanesAction::Off { name } => {
            run_toggle(&data_dir, &config_path, &name, false, json, style)
        }
        LanesAction::Move { name, first, after } => run_move(
            &data_dir,
            &config_path,
            &name,
            first,
            after.as_deref(),
            json,
            style,
        ),
        #[cfg(feature = "full")]
        // The running Eva's order: nothing in eva.toml changes, no restart.
        LanesAction::Order(args) => {
            crate::route_cmd::run_order(eva_control::OrderCommand::from_args(args), json)
        }
        #[cfg(feature = "full")]
        LanesAction::Use { name } => {
            crate::route_cmd::run_order(eva_control::OrderCommand::Use(name), json)
        }
        #[cfg(feature = "full")]
        LanesAction::Skip { name } => {
            crate::route_cmd::run_order(eva_control::OrderCommand::Skip(name), json)
        }
        #[cfg(feature = "full")]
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
    key_file: Option<String>,
    credentials_file: Option<String>,
    no_check: bool,
    save_anyway: bool,
}

#[cfg(feature = "full")]
fn daemon_restart_hint(data_dir: &Path) -> Option<String> {
    let host = RealHost::new();
    Some(match autostart_status_for(&host, data_dir) {
        AutostartStatus::Owned { .. } => {
            "The daemon reads its settings when it starts. Restart it with `eva service restart`."
                .to_string()
        }
        AutostartStatus::OtherCopy { .. } | AutostartStatus::NotRegistered => {
            "The daemon reads its settings when it starts. Restart it with `eva service restart` (or restart `eva-d` if you run it directly)."
                .to_string()
        }
    })
}

#[cfg(not(feature = "full"))]
fn daemon_restart_hint(_data_dir: &Path) -> Option<String> {
    None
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
        .chain(std::iter::once(VERTEX_SERVICE))
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn validate_lane_name(raw: &str) -> Result<String, String> {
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

struct RawModeGuard {
    #[cfg(unix)]
    paste_enabled: bool,
}

impl RawModeGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        // A pasted line must not submit the next question. Windows terminals
        // deliver paste as key events and legacy consoles lack this command.
        Ok(Self {
            #[cfg(unix)]
            paste_enabled: io::stderr().is_terminal()
                && crossterm::execute!(io::stderr(), event::EnableBracketedPaste).is_ok(),
        })
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.paste_enabled {
            let _ = crossterm::execute!(io::stderr(), event::DisableBracketedPaste);
        }
        let _ = disable_raw_mode();
    }
}

fn append_secret_paste(value: &mut String, paste: &str) -> bool {
    let paste = paste.trim_end_matches(['\n', '\r']);
    if paste.chars().any(char::is_control) {
        value.clear();
        return false;
    }
    value.push_str(paste);
    true
}

pub(crate) fn read_secret_tty(prompt: &str) -> Result<String, String> {
    let _guard = RawModeGuard::enter()
        .map_err(|e| format!("Could not turn off terminal echo: {e}"))?;
    let mut err = io::stderr();
    write!(err, "{prompt}").map_err(|e| format!("Could not write prompt: {e}"))?;
    err.flush()
        .map_err(|e| format!("Could not flush prompt: {e}"))?;

    let mut value = String::new();
    loop {
        let ev = event::read().map_err(|e| format!("Could not read secret from terminal: {e}"))?;
        if let Event::Paste(paste) = &ev {
            if !append_secret_paste(&mut value, paste) {
                let _ = write!(err, "\r\nInput cleared. Paste one line, then press Enter.\r\n{prompt}");
            }
            continue;
        }
        if let Event::Key(key) = ev {
            let key = eva_tui::with_alt_gr(key);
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
                KeyCode::Char('v' | 'V') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    let _ = write!(err, "\r\nUse your terminal’s Paste command, then press Enter.\r\n{prompt}");
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) && !c.is_control() => {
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
    let (env, vault) = (entry.api_key_env.trim(), entry.vault_name());
    if !env.is_empty() && !vault.is_empty() {
        return KeySourceInfo::Both { var: env.to_string(), key: vault.to_string() };
    }
    match entry.key_source(true) {
        Some(eva_doctor::LaneKeySource::KeyFile(_)) => KeySourceInfo::KeyFile,
        Some(eva_doctor::LaneKeySource::CredentialsFile(_)) => KeySourceInfo::CredentialsFile,
        Some(eva_doctor::LaneKeySource::EnvVar(var)) => KeySourceInfo::Env { var },
        Some(eva_doctor::LaneKeySource::Vault(key)) => KeySourceInfo::Vault { key },
        Some(eva_doctor::LaneKeySource::InlinePresent) => KeySourceInfo::Inline,
        None => KeySourceInfo::None,
    }
}

fn lane_target(entry: &RawLaneEntry) -> String {
    match entry.kind.trim().to_ascii_lowercase().as_str() {
        "vertex" => entry.project_id.trim().to_string(),
        "codex" if entry.bin.trim().is_empty() => "codex".into(),
        "codex" | "cli" => entry.bin.trim().to_string(),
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
            let raw_key = entry.api_key.trim();
            let inline_key = if !raw_key.is_empty()
                && !raw_key.starts_with("env:")
                && !raw_key.starts_with("vault:")
            {
                Some(eva_router::ApiKey::new(raw_key))
            } else {
                None
            };
            let (key_file, creds_file) = (entry.api_key_file.trim(), entry.credentials_file.trim());
            let file_path = RedactedPath(if !key_file.is_empty() { key_file } else { creds_file }.to_string());
            let sources = [
                !entry.api_key_env.trim().is_empty(),
                !entry.vault_name().is_empty(),
                !key_file.is_empty(),
                !creds_file.is_empty(),
            ]
            .into_iter()
            .filter(|&b| b)
            .count();
            let conflict = (sources > 1 && !file_path.0.is_empty()).then(|| {
                "use only one of api_key_env, api_key_vault, api_key_file or credentials_file on the same lane"
                    .to_string()
            });
            LaneView {
                name,
                kind,
                target: lane_target(entry),
                location: entry.location.trim().to_string(),
                inline_key,
                file_path,
                model: entry.model.trim().to_string(),
                enabled: entry.enabled,
                key_source: key_source_from_raw(entry),
                vault_present: None,
                not_ready: conflict,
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
            KeySourceInfo::KeyFile if lane.enabled && lane.not_ready.is_none() => {
                lane.not_ready = eva_router::read_api_key_file(&lane.file_path.0, Some(&base::home_dir())).err();
            }
            KeySourceInfo::CredentialsFile if lane.enabled && lane.not_ready.is_none() => {
                lane.not_ready = if !lane.kind.eq_ignore_ascii_case("vertex") {
                    Some("credentials_file is only supported on Vertex lanes".to_string())
                } else {
                    eva_router::inspect_service_account_file(&lane.file_path.0, Some(&base::home_dir())).err()
                };
            }
            KeySourceInfo::KeyFile | KeySourceInfo::CredentialsFile | KeySourceInfo::None | KeySourceInfo::Inline => {}
        }
    }
    Ok(lanes)
}

fn run_list(
    data_dir: &Path,
    config_path: &Path,
    vault: &dyn Vault,
    check: bool,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    #[cfg(feature = "full")]
    let answers: &dyn Fn() -> Option<String> = &crate::route_cmd::what_answers;
    #[cfg(not(feature = "full"))]
    let answers: &dyn Fn() -> Option<String> = &|| None;
    run_list_with_check_io(
        config_path,
        |k| crate::env_or_secret(data_dir, k),
        vault,
        answers,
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
    run_list_with_check_io(config_path, lookup_env, vault, &|| None, false, json, style, out, err)
}

#[allow(clippy::too_many_arguments)]
fn run_list_with_check_io<F>(
    config_path: &Path,
    mut lookup_env: F,
    vault: &dyn Vault,
    what_answers: &dyn Fn() -> Option<String>,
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

    // Old endpoint tiers can be named by a terminal default. Keep them out of
    // the editing path, which deals only in explicit [[lanes]] entries.
    let legacy = lanes.is_empty();
    if legacy {
        if let Some(data) = config_path.parent() {
            let choices = crate::terminal_lanes(data).unwrap_or_default();
            lanes.extend(choices.into_iter().filter(|l| l.reach.legacy_local).map(|l| LaneView {
                name: l.id,
                kind: l.kind,
                target: l.reach.base_url,
                model: l.reach.model,
                enabled: true,
                key_source: KeySourceInfo::None,
                location: String::new(),
                inline_key: None,
                file_path: RedactedPath(String::new()),
                vault_present: None,
                not_ready: None,
                check: None,
            }));
        }
    }

    let mut check_failed = false;
    if check {
        for lane in &mut lanes {
            if !lane.enabled {
                continue;
            }
            let kind = lane.kind.trim().to_ascii_lowercase();
            let is_vertex = kind == "vertex";
            if !is_vertex && ((kind != "openai" && kind != "local") || lane.target.is_empty()) {
                continue;
            }
            let outcome = if is_vertex && lane.key_source == KeySourceInfo::CredentialsFile {
                check_vertex_credentials_file(&lane.file_path.0)
            } else {
                let (api_key, env_var) = match &lane.key_source {
                    KeySourceInfo::Env { var } => (
                        lookup_env(var).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                        Some(var.as_str()),
                    ),
                    KeySourceInfo::Vault { key } => (
                        vault.get(VAULT_SERVICE, key).ok().flatten().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                        None,
                    ),
                    KeySourceInfo::KeyFile => (lane.read_key_file(), None),
                    KeySourceInfo::Inline if is_vertex => (
                        lane.inline_key.as_ref().map(|k| k.expose().to_string()).filter(|s| !s.is_empty()),
                        None,
                    ),
                    KeySourceInfo::None | KeySourceInfo::Both { .. } if is_vertex => continue,
                    _ => (None, None),
                };
                if is_vertex {
                    check_vertex_lane(&lane.target, &lane.location, &lane.model, api_key.as_deref(), env_var, CHECK_TIMEOUT)
                } else {
                    check_openai_lane(&lane.target, &lane.model, api_key.as_deref(), env_var, CHECK_TIMEOUT)
                }
            };
            check_failed |= !outcome.passed();
            lane.check = Some(outcome.to_json(&lane.model));
        }
    }

    let exit_code = if check_failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    };

    if json {
        let payload = LanesListOutput {
            config_path: config_path.to_string_lossy().into_owned(),
            lanes,
        };
        let text = serde_json::to_string_pretty(&payload)
            .map_err(|e| io::Error::other(e.to_string()))?;
        writeln!(out, "{text}")?;
        return Ok(exit_code);
    }
    if lanes.is_empty() {
        writeln!(out, "No lanes configured in {}.", config_path.display())?;
        #[cfg(feature = "full")]
        // The accounts of the Models page answer without a lane.
        if let Some(line) = what_answers() {
            writeln!(out, "{line} `eva lanes order` shows them all.")?;
            return Ok(ExitCode::SUCCESS);
        }
        #[cfg(not(feature = "full"))]
        let _ = what_answers;
        writeln!(
            out,
            "Add one with `eva lanes add NAME --url ADDRESS --model MODEL`, or Gemini with an API key: `eva lanes add gemini --service vertex --key-from-vault`."
        )?;
        return Ok(ExitCode::SUCCESS);
    }

    if legacy {
        writeln!(out, "Local choices from [models] for `eva lanes default`. The daemon keeps its own order.")?;
    } else {
        writeln!(out, "Lanes in {}:", config_path.display())?;
    }
    for (idx, lane) in lanes.iter().enumerate() {
        let state = if lane.enabled {
            style.green("on")
        } else {
            style.yellow("off")
        };
        let target = if lane.kind.eq_ignore_ascii_case("vertex") {
            if lane.location.is_empty() {
                "global"
            } else {
                lane.location.as_str()
            }
        } else if lane.target.is_empty() {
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
    Ok(exit_code)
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

/// Where a service lists its models, and the headers for that. Anthropic has its own way for both.
fn models_request(base_url: &str, api_key: Option<&str>) -> (String, BTreeMap<String, String>) {
    if base_url == ANTHROPIC {
        return eva_endpoints::list_request(base_url, api_key.unwrap_or_default());
    }
    let bearer = api_key.map(|key| ("Authorization".to_string(), format!("Bearer {key}")));
    (format!("{base_url}/models"), bearer.into_iter().collect())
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

    let (models_url, headers) = models_request(trimmed, api_key);
    // The key is for this address alone.
    let agent = ureq::AgentBuilder::new()
        .redirects(if trimmed == ANTHROPIC { 0 } else { 5 })
        .timeout_connect(timeout)
        .timeout_read(timeout)
        .timeout_write(timeout)
        .build();

    let req = headers.iter().fold(agent.get(&models_url), |req, (name, value)| req.set(name, value));

    match req.call() {
        Ok(resp) => {
            if let Ok(body) = resp.into_json::<Value>() {
                if let Some(offered) = parse_models_list(&body) {
                    if offered.iter().any(|m| m == model || eva_endpoints::is_dated(m, model)) {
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

/// Whether Google takes this key of Vertex AI for the model. This sends one short question.
#[cfg_attr(test, allow(dead_code))]
pub(crate) fn check_google_key(key: &str, model: &str) -> Result<(), String> {
    let outcome = check_vertex_lane("", "", model, Some(key), None, CHECK_TIMEOUT);
    if outcome.passed() { Ok(()) } else { Err(outcome.plain_message(model).trim_start_matches("Check failed: ").to_string()) }
}

/// Verify a service account JSON file through `gcloud` without exposing raw vendor stderr, tokens,
/// or file paths.
pub(crate) fn verify_service_account_file(path: &Path) -> Result<(), String> {
    use eva_model_vertex::{TokenError, TokenSource as _};
    if !eva_turns::lane_model::gcloud_on_path() {
        return Err(eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT.to_string());
    }
    match eva_model_vertex::GcloudTokenSource::for_credentials_file(path).access_token() {
        Ok(token) if !token.is_empty() => Ok(()),
        Err(TokenError::CommandNotFound(_)) => Err(eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT.to_string()),
        Err(TokenError::Failed(msg)) if msg == eva_router::GCLOUD_MISSING_FOR_SERVICE_ACCOUNT => Err(msg),
        Err(TokenError::Timeout(_)) => {
            Err("Google's gcloud CLI timed out while checking the service account file. Try again.".to_string())
        }
        _ => Err(
            "Could not verify the service account file with gcloud. Check that gcloud is installed, connected, and allowed to use this file."
                .to_string(),
        ),
    }
}

fn check_prepared_service_account(file: &PreparedGoogleFile) -> CheckOutcome {
    match verify_service_account_file(&file.expanded) {
        Ok(()) => CheckOutcome::VertexWorks,
        Err(why) => CheckOutcome::VertexKeyFailed(redact_file_path(why, &file.stored, &file.expanded)),
    }
}

fn check_vertex_credentials_file(raw_path: &str) -> CheckOutcome {
    match prepare_google_file(GoogleFileKind::ServiceAccount, raw_path, &base::home_dir()) {
        Ok(file) => check_prepared_service_account(&file),
        Err(why) => CheckOutcome::VertexKeyFailed(why),
    }
}

fn check_vertex_lane(
    project: &str,
    location: &str,
    model: &str,
    api_key: Option<&str>,
    env_var_name: Option<&str>,
    timeout: Duration,
) -> CheckOutcome {
    let Some(secret) = api_key else {
        return match env_var_name {
            Some(var) => CheckOutcome::KeyRefused {
                env_unset: Some(var.to_string()),
                no_key_sent: true,
            },
            None => CheckOutcome::VertexKeyFailed(eva_router::GOOGLE_KEY_MISSING.to_string()),
        };
    };
    let mut config = eva_model_vertex::VertexConfig::new(project, model).with_timeout(timeout);
    if !location.trim().is_empty() {
        config = config.with_location(location.trim());
    }
    if let Some(url) = env::var(VERTEX_BASE_URL_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        config = config.with_base_url(url);
    }
    match eva_model_vertex::check_key(config, &eva_router::ApiKey::new(secret)) {
        Ok(()) => CheckOutcome::VertexWorks,
        Err(eva_model_vertex::VertexError::Key(text)) if text != eva_router::GOOGLE_MODEL_NOT_GIVEN => {
            CheckOutcome::VertexKeyFailed(text.to_string())
        }
        Err(eva_model_vertex::VertexError::Key(_) | eva_model_vertex::VertexError::Http { status: 404, .. }) => {
            CheckOutcome::ModelNotOffered {
                offered: Vec::new(),
            }
        }
        Err(eva_model_vertex::VertexError::Http { status: 429, .. }) => {
            CheckOutcome::VertexRateLimited
        }
        Err(
            eva_model_vertex::VertexError::Transport(_)
            | eva_model_vertex::VertexError::TransportTransient(_)
            | eva_model_vertex::VertexError::Dropped(_)
            | eva_model_vertex::VertexError::Silent { .. },
        ) => CheckOutcome::NoAnswer,
        Err(eva_model_vertex::VertexError::Config(msg)) => CheckOutcome::VertexFailed(msg),
        Err(eva_model_vertex::VertexError::Http { status, .. }) => {
            CheckOutcome::VertexFailed(format!("Google returned HTTP {status}."))
        }
        Err(_) => CheckOutcome::NoAnswer,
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

/// Hold a settings file until it is written. A new data folder is closed to other accounts first.
pub(crate) fn hold_settings(path: &Path) -> Option<fs::File> {
    crate::make_folder_of_settings(path.parent()?).ok()?;
    eva_harness::hold_settings(path)
}

/// Write `content` to `config_path` in one step.
pub(crate) fn write_file_atomic(config_path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = config_path.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        crate::make_folder_of_settings(parent).map_err(|e| format!("Could not create config folder '{}': {e}", parent.display()))?;
    }
    eva_harness::replace_settings(config_path, content).map_err(|e| format!("Could not write config file '{}': {e}", config_path.display()))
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
    KeyFile(&'a str),
    CredentialsFile(&'a str),
}

fn apply_key_source(table: &mut Table, key_source: AddKeySource<'_>) {
    match key_source {
        AddKeySource::None => {}
        AddKeySource::Env(var) => {
            table["api_key_env"] = toml_edit::value(var);
        }
        AddKeySource::Vault(account) => {
            table["api_key_vault"] = toml_edit::value(account);
        }
        AddKeySource::KeyFile(path) => {
            table["api_key_file"] = toml_edit::value(path);
        }
        AddKeySource::CredentialsFile(path) => {
            table["credentials_file"] = toml_edit::value(path);
        }
    }
}

fn append_lane_table(config_path: &Path, name: &str, table: Table) -> Result<(), String> {
    let _held = hold_settings(config_path);
    let mut doc = read_doc(config_path)?;
    if let Some(aot) = doc.get("lanes").and_then(Item::as_array_of_tables) {
        if find_lane_index(aot, name).is_some() {
            return Err(format!(
                "A lane named '{name}' already exists in {}.",
                config_path.display()
            ));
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

pub(crate) fn add_lane_to_config(
    config_path: &Path,
    name: &str,
    base_url: &str,
    model: &str,
    key_source: AddKeySource<'_>,
) -> Result<(), String> {
    let mut table = Table::new();
    table["id"] = toml_edit::value(name);
    table["kind"] = toml_edit::value("openai");
    table["enabled"] = toml_edit::value(true);
    table["base_url"] = toml_edit::value(base_url);
    table["model"] = toml_edit::value(model);
    apply_key_source(&mut table, key_source);
    append_lane_table(config_path, name, table)
}

pub(crate) fn add_vertex_lane_to_config(
    config_path: &Path,
    name: &str,
    model: &str,
    project_id: &str,
    key_source: AddKeySource<'_>,
) -> Result<(), String> {
    let mut table = Table::new();
    table["id"] = toml_edit::value(name);
    table["kind"] = toml_edit::value("vertex");
    table["enabled"] = toml_edit::value(true);
    if !project_id.trim().is_empty() {
        table["project_id"] = toml_edit::value(project_id.trim());
    }
    table["model"] = toml_edit::value(model);
    apply_key_source(&mut table, key_source);
    append_lane_table(config_path, name, table)
}

pub(crate) fn remove_lane_from_config(
    config_path: &Path,
    name: &str,
    vault: &dyn Vault,
) -> Result<(bool, Option<String>), String> {
    let _held = hold_settings(config_path);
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
    #[cfg(feature = "full")]
    let vault_key = vault_key.filter(|k| k != eva_engines::SERVE_VAULT_KEY);
    // Another model can use the same key.
    let used = |key: &String| doc.get("lanes").and_then(Item::as_array_of_tables).is_some_and(|lanes| lanes.iter().any(|lane| table_vault_key(lane).as_ref() == Some(key)));
    let vault_key = vault_key.filter(|key| !used(key));
    if let Some(account) = vault_key {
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
    let _held = hold_settings(config_path);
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
    let _held = hold_settings(config_path);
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

    enum AddTarget {
        OpenAi { base_url: String },
        Vertex,
    }

    let target = match (req.url.as_deref(), req.service.as_deref()) {
        (Some(raw_url), None) => match validate_url(raw_url) {
            Ok(base_url) => match eva_plugins::sign_ins::why_closed(&base_url) {
                Some(why) => return write_error_to(out, err, why, json, 2),
                None => AddTarget::OpenAi { base_url },
            },
            Err(msg) => return write_error_to(out, err, &msg, json, 2),
        },
        (None, Some(service)) if service.trim().eq_ignore_ascii_case(VERTEX_SERVICE) => {
            AddTarget::Vertex
        }
        (None, Some(service)) => match resolve_known_service(service) {
            Some(u) => AddTarget::OpenAi {
                base_url: u.to_string(),
            },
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

    let key_file = req.key_file.as_deref().map(eva_router::clean_path_text);
    let credentials_file = req.credentials_file.as_deref().map(eva_router::clean_path_text);
    let source_count = [req.key_from_vault, key_env.is_some(), key_file.is_some(), credentials_file.is_some()]
        .into_iter()
        .filter(|&b| b)
        .count();
    let source_err = if source_count > 1 {
        Some("Choose only one of --key-env, --key-from-vault, --key-file, or --credentials-file.")
    } else if credentials_file.is_some() && !matches!(target, AddTarget::Vertex) {
        Some("--credentials-file is only supported with --service vertex.")
    } else if matches!(target, AddTarget::Vertex) && source_count == 0 {
        Some(VERTEX_KEY_REQUIRED_MESSAGE)
    } else {
        None
    };
    if let Some(msg) = source_err {
        return write_error_to(out, err, msg, json, 2);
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

    let file_input = key_file
        .map(|p| (GoogleFileKind::ApiKey, p))
        .or_else(|| credentials_file.map(|p| (GoogleFileKind::ServiceAccount, p)));
    let prepared_file = match file_input
        .map(|(kind, p)| prepare_google_file(kind, p, &base::home_dir()))
        .transpose()
    {
        Ok(f) => f,
        Err(why) => return write_error_to(out, err, &why, json, 2),
    };
    let file_warning = prepared_file.as_ref().and_then(PreparedGoogleFile::open_warning);
    let file_secret = prepared_file.as_ref().and_then(|f| f.secret.as_deref());
    let sa_project = prepared_file.as_ref().map_or("", |f| f.project_id.as_str());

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
        let is_vertex = matches!(target, AddTarget::Vertex);
        let looks_like_path = if is_vertex {
            crate::login::looks_like_file_path(&secret)
        } else {
            crate::login::looks_like_unambiguous_file_path(&secret)
        };
        if looks_like_path {
            let msg = if is_vertex {
                "That looks like a file path, not an API key. Use --key-file PATH for a key file, or --credentials-file PATH for a service account file."
            } else {
                "That looks like a file path, not an API key. Use --key-file PATH for a key file, or paste the API key itself."
            };
            return write_error_to(out, err, msg, json, 2);
        }
        vault_key = Some(account);
        vault_secret = Some(secret);
        store_vault_secret = true;
    }
    #[cfg(feature = "full")]
    if let AddTarget::OpenAi { base_url } = &target {
        if source_count == 0 {
            if let Some(account) =
                crate::serve_cmd::managed_server_vault_account_for_url(data_dir, base_url)
            {
                vault_key = Some(account);
                vault_secret = crate::serve_cmd::managed_server_key_for_url(data_dir, base_url);
            }
        }
    }
    let check_outcome = if req.no_check {
        None
    } else if let Some(file) = prepared_file.as_ref().filter(|_| credentials_file.is_some()) {
        Some(check_prepared_service_account(file))
    } else {
        let (secret, env_var) = if let Some(secret) = file_secret.or(vault_secret.as_deref()) {
            (Some(secret.to_string()), None)
        } else {
            let env_secret = key_env
                .as_deref()
                .and_then(|var| crate::env_or_secret(data_dir, var));
            (env_secret, key_env.as_deref())
        };
        Some(match &target {
            AddTarget::OpenAi { base_url } => check_openai_lane(
                base_url,
                &model,
                secret.as_deref(),
                env_var,
                CHECK_TIMEOUT,
            ),
            AddTarget::Vertex => check_vertex_lane(
                "",
                "",
                &model,
                secret.as_deref(),
                env_var,
                CHECK_TIMEOUT,
            ),
        })
    };

    let (key_source, add_key_source) = match (&key_env, &vault_key, key_file, credentials_file) {
        (Some(var), None, None, None) => (KeySourceInfo::Env { var: var.clone() }, AddKeySource::Env(var.as_str())),
        (None, Some(account), None, None) => (KeySourceInfo::Vault { key: account.clone() }, AddKeySource::Vault(account.as_str())),
        (None, None, Some(path), None) => (KeySourceInfo::KeyFile, AddKeySource::KeyFile(path)),
        (None, None, None, Some(path)) => (KeySourceInfo::CredentialsFile, AddKeySource::CredentialsFile(path)),
        _ => (KeySourceInfo::None, AddKeySource::None),
    };
    let (lane_kind, lane_target_str, added_target) = match &target {
        AddTarget::OpenAi { base_url } => ("openai", base_url.clone(), base_url.as_str()),
        AddTarget::Vertex => ("vertex", String::new(), "Google Vertex AI"),
    };
    let lane_view = LaneView {
        name: name.clone(),
        kind: lane_kind.to_string(),
        target: lane_target_str,
        location: String::new(),
        inline_key: None,
        file_path: RedactedPath(prepared_file.as_ref().map_or_else(String::new, |f| f.stored.clone())),
        model: model.clone(),
        enabled: true,
        key_source,
        vault_present: vault_key.as_ref().map(|_| true),
        not_ready: None,
        check: None,
    };

    let write_add_json = |out: &mut dyn Write, saved: bool, lane: LaneView, check: Option<CheckJsonOutput>, warning: Option<String>, restart_hint: Option<String>| -> io::Result<()> {
        let payload = LaneAddOutput {
            config_path: config_path.to_string_lossy().into_owned(),
            saved,
            lane,
            check,
            warning,
            restart_hint,
        };
        let text = serde_json::to_string_pretty(&payload)
            .map_err(|e| io::Error::other(e.to_string()))?;
        writeln!(out, "{text}")
    };

    let check_failed = check_outcome
        .as_ref()
        .map(|o| !o.passed())
        .unwrap_or(false);

    if check_failed && !req.save_anyway {
        let outcome = check_outcome.as_ref().unwrap();
        if json {
            write_add_json(out, false, lane_view, Some(outcome.to_json(&model)), file_warning, None)?;
            return Ok(ExitCode::from(1));
        }
        writeln!(err, "{}", style.red(&outcome.plain_message(&model)))?;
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

    let save_result = match &target {
        AddTarget::OpenAi { base_url } => {
            add_lane_to_config(config_path, &name, base_url, &model, add_key_source)
        }
        AddTarget::Vertex => add_vertex_lane_to_config(config_path, &name, &model, sa_project, add_key_source),
    };
    if let Err(msg) = save_result {
        if store_vault_secret {
            if let Some(account) = vault_key.as_deref() {
                let _ = vault.delete(VAULT_SERVICE, account);
            }
        }
        return write_error_to(out, err, &msg, json, 1);
    }

    let restart_hint = daemon_restart_hint(data_dir);

    if json {
        let check = check_outcome.as_ref().map(|o| o.to_json(&model));
        write_add_json(out, true, lane_view, check, file_warning, restart_hint)?;
        return Ok(ExitCode::SUCCESS);
    }

    if let Some(warn) = &file_warning {
        writeln!(out, "{}", style.yellow(warn))?;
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
            added_target,
            lane_view.model,
            lane_view.key_source.display_text(),
            config_path.display()
        ))
    )?;
    if matches!(target, AddTarget::Vertex) {
        writeln!(out, "This key has {} in eva: choose one with /model.", eva_model_vertex::GEMINI_CHOICES.join(", "))?;
    }
    if let Some(hint) = &restart_hint {
        writeln!(out, "{hint}")?;
    }
    Ok(ExitCode::SUCCESS)
}

#[allow(clippy::too_many_arguments)]
fn run_remove<R: BufRead>(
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
    let restart_hint = daemon_restart_hint(data_dir);

    if json {
        return print_json(&LaneRemoveOutput {
            config_path: config_path.to_string_lossy().into_owned(),
            name: name.to_string(),
            removed: true,
            vault_key_removed,
            restart_hint,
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
    if let Some(hint) = &restart_hint {
        out_line(hint)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn run_toggle(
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
    let restart_hint = daemon_restart_hint(data_dir);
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
    if let Some(hint) = &restart_hint {
        out_line(hint)?;
    }
    Ok(ExitCode::SUCCESS)
}

#[allow(clippy::too_many_arguments)]
fn run_move(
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
    let restart_hint = daemon_restart_hint(data_dir);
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
    if let Some(hint) = &restart_hint {
        out_line(hint)?;
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_hidden_paste_keeps_one_line_and_cannot_answer_a_second_question() {
        let mut value = String::from("first");
        assert!(super::append_secret_paste(&mut value, ":second\r\n"));
        assert_eq!(value, "first:second");
        for invalid in ["demo\nyes", "demo\rmore", "demo\x1b[0m", "demo\ttext"] {
            assert!(!super::append_secret_paste(&mut value, invalid));
            assert!(value.is_empty());
        }
    }

    use super::*;
    use eva_plugins::MemoryVault;
    use std::path::PathBuf;

    /// Two that change it at once keep both changes, a link stays a link and the rights stay.
    #[cfg(unix)]
    #[test]
    fn a_settings_file_is_changed_by_one_at_a_time_and_stays_the_same_file() {
        use std::os::unix::fs::PermissionsExt;
        let link = temp_config("at-once");
        let file = link.with_file_name("elsewhere.toml");
        fs::write(&file, "").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        std::thread::scope(|scope| {
            for n in 0..12 {
                let link = &link;
                scope.spawn(move || {
                    let _held = hold_settings(link);
                    let mut doc = read_doc(link).unwrap();
                    doc[&format!("key{n}")] = toml_edit::value(n);
                    write_file_atomic(link, &doc.to_string()).unwrap();
                });
            }
        });
        assert_eq!(fs::read_to_string(&file).unwrap().lines().count(), 12);
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        fs::remove_dir_all(link.parent().unwrap()).unwrap();
    }

    fn temp_config(label: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = env::temp_dir().join(format!(
            "eva-lanes-unit-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir.join(CONFIG_FILE_NAME)
    }

    #[test]
    fn a_legacy_local_choice_is_listed_without_becoming_an_editable_lane() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(CONFIG_FILE_NAME);
        let config = "[models.tier4_fedora_local]\nenabled = true\nmodel = \"demo\"\nbase_url = \"http://127.0.0.1:9/v1\"";
        fs::write(&path, config).unwrap();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run_list_with_io(&path, |_| None, &MemoryVault::new(), true, &Style::plain(), &mut out, &mut err).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let answer: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(answer["lanes"][0]["name"], "tier4_fedora_local");
        assert!(read_lanes(&path).unwrap().is_empty());
        assert_eq!(fs::read_to_string(&path).unwrap(), config);
    }

    #[test]
    fn the_list_of_anthropic_is_asked_for_in_its_own_way() {
        let address = resolve_known_service("Anthropic").unwrap();
        let (url, headers) = models_request(address, Some("demo-key"));
        assert_eq!(url, "https://api.anthropic.com/v1/models?limit=1000");
        assert!(headers["x-api-key"] == "demo-key" && headers.contains_key("anthropic-version") && !headers.contains_key("Authorization"));
        let (url, headers) = models_request(resolve_known_service("openai").unwrap(), Some("demo-key"));
        assert_eq!((url.as_str(), headers["Authorization"].as_str()), ("https://api.openai.com/v1/models", "Bearer demo-key"));
        assert!(models_request("http://127.0.0.1:8080/v1", None).1.is_empty());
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
            policy: LanePolicy::default(),
            id: "legacy".to_string(),
            label: String::new(),
            kind: "openai".to_string(),
            enabled: true,
            base_url: "https://api.example.com/v1".to_string(),
            project_id: String::new(),
            location: String::new(),
            bin: String::new(),
            model: "demo".to_string(),
            thinking_level: None,
            timeout_secs: None,
            api_key: "sk-planted-sentinel-value-9999".to_string(),
            api_key_env: String::new(),
            vault_key: String::new(),
            api_key_vault: String::new(),
            api_key_file: String::new(),
            credentials_file: String::new(),
        };
        let src = key_source_from_raw(&entry);
        assert_eq!(src, KeySourceInfo::Inline);
        assert!(!src.display_text().contains("sk-planted-sentinel-value-9999"));
        let json_str = serde_json::to_string(&src).unwrap();
        assert!(!json_str.contains("sk-planted-sentinel-value-9999"));
    }

    #[test]
    fn a_plan_that_its_provider_keeps_for_other_programs_is_not_added() {
        let path = temp_config("closed-plan");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let request = AddRequest {
            name: "plan".to_string(), url: Some("https://api.z.ai/api/coding/paas/v4".to_string()), service: None,
            model: "demo-model".to_string(), key_env: None, key_from_vault: false, key_file: None, credentials_file: None, no_check: true, save_anyway: true,
        };
        let code = run_add_with_io(path.parent().unwrap(), &path, &MemoryVault::new(), false, &mut io::empty(), request, false, &Style::plain(), &mut out, &mut err).expect("run_add_with_io");
        assert_eq!(code, ExitCode::from(2));
        assert!(String::from_utf8_lossy(&err).contains("only in the programs that it names"));
        assert!(!path.exists());
    }

    #[test]
    fn add_list_and_remove_with_vault_checks_key_and_never_leaks_secret() {
        use std::io::Read;
        use std::net::TcpListener;

        let planted = "sk-planted-cli-vault-778899";
        let path = temp_config("vault-flow");
        let data_dir = path.parent().unwrap().to_path_buf();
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
                key_file: None,
                credentials_file: None,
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
        let style = Style::plain();
        let mut input = io::Cursor::new("sk-should-never-be-read\n");
        let mut out = Vec::new();
        let mut err = Vec::new();

        let code = run_add_with_io(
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
                key_file: None,
                credentials_file: None,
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
    fn without_a_lane_the_list_says_what_answers() {
        let path = temp_config("list-accounts");
        fs::write(&path, "").unwrap();
        let shown = |answers: Option<&str>| {
            let mut out = Vec::new();
            let code = run_list_with_check_io(
                &path, |_| None, &MemoryVault::new(), &|| answers.map(str::to_owned), false, false, &Style::plain(), &mut out, &mut Vec::new(),
            )
            .unwrap();
            assert_eq!(code, ExitCode::SUCCESS);
            String::from_utf8(out).unwrap()
        };
        #[cfg(feature = "full")]
        let with = shown(Some("New chats start with Demo Coder. Only this model answers. No other one takes over."));
        #[cfg(feature = "full")]
        assert!(with.ends_with("New chats start with Demo Coder. Only this model answers. No other one takes over. `eva lanes order` shows them all.\n"), "{with}");
        assert!(shown(None).contains("Add one with `eva lanes add NAME --url ADDRESS --model MODEL`, or Gemini with an API key: `eva lanes add gemini --service vertex"));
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

    #[test]
    fn lanes_list_check_exits_one_when_a_lane_check_fails() {
        let path = temp_config("list-check-exit-code");
        fs::write(
            &path,
            "\
[[lanes]]
id = \"g-missing\"
kind = \"vertex\"
enabled = true
model = \"gemini-4-neon\"
api_key_env = \"DEMO_MISSING_CHECK_VAR\"
",
        )
        .unwrap();
        let vault = MemoryVault::new();
        let style = Style::plain();

        for json in [false, true] {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let code = run_list_with_check_io(
                &path,
                |_| None,
                &vault,
                &|| None,
                true,
                json,
                &style,
                &mut out,
                &mut err,
            )
            .unwrap();
            assert_eq!(code, ExitCode::from(1), "json={json}, out={}", String::from_utf8_lossy(&out));
        }

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn file_credentials_cover_tilde_spaces_wrong_file_windows_disabled_and_hide_path_in_json() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let key_dir = home.join("my keys");
        fs::create_dir_all(&key_dir).unwrap();
        let secret = "made-up-unit-key-774411";
        let key_file = key_dir.join("vertex key.txt");
        fs::write(&key_file, format!("{secret}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&key_file, fs::Permissions::from_mode(0o644)).unwrap();
        }

        // Tilde + spaces validates and redacts the path from the open-mode warning.
        let prep = prepare_google_file(GoogleFileKind::ApiKey, "~/my keys/vertex key.txt", &home).unwrap();
        assert_eq!(prep.secret.as_deref(), Some(secret));
        #[cfg(unix)]
        {
            let warn = prep.open_warning().expect("0644 warning");
            assert!(warn.contains("0644") && !warn.contains("vertex key.txt") && !warn.contains("my keys"), "{warn}");
        }

        // Wrong file, empty path, and Windows path fail cleanly without leaking content or path.
        let multi = tmp.path().join("multi.txt");
        fs::write(&multi, format!("{secret}\nsecond-line\n")).unwrap();
        let err = prepare_google_file(GoogleFileKind::ApiKey, multi.to_str().unwrap(), &home).err().expect("invalid file must be rejected");
        assert!(!err.contains(secret) && !err.contains("multi.txt"), "{err}");
        assert!(prepare_google_file(GoogleFileKind::ApiKey, "", &home).is_err());
        let win_err = prepare_google_file(GoogleFileKind::ApiKey, r"C:\Users\user\my keys\vertex.key", &home).err().expect("invalid file must be rejected");
        assert!(win_err.contains("not found") && !win_err.contains(r"C:\Users"), "{win_err}");

        // `lanes add --no-check` and `lanes list` (JSON and plain) never expose path or secret,
        // and disabled lanes with missing files remain intact without not_ready.
        let config_path = tmp.path().join("eva.toml");
        let (mut out, mut err_buf) = (Vec::new(), Vec::new());
        let req = AddRequest {
            name: "g-file".into(),
            url: None,
            service: Some("vertex".into()),
            model: "gemini-4-neon".into(),
            key_env: None,
            key_from_vault: false,
            key_file: Some(key_file.to_string_lossy().into_owned()),
            credentials_file: None,
            no_check: true,
            save_anyway: false,
        };
        let code = run_add_with_io(
            tmp.path(), &config_path, &MemoryVault::new(), false, &mut io::empty(), req, true, &Style::plain(), &mut out, &mut err_buf,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let add_json = String::from_utf8(out).unwrap();
        assert!(
            add_json.contains("\"kind\": \"key_file\"")
                && !add_json.contains("vertex key.txt")
                && !add_json.contains(secret),
            "{add_json}"
        );
        #[cfg(unix)]
        assert!(add_json.contains("0644"), "{add_json}");

        // Append a disabled lane pointing to a missing file; status check must leave it skipped.
        let mut toml = fs::read_to_string(&config_path).unwrap();
        toml.push_str("\n[[lanes]]\nid = \"disabled-sa\"\nkind = \"vertex\"\nenabled = false\nmodel = \"gemini-4-neon\"\ncredentials_file = \"~/missing sa.json\"\n");
        fs::write(&config_path, toml).unwrap();

        let (mut list_json_out, mut list_plain_out) = (Vec::new(), Vec::new());
        assert_eq!(run_list_with_io(&config_path, |_| None, &MemoryVault::new(), true, &Style::plain(), &mut list_json_out, &mut Vec::new()).unwrap(), ExitCode::SUCCESS);
        assert_eq!(run_list_with_io(&config_path, |_| None, &MemoryVault::new(), false, &Style::plain(), &mut list_plain_out, &mut Vec::new()).unwrap(), ExitCode::SUCCESS);
        let list_json = String::from_utf8(list_json_out).unwrap();
        let list_plain = String::from_utf8(list_plain_out).unwrap();
        assert!(
            list_json.contains("\"kind\": \"key_file\"")
                && list_json.contains("\"kind\": \"credentials_file\"")
                && !list_json.contains("vertex key.txt")
                && !list_json.contains("missing sa.json")
                && !list_json.contains("not_ready")
                && !list_json.contains(secret),
            "{list_json}"
        );
        assert!(
            !list_plain.contains("vertex key.txt")
                && !list_plain.contains("missing sa.json")
                && !list_plain.contains(secret),
            "{list_plain}"
        );
    }

    #[test]
    fn vault_key_prompt_rejects_file_path_instead_of_storing_it_as_literal_key() {
        let tmp = tempfile::tempdir().unwrap();
        let config_path = tmp.path().join("eva.toml");
        let vault = MemoryVault::new();
        let mut input = io::Cursor::new("~/my keys/vertex key.txt\n");
        let (mut out, mut err_buf) = (Vec::new(), Vec::new());
        let req = AddRequest {
            name: "g-vault".into(),
            url: None,
            service: Some("vertex".into()),
            model: "gemini-4-neon".into(),
            key_env: None,
            key_from_vault: true,
            key_file: None,
            credentials_file: None,
            no_check: true,
            save_anyway: false,
        };
        let code = run_add_with_io(
            tmp.path(),
            &config_path,
            &vault,
            false,
            &mut input,
            req,
            true,
            &Style::plain(),
            &mut out,
            &mut err_buf,
        )
        .unwrap();
        assert_ne!(code, ExitCode::SUCCESS, "file path must not be saved as a literal vault key");
        assert!(!config_path.exists(), "eva.toml must not be written for a mistyped file path");
        assert!(
            vault.get(VAULT_SERVICE, &lane_vault_account("g-vault")).unwrap().is_none(),
            "file path must not be stored in the vault"
        );
        let out_txt = String::from_utf8_lossy(&out);
        let err_txt = String::from_utf8_lossy(&err_buf);
        assert!(
            out_txt.contains("--key-file") && !out_txt.contains("vertex key.txt") && !err_txt.contains("vertex key.txt"),
            "out={out_txt}\nerr={err_txt}"
        );

        // With live checks enabled (`no_check: false`), a file path is still rejected BEFORE any HTTP request or vault write.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let ntmp = tempfile::tempdir().unwrap();
        let ncfg = ntmp.path().join("eva.toml");
        let nvault = MemoryVault::new();
        let mut ninput = io::Cursor::new("~/keys/openai.key\n");
        let (mut nout, mut nerr) = (Vec::new(), Vec::new());
        let nreq = AddRequest {
            name: "no-req".into(),
            url: Some(format!("http://127.0.0.1:{}/v1", addr.port())),
            service: None,
            model: "demo-model".into(),
            key_env: None,
            key_from_vault: true,
            key_file: None,
            credentials_file: None,
            no_check: false,
            save_anyway: false,
        };
        let ncode = run_add_with_io(
            ntmp.path(), &ncfg, &nvault, false, &mut ninput, nreq, true, &Style::plain(), &mut nout, &mut nerr,
        )
        .unwrap();
        assert_ne!(ncode, ExitCode::SUCCESS);
        assert!(matches!(listener.accept(), Err(e) if e.kind() == io::ErrorKind::WouldBlock), "path must not trigger any HTTP request");
        assert!(!ncfg.exists() && nvault.get(VAULT_SERVICE, &lane_vault_account("no-req")).unwrap().is_none());

        // Unrelated OpenAI-compatible vendor raw keys (e.g. base64 with `/` or `id:secret`) are not treated as paths.
        for vendor_key in ["AbCdEf012345/6789+wxyz==", "tenant123/tok_456789", "a:secret_token_12345"] {
            let vtmp = tempfile::tempdir().unwrap();
            let vcfg = vtmp.path().join("eva.toml");
            let vvault = MemoryVault::new();
            let mut vinput = io::Cursor::new(format!("{vendor_key}\n"));
            let (mut vout, mut verr) = (Vec::new(), Vec::new());
            let vreq = AddRequest {
                name: "custom-v".into(),
                url: Some("https://api.example.com/v1".into()),
                service: None,
                model: "demo-model".into(),
                key_env: None,
                key_from_vault: true,
                key_file: None,
                credentials_file: None,
                no_check: true,
                save_anyway: false,
            };
            let vcode = run_add_with_io(
                vtmp.path(), &vcfg, &vvault, false, &mut vinput, vreq, true, &Style::plain(), &mut vout, &mut verr,
            )
            .unwrap();
            assert_eq!(vcode, ExitCode::SUCCESS, "vendor key falsely rejected: {vendor_key}");
            assert_eq!(vvault.get(VAULT_SERVICE, &lane_vault_account("custom-v")).unwrap().as_deref(), Some(vendor_key));
        }
    }
}

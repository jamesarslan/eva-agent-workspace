//! Plan-then-apply logic for first-time Eva setup and its reverse (uninstall).

use std::fmt;
use std::path::{Path, PathBuf};

use eva_doctor::{Row, Status};
use eva_endpoints::{AuthState, DescribedEndpoint, ScanResult};
use serde::{Deserialize, Serialize};

use crate::host::{Platform, SetupHost};
use crate::service::query_windows_task;
use crate::units::{
    derived_launchd_label, derived_systemd_unit_name, derived_windows_task_name,
    launchd_plist_path_for, parse_launchd_plist_target, parse_systemd_unit_target,
    render_config_with_options, render_launchd_plist_with_label, render_systemd_unit,
    systemd_unit_path_for, windows_create_task_args_for, windows_delete_task_args_for,
    ChatEngineChoice, FreehandConfigOptions, FreehandDetection, HarnessOption, LocalModelChoice,
    DEFAULT_BIND_HOST, DEFAULT_BIND_PORT, LAUNCHD_LABEL, PORT_SEARCH_LIMIT, SYSTEMD_UNIT_NAME,
    WINDOWS_TASK_NAME,
};

fn default_bind_port() -> u16 {
    DEFAULT_BIND_PORT
}

/// File name of the daemon configuration inside the data folder.
pub const CONFIG_FILE_NAME: &str = "eva.toml";

/// File name of the owner-only environment file storing the sign-in token.
pub const TOKEN_FILE_NAME: &str = "secrets.env";

/// Environment key read by `eva-d` for interface bearer authentication.
pub const TOKEN_ENV_KEY: &str = "EVA_API_BEARER_TOKEN";

/// Number of random bytes used to generate the sign-in token (256 bits -> 64 hex chars).
const TOKEN_BYTES: usize = 32;

/// Options for planning a first-time setup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupOptions {
    /// Data folder where Eva stores configuration, secrets, and state.
    pub data_dir: PathBuf,
    /// Full path to the `eva-d` daemon binary referenced by the start-up unit.
    pub daemon_bin: PathBuf,
    /// Whether to install a user-level start-up unit so Eva starts with the computer.
    pub install_autostart: bool,
    /// Chat engine written to `eva.toml` (`"harness"` or `"freehand"`).
    #[serde(default)]
    pub chat_engine: ChatEngineChoice,
    /// Optional `[freehand]` configuration block written to `eva.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freehand: Option<FreehandConfigOptions>,
}

impl SetupOptions {
    pub fn new(data_dir: impl Into<PathBuf>, daemon_bin: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            daemon_bin: daemon_bin.into(),
            install_autostart: true,
            chat_engine: ChatEngineChoice::Harness,
            freehand: None,
        }
    }

    /// Choose the chat engine written to `eva.toml` (`harness` or `freehand`).
    pub fn with_chat_engine(mut self, chat_engine: ChatEngineChoice) -> Self {
        self.chat_engine = chat_engine;
        self
    }

    /// Provide explicit `[freehand]` settings to write to `eva.toml`.
    pub fn with_freehand(mut self, freehand: FreehandConfigOptions) -> Self {
        self.freehand = Some(freehand);
        self
    }
}

/// Options for planning removal of Eva's start-up unit and, optionally, its data folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstallOptions {
    /// Data folder where Eva stores configuration, secrets, and state.
    pub data_dir: PathBuf,
    /// Only when `true` is the data folder (including configuration and sign-in token) removed.
    pub remove_data_dir: bool,
}

impl UninstallOptions {
    /// Build uninstall options that remove only the start-up unit and keep the data folder.
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            remove_data_dir: false,
        }
    }
}

/// Identifier of each step in a setup or uninstall plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepId {
    DataDir,
    ConfigFile,
    AuthToken,
    AutoStart,
    LocalModelScan,
    HarnessScan,
    DoctorCheck,
    RemoveAutoStart,
    RemoveDataDir,
}

impl StepId {
    pub fn as_str(self) -> &'static str {
        match self {
            StepId::DataDir => "data_dir",
            StepId::ConfigFile => "config_file",
            StepId::AuthToken => "auth_token",
            StepId::AutoStart => "auto_start",
            StepId::LocalModelScan => "local_model_scan",
            StepId::HarnessScan => "harness_scan",
            StepId::DoctorCheck => "doctor_check",
            StepId::RemoveAutoStart => "remove_auto_start",
            StepId::RemoveDataDir => "remove_data_dir",
        }
    }
}

impl fmt::Display for StepId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Machine action carried by a [`PlanStep`]. Never stores secret values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepAction {
    CreateDataDir {
        path: PathBuf,
    },
    TightenDataDir {
        path: PathBuf,
    },
    WriteDefaultConfig {
        path: PathBuf,
        local_model: Option<LocalModelChoice>,
        #[serde(default = "default_bind_port")]
        port: u16,
        #[serde(default)]
        chat_engine: ChatEngineChoice,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        freehand: Option<FreehandConfigOptions>,
    },
    UpdateConfig {
        path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        port: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_engine: Option<ChatEngineChoice>,
    },
    CreateAuthToken {
        path: PathBuf,
    },
    InstallAutoStart {
        unit_path: PathBuf,
        daemon_bin: PathBuf,
        data_dir: PathBuf,
    },
    InstallWindowsTask {
        task_name: String,
        daemon_bin: PathBuf,
        data_dir: PathBuf,
    },
    WindowsAutoStartNotBuilt {
        daemon_bin: PathBuf,
        data_dir: PathBuf,
    },
    RemoveAutoStart {
        unit_path: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_dir: Option<PathBuf>,
    },
    RemoveWindowsTask {
        task_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        data_dir: Option<PathBuf>,
    },
    WindowsRemoveAutoStartNotBuilt,
    RemoveDataDir {
        path: PathBuf,
    },
    RunDoctor,
    NoOp,
}

/// One step in a [`SetupPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub id: StepId,
    pub description: String,
    pub done: bool,
    /// `true` when the step was intentionally left out (for example via `--no-autostart`).
    #[serde(default)]
    pub skipped: bool,
    /// `true` when the step is an informational note rather than work to do or already done.
    #[serde(default)]
    pub note: bool,
    pub action: StepAction,
}

impl fmt::Display for PlanStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mark = if self.skipped {
            "left out"
        } else if self.note {
            "note"
        } else if self.done {
            "done"
        } else {
            "todo"
        };
        write!(f, "[{mark}] {}: {}", self.id, self.description)
    }
}

/// Ordered plan produced by [`plan_setup`] or [`plan_uninstall`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupPlan {
    pub platform: Platform,
    pub steps: Vec<PlanStep>,
    /// Detected Microsoft FreeHand binary on this host, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freehand: Option<FreehandDetection>,
    /// Available chat harnesses surfaced by setup (native `eva-harness` and optional `freehand`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<HarnessOption>,
}

impl fmt::Display for SetupPlan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, step) in self.steps.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{}. {}", i + 1, step)?;
        }
        Ok(())
    }
}

/// Outcome of applying a single [`PlanStep`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepOutcome {
    Applied,
    AlreadyDone,
    Skipped,
    Note,
    NotSupported,
    Failed,
}

impl StepOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            StepOutcome::Applied => "applied",
            StepOutcome::AlreadyDone => "already_done",
            StepOutcome::Skipped => "skipped",
            StepOutcome::Note => "note",
            StepOutcome::NotSupported => "not_supported",
            StepOutcome::Failed => "failed",
        }
    }
}

impl fmt::Display for StepOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Result of applying one step from a [`SetupPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepResult {
    pub id: StepId,
    pub description: String,
    pub outcome: StepOutcome,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doctor_rows: Option<Vec<Row>>,
}

impl fmt::Display for StepResult {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}: {}", self.outcome, self.id, self.detail)
    }
}

/// Full report returned by [`apply`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyReport {
    pub results: Vec<StepResult>,
}

impl ApplyReport {
    /// Returns `true` when no step failed.
    pub fn all_ok(&self) -> bool {
        self.results
            .iter()
            .all(|r| r.outcome != StepOutcome::Failed)
    }

    /// Returns every closing `eva-doctor` row that needs attention (`warn` or `fail`).
    pub fn attention_rows(&self) -> Vec<&Row> {
        self.results
            .iter()
            .filter_map(|r| r.doctor_rows.as_ref())
            .flat_map(|rows| rows.iter())
            .filter(|row| matches!(row.status, Status::Warn | Status::Fail))
            .collect()
    }
}

impl fmt::Display for ApplyReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, res) in self.results.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "{}. {}", i + 1, res)?;
        }
        Ok(())
    }
}

/// Pick the first healthy local model server from a loopback scan.
pub fn pick_local_model(scan: &ScanResult) -> Option<LocalModelChoice> {
    scan.endpoints
        .iter()
        .find(|ep| is_healthy_local(ep))
        .and_then(|ep| {
            let model = ep
                .models
                .iter()
                .find(|m| m.loaded == Some(true))
                .or_else(|| ep.models.first())?;
            Some(LocalModelChoice {
                label: if ep.label.trim().is_empty() {
                    ep.kind.clone()
                } else {
                    ep.label.clone()
                },
                base_url: ep.base.clone(),
                model: model.id.clone(),
            })
        })
}

fn is_healthy_local(ep: &DescribedEndpoint) -> bool {
    ep.auth == AuthState::None && !ep.models.is_empty() && ep.protocols.chat != Some(false)
}

/// Build the ordered list of chat harnesses surfaced during setup (`eva-harness` + optional
/// Microsoft FreeHand when detected).
pub fn available_harnesses(freehand: Option<&FreehandDetection>) -> Vec<HarnessOption> {
    let mut out = vec![HarnessOption {
        id: "harness".to_string(),
        label: "Eva Native".to_string(),
        available: true,
        recommended: true,
        detail: Some("Built in. Works with every model you connect.".to_string()),
    }];
    match freehand {
        Some(fh) => out.push(HarnessOption {
            id: "freehand".to_string(),
            label: "Microsoft FreeHand".to_string(),
            available: fh.ready,
            recommended: fh.ready,
            detail: Some(fh.note.clone()),
        }),
        None => out.push(HarnessOption {
            id: "freehand".to_string(),
            label: "Microsoft FreeHand".to_string(),
            available: false,
            recommended: false,
            detail: Some(
                "Not found on this computer. Install it with `uv tool install --python 3.12 git+https://github.com/microsoft/FreeHand`."
                    .to_string(),
            ),
        }),
    }
    out
}

/// Work out a first-time setup plan without changing anything on the machine.
pub fn plan_setup(host: &dyn SetupHost, opts: &SetupOptions) -> SetupPlan {
    let platform = host.platform();
    let home = host.home_dir();
    let config_path = opts.data_dir.join(CONFIG_FILE_NAME);
    let token_path = opts.data_dir.join(TOKEN_FILE_NAME);

    // Scan loopback model servers now so step 2 can include any discovered local lane.
    let scan = host.scan_endpoints();
    let local_model = pick_local_model(&scan);

    // Detect optional Microsoft FreeHand CLI alongside native `eva-harness`.
    let detected_freehand = host.detect_freehand();
    let harnesses = available_harnesses(detected_freehand.as_ref());

    let mut steps = Vec::with_capacity(7);

    // Step 1: Data folder
    steps.push(plan_data_dir(host, platform, &opts.data_dir));

    // Step 2: Default configuration file
    let config_exists = host.exists(&config_path);
    if config_exists {
        let existing_raw = host.read_to_string(&config_path).unwrap_or_default();
        let facts = eva_doctor::settings::inspect_config(&existing_raw);
        let has_db = host.exists(&opts.data_dir.join("eva.db"));
        let missing_engine = facts
            .as_ref()
            .is_some_and(|f| !f.has_chat_engine && !has_db)
            .then_some(opts.chat_engine);
        // An Eva that already ran listens where she did. Her own port is busy while she runs.
        let missing_bind = !has_db && facts.as_ref().is_some_and(|f| f.bind.is_none());

        if missing_engine.is_some() || missing_bind {
            let (add_port, port_note) = if missing_bind {
                let chosen =
                    find_free_port(host, DEFAULT_BIND_HOST, DEFAULT_BIND_PORT, PORT_SEARCH_LIMIT);
                match chosen {
                    Some(p) if p == DEFAULT_BIND_PORT => (Some(p), None),
                    Some(p) => (
                        Some(p),
                        Some(format!(
                            "Port {DEFAULT_BIND_PORT} is in use, so Eva will listen on {p}. "
                        )),
                    ),
                    None => (
                        Some(DEFAULT_BIND_PORT),
                        Some(format!(
                            "Warning: ports {DEFAULT_BIND_PORT} through {} are all in use; ",
                            DEFAULT_BIND_PORT + PORT_SEARCH_LIMIT
                        )),
                    ),
                }
            } else {
                (None, None)
            };
            let mut added_parts = Vec::new();
            if let Some(engine) = missing_engine {
                added_parts.push(format!("chat_engine = \"{}\"", engine.as_str()));
            }
            if let Some(p) = add_port {
                added_parts.push(format!("listening on {DEFAULT_BIND_HOST}:{p}"));
            }
            let prefix = port_note.as_deref().unwrap_or("");
            let mut description = format!(
                "{prefix}Your existing configuration at {} will be kept, adding {}.",
                config_path.display(),
                added_parts.join(" and ")
            );
            if let Some(bind) = facts.as_ref().and_then(|f| f.bind.as_deref()) {
                let (bind_host, bind_port) = parse_host_port(bind)
                    .unwrap_or_else(|| (DEFAULT_BIND_HOST.to_string(), DEFAULT_BIND_PORT));
                if !host.is_port_free(&bind_host, bind_port) {
                    description.push_str(&format!(
                        " Warning: port {bind_port} on {bind_host} is already in use; free that port or change the configuration before starting Eva."
                    ));
                }
            }
            steps.push(PlanStep {
                id: StepId::ConfigFile,
                description,
                done: false,
                skipped: false,
                note: false,
                action: StepAction::UpdateConfig {
                    path: config_path,
                    port: add_port,
                    chat_engine: missing_engine,
                },
            });
        } else {
            let (bind_host, bind_port) = parse_existing_bind(&existing_raw);
            let mut description = format!(
                "Your existing configuration at {} will be kept as it is.",
                config_path.display()
            );
            if !host.is_port_free(&bind_host, bind_port) {
                description.push_str(&format!(
                    " Warning: port {bind_port} on {bind_host} is already in use; free that port or change the configuration before starting Eva."
                ));
            }
            steps.push(PlanStep {
                id: StepId::ConfigFile,
                description,
                done: true,
                skipped: false,
                note: false,
                action: StepAction::NoOp,
            });
        }
    } else {
        let chosen = find_free_port(host, DEFAULT_BIND_HOST, DEFAULT_BIND_PORT, PORT_SEARCH_LIMIT);
        let (port, port_note) = match chosen {
            Some(p) if p == DEFAULT_BIND_PORT => (p, None),
            Some(p) => (
                p,
                Some(format!(
                    "Port {DEFAULT_BIND_PORT} is in use, so Eva will listen on {p}. "
                )),
            ),
            None => (
                DEFAULT_BIND_PORT,
                Some(format!(
                    "Warning: ports {DEFAULT_BIND_PORT} through {} are all in use; ",
                    DEFAULT_BIND_PORT + PORT_SEARCH_LIMIT
                )),
            ),
        };
        let prefix = port_note.as_deref().unwrap_or("");
        let description = match &local_model {
            Some(choice) => format!(
                "{prefix}Eva will write her settings to {} (listening on {DEFAULT_BIND_HOST}:{port}) with the model server found here ({}: {}).",
                config_path.display(),
                choice.label,
                choice.model
            ),
            None => format!(
                "{prefix}Eva will write her settings to {} (listening on {DEFAULT_BIND_HOST}:{port}). You choose a model in First steps.",
                config_path.display()
            ),
        };
        let freehand_cfg = opts.freehand.clone().or_else(|| {
            if opts.chat_engine == ChatEngineChoice::Freehand {
                Some(FreehandConfigOptions {
                    enabled: true,
                    model: None,
                    effort: None,
                    provider: None,
                    local_lane: local_model.as_ref().map(|_| "local".to_string()),
                })
            } else {
                None
            }
        });
        steps.push(PlanStep {
            id: StepId::ConfigFile,
            description,
            done: false,
            skipped: false,
            note: false,
            action: StepAction::WriteDefaultConfig {
                path: config_path,
                local_model: local_model.clone(),
                port,
                chat_engine: opts.chat_engine,
                freehand: freehand_cfg,
            },
        });
    }

    // Step 3: Sign-in token
    if host.exists(&token_path) {
        steps.push(PlanStep {
            id: StepId::AuthToken,
            description: format!(
                "Your existing sign-in token at {} will be kept as it is.",
                token_path.display()
            ),
            done: true,
            skipped: false,
            note: false,
            action: StepAction::NoOp,
        });
    } else {
        let description = match platform {
            Platform::Windows => format!(
                "Eva will create a random sign-in token at {} (inherits the user profile's protection).",
                token_path.display()
            ),
            Platform::Linux | Platform::MacOs => format!(
                "Eva will create a random sign-in token at {}, private to you (mode 600).",
                token_path.display()
            ),
        };
        steps.push(PlanStep {
            id: StepId::AuthToken,
            description,
            done: false,
            skipped: false,
            note: false,
            action: StepAction::CreateAuthToken { path: token_path },
        });
    }

    // Step 4: Starting with the computer
    steps.push(plan_autostart(host, platform, &home, opts));

    // Step 5: Local model server discovery summary
    let scan_description = match &local_model {
        Some(choice) if !config_exists => format!(
            "Eva will use the model server found on this computer: {} ({} at {}).",
            choice.label, choice.model, choice.base_url
        ),
        Some(choice) => format!(
            "Found a model server on this computer: {} ({} at {}); your existing configuration is kept.",
            choice.label, choice.model, choice.base_url
        ),
        None => "No model server runs on this computer. That is fine: First steps shows what you can use.".to_string(),
    };
    steps.push(PlanStep {
        id: StepId::LocalModelScan,
        description: scan_description,
        done: false,
        skipped: false,
        note: true,
        action: StepAction::NoOp,
    });

    // Optional harness note when Microsoft FreeHand is detected or explicitly selected.
    if let Some(ref fh) = detected_freehand {
        let harness_note = if opts.chat_engine == ChatEngineChoice::Freehand {
            format!(
                "{} Configured as the chat engine (`chat_engine = \"freehand\"`) alongside Eva's built-in harness.",
                fh.note
            )
        } else if fh.ready {
            format!(
                "{} Available as an optional recommended chat harness alongside Eva's built-in harness (`chat_engine = \"freehand\"`).",
                fh.note
            )
        } else {
            fh.note.clone()
        };
        steps.push(PlanStep {
            id: StepId::HarnessScan,
            description: harness_note,
            done: false,
            skipped: false,
            note: true,
            action: StepAction::NoOp,
        });
    } else if opts.chat_engine == ChatEngineChoice::Freehand {
        steps.push(PlanStep {
            id: StepId::HarnessScan,
            description: "Selected Microsoft FreeHand (`chat_engine = \"freehand\"`), though `freehand` was not detected on PATH yet.".to_string(),
            done: false,
            skipped: false,
            note: true,
            action: StepAction::NoOp,
        });
    }

    // Step 6: Closing check with eva-doctor
    steps.push(PlanStep {
        id: StepId::DoctorCheck,
        description: "Eva will check this computer and say what needs attention.".to_string(),
        done: false,
        skipped: false,
        note: false,
        action: StepAction::RunDoctor,
    });

    SetupPlan {
        platform,
        steps,
        freehand: detected_freehand,
        harnesses,
    }
}

fn find_free_port(host: &dyn SetupHost, addr: &str, preferred: u16, max_offset: u16) -> Option<u16> {
    let last = preferred.saturating_add(max_offset);
    (preferred..=last).find(|&port| host.is_port_free(addr, port))
}

fn parse_existing_bind(raw: &str) -> (String, u16) {
    let mut in_server = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_server = trimmed == "[server]";
            continue;
        }
        if in_server {
            if let Some((key, val)) = trimmed.split_once('=') {
                if key.trim() == "bind" {
                    let cleaned = val
                        .split('#')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'');
                    if let Some(parsed) = parse_host_port(cleaned) {
                        return parsed;
                    }
                }
            }
        }
    }
    (DEFAULT_BIND_HOST.to_string(), DEFAULT_BIND_PORT)
}

fn parse_host_port(bind: &str) -> Option<(String, u16)> {
    let trimmed = bind.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (raw_host, port_str) = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.split_once("]:")?
    } else {
        trimmed.rsplit_once(':')?
    };
    let port: u16 = port_str.parse().ok()?;
    if port == 0 {
        return None;
    }
    let host = match raw_host {
        "" | "0.0.0.0" => DEFAULT_BIND_HOST.to_string(),
        "::" => "::1".to_string(),
        other => other.to_string(),
    };
    Some((host, port))
}

fn plan_data_dir(host: &dyn SetupHost, platform: Platform, data_dir: &Path) -> PlanStep {
    if !host.exists(data_dir) {
        let description = match platform {
            Platform::Windows => format!(
                "The data folder at {} will be created (on Windows it inherits the user profile's protection).",
                data_dir.display()
            ),
            Platform::Linux | Platform::MacOs => format!(
                "The data folder at {} will be created and kept private to you (mode 700).",
                data_dir.display()
            ),
        };
        return PlanStep {
            id: StepId::DataDir,
            description,
            done: false,
            skipped: false,
            note: false,
            action: StepAction::CreateDataDir {
                path: data_dir.to_path_buf(),
            },
        };
    }

    match platform {
        Platform::Windows => PlanStep {
            id: StepId::DataDir,
            description: format!(
                "The data folder at {} is ready (on Windows it inherits the user profile's protection).",
                data_dir.display()
            ),
            done: true,
            skipped: false,
            note: false,
            action: StepAction::NoOp,
        },
        Platform::Linux | Platform::MacOs => {
            let loose = host
                .path_mode(data_dir)
                .ok()
                .flatten()
                .map(|m| (m & 0o077) != 0)
                .unwrap_or(false);
            if loose {
                PlanStep {
                    id: StepId::DataDir,
                    description: format!(
                        "The data folder at {} will be tightened so it is private to you (mode 700).",
                        data_dir.display()
                    ),
                    done: false,
                    skipped: false,
                    note: false,
                    action: StepAction::TightenDataDir {
                        path: data_dir.to_path_buf(),
                    },
                }
            } else {
                PlanStep {
                    id: StepId::DataDir,
                    description: format!("The data folder is private to you ({}).", data_dir.display()),
                    done: true,
                    skipped: false,
                    note: false,
                    action: StepAction::NoOp,
                }
            }
        }
    }
}

fn systemd_unit_name_from_path(unit_path: &Path) -> String {
    unit_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(SYSTEMD_UNIT_NAME)
        .to_string()
}

fn launchd_label_from_path(unit_path: &Path) -> String {
    unit_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(LAUNCHD_LABEL)
        .to_string()
}

fn plan_autostart(
    host: &dyn SetupHost,
    platform: Platform,
    home: &Path,
    opts: &SetupOptions,
) -> PlanStep {
    if !opts.install_autostart {
        return PlanStep {
            id: StepId::AutoStart,
            description: "Starting Eva with this computer was not requested (--no-autostart)."
                .to_string(),
            done: false,
            skipped: true,
            note: false,
            action: StepAction::NoOp,
        };
    }

    match platform {
        Platform::Linux => {
            let default_path = systemd_unit_path_for(home, SYSTEMD_UNIT_NAME);
            let expected = render_systemd_unit(&opts.daemon_bin, &opts.data_dir);
            if !host.exists(&default_path) {
                return PlanStep {
                    id: StepId::AutoStart,
                    description: format!(
                        "Eva will start with this computer via a systemd user unit at {}.",
                        default_path.display()
                    ),
                    done: false,
                    skipped: false,
                    note: false,
                    action: StepAction::InstallAutoStart {
                        unit_path: default_path,
                        daemon_bin: opts.daemon_bin.clone(),
                        data_dir: opts.data_dir.clone(),
                    },
                };
            }
            let existing = host.read_to_string(&default_path).unwrap_or_default();
            let target = parse_systemd_unit_target(&existing);
            if existing == expected || target.matches_both(&opts.daemon_bin, &opts.data_dir) {
                return PlanStep {
                    id: StepId::AutoStart,
                    description: format!(
                        "Eva is already set to start with this computer via systemd ({}).",
                        default_path.display()
                    ),
                    done: true,
                    skipped: false,
                    note: false,
                    action: StepAction::NoOp,
                };
            }

            // Default unit belongs to another data folder or another eva-d binary: never overwrite it.
            let derived_name = derived_systemd_unit_name(&opts.data_dir);
            let derived_path = systemd_unit_path_for(home, &derived_name);
            if host.exists(&derived_path) {
                let derived_raw = host.read_to_string(&derived_path).unwrap_or_default();
                let derived_target = parse_systemd_unit_target(&derived_raw);
                if derived_raw == expected
                    || derived_target.matches_both(&opts.daemon_bin, &opts.data_dir)
                {
                    return PlanStep {
                        id: StepId::AutoStart,
                        description: format!(
                            "Another copy of Eva uses {}; this data folder is already set to start via {}.",
                            default_path.display(),
                            derived_path.display()
                        ),
                        done: true,
                        skipped: false,
                        note: false,
                        action: StepAction::NoOp,
                    };
                }
                return PlanStep {
                    id: StepId::AutoStart,
                    description: format!(
                        "Existing start-up units at {} and {} belong to another copy or binary and will not be overwritten.",
                        default_path.display(),
                        derived_path.display()
                    ),
                    done: false,
                    skipped: false,
                    note: true,
                    action: StepAction::NoOp,
                };
            }

            PlanStep {
                id: StepId::AutoStart,
                description: format!(
                    "Another copy of Eva already uses {} (for a different data folder or binary), so it will not be touched. Eva will install a separate systemd user unit at {}.",
                    default_path.display(),
                    derived_path.display()
                ),
                done: false,
                skipped: false,
                note: false,
                action: StepAction::InstallAutoStart {
                    unit_path: derived_path,
                    daemon_bin: opts.daemon_bin.clone(),
                    data_dir: opts.data_dir.clone(),
                },
            }
        }
        Platform::MacOs => {
            let default_path = launchd_plist_path_for(home, LAUNCHD_LABEL);
            let expected =
                render_launchd_plist_with_label(LAUNCHD_LABEL, &opts.daemon_bin, &opts.data_dir);
            if !host.exists(&default_path) {
                return PlanStep {
                    id: StepId::AutoStart,
                    description: format!(
                        "Eva will start with this computer via a launchd agent at {}.",
                        default_path.display()
                    ),
                    done: false,
                    skipped: false,
                    note: false,
                    action: StepAction::InstallAutoStart {
                        unit_path: default_path,
                        daemon_bin: opts.daemon_bin.clone(),
                        data_dir: opts.data_dir.clone(),
                    },
                };
            }
            let existing = host.read_to_string(&default_path).unwrap_or_default();
            let target = parse_launchd_plist_target(&existing);
            if existing == expected || target.matches_both(&opts.daemon_bin, &opts.data_dir) {
                return PlanStep {
                    id: StepId::AutoStart,
                    description: format!(
                        "Eva is already set to start with this computer via launchd ({}).",
                        default_path.display()
                    ),
                    done: true,
                    skipped: false,
                    note: false,
                    action: StepAction::NoOp,
                };
            }

            let derived_label = derived_launchd_label(&opts.data_dir);
            let derived_path = launchd_plist_path_for(home, &derived_label);
            let derived_expected = render_launchd_plist_with_label(
                &derived_label,
                &opts.daemon_bin,
                &opts.data_dir,
            );
            if host.exists(&derived_path) {
                let derived_raw = host.read_to_string(&derived_path).unwrap_or_default();
                let derived_target = parse_launchd_plist_target(&derived_raw);
                if derived_raw == derived_expected
                    || derived_target.matches_both(&opts.daemon_bin, &opts.data_dir)
                {
                    return PlanStep {
                        id: StepId::AutoStart,
                        description: format!(
                            "Another copy of Eva uses {}; this data folder is already set to start via {}.",
                            default_path.display(),
                            derived_path.display()
                        ),
                        done: true,
                        skipped: false,
                        note: false,
                        action: StepAction::NoOp,
                    };
                }
                return PlanStep {
                    id: StepId::AutoStart,
                    description: format!(
                        "Existing start-up agents at {} and {} belong to another copy or binary and will not be overwritten.",
                        default_path.display(),
                        derived_path.display()
                    ),
                    done: false,
                    skipped: false,
                    note: true,
                    action: StepAction::NoOp,
                };
            }

            PlanStep {
                id: StepId::AutoStart,
                description: format!(
                    "Another copy of Eva already uses {} (for a different data folder or binary), so it will not be touched. Eva will install a separate launchd agent at {}.",
                    default_path.display(),
                    derived_path.display()
                ),
                done: false,
                skipped: false,
                note: false,
                action: StepAction::InstallAutoStart {
                    unit_path: derived_path,
                    daemon_bin: opts.daemon_bin.clone(),
                    data_dir: opts.data_dir.clone(),
                },
            }
        }
        Platform::Windows => {
            let Some(default_target) = query_windows_task(host, WINDOWS_TASK_NAME) else {
                return PlanStep {
                    id: StepId::AutoStart,
                    description: format!(
                        "Eva will start with this computer via a per-user Windows scheduled task at sign-in ({WINDOWS_TASK_NAME})."
                    ),
                    done: false,
                    skipped: false,
                    note: false,
                    action: StepAction::InstallWindowsTask {
                        task_name: WINDOWS_TASK_NAME.to_string(),
                        daemon_bin: opts.daemon_bin.clone(),
                        data_dir: opts.data_dir.clone(),
                    },
                };
            };

            let uninspectable =
                default_target.data_dir.is_none() && default_target.daemon_bin.is_none();
            if uninspectable || default_target.matches_both(&opts.daemon_bin, &opts.data_dir) {
                return PlanStep {
                    id: StepId::AutoStart,
                    description: format!(
                        "Eva is already set to start with this computer via the Windows scheduled task ({WINDOWS_TASK_NAME})."
                    ),
                    done: true,
                    skipped: false,
                    note: false,
                    action: StepAction::NoOp,
                };
            }

            let derived_name = derived_windows_task_name(&opts.data_dir);
            if let Some(derived_target) = query_windows_task(host, &derived_name) {
                if derived_target.matches_both(&opts.daemon_bin, &opts.data_dir) {
                    return PlanStep {
                        id: StepId::AutoStart,
                        description: format!(
                            "Another copy of Eva uses {WINDOWS_TASK_NAME}; this data folder is already set to start via {derived_name}."
                        ),
                        done: true,
                        skipped: false,
                        note: false,
                        action: StepAction::NoOp,
                    };
                }
                return PlanStep {
                    id: StepId::AutoStart,
                    description: format!(
                        "Existing Windows scheduled tasks ({WINDOWS_TASK_NAME} and {derived_name}) belong to another copy or binary and will not be overwritten."
                    ),
                    done: false,
                    skipped: false,
                    note: true,
                    action: StepAction::NoOp,
                };
            }

            PlanStep {
                id: StepId::AutoStart,
                description: format!(
                    "Another copy of Eva already uses the Windows scheduled task ({WINDOWS_TASK_NAME}) for a different data folder or binary, so it will not be touched. Eva will register a separate task ({derived_name})."
                ),
                done: false,
                skipped: false,
                note: false,
                action: StepAction::InstallWindowsTask {
                    task_name: derived_name,
                    daemon_bin: opts.daemon_bin.clone(),
                    data_dir: opts.data_dir.clone(),
                },
            }
        }
    }
}

/// Work out a plan to remove the start-up unit and, only when asked explicitly, the data folder.
///
/// The configuration file and sign-in token are never removed unless `opts.remove_data_dir` is `true`.
pub fn plan_uninstall(host: &dyn SetupHost, opts: &UninstallOptions) -> SetupPlan {
    let platform = host.platform();
    let home = host.home_dir();
    let mut steps = Vec::with_capacity(2);

    // Step 1: Remove start-up unit (only if it belongs to opts.data_dir)
    let remove_autostart = match platform {
        Platform::Linux => {
            let default_path = systemd_unit_path_for(&home, SYSTEMD_UNIT_NAME);
            let derived_name = derived_systemd_unit_name(&opts.data_dir);
            let derived_path = systemd_unit_path_for(&home, &derived_name);
            let default_exists = host.exists(&default_path);
            let default_owned = default_exists
                && host
                    .read_to_string(&default_path)
                    .map(|raw| parse_systemd_unit_target(&raw).matches_data_dir(&opts.data_dir))
                    .unwrap_or(false);
            let derived_owned = host.exists(&derived_path)
                && host
                    .read_to_string(&derived_path)
                    .map(|raw| parse_systemd_unit_target(&raw).matches_data_dir(&opts.data_dir))
                    .unwrap_or(false);

            if default_owned {
                PlanStep {
                    id: StepId::RemoveAutoStart,
                    description: format!(
                        "Disable and remove the systemd user unit at {}.",
                        default_path.display()
                    ),
                    done: false,
                    skipped: false,
                    note: false,
                    action: StepAction::RemoveAutoStart {
                        unit_path: default_path,
                        data_dir: Some(opts.data_dir.clone()),
                    },
                }
            } else if derived_owned {
                PlanStep {
                    id: StepId::RemoveAutoStart,
                    description: format!(
                        "Disable and remove the systemd user unit at {}.",
                        derived_path.display()
                    ),
                    done: false,
                    skipped: false,
                    note: false,
                    action: StepAction::RemoveAutoStart {
                        unit_path: derived_path,
                        data_dir: Some(opts.data_dir.clone()),
                    },
                }
            } else if default_exists {
                PlanStep {
                    id: StepId::RemoveAutoStart,
                    description: format!(
                        "The systemd user unit at {} belongs to a different data folder and will not be touched; no start-up unit was found for {}.",
                        default_path.display(),
                        opts.data_dir.display()
                    ),
                    done: false,
                    skipped: false,
                    note: true,
                    action: StepAction::NoOp,
                }
            } else {
                PlanStep {
                    id: StepId::RemoveAutoStart,
                    description: format!(
                        "No systemd user unit found at {}.",
                        default_path.display()
                    ),
                    done: true,
                    skipped: false,
                    note: false,
                    action: StepAction::NoOp,
                }
            }
        }
        Platform::MacOs => {
            let default_path = launchd_plist_path_for(&home, LAUNCHD_LABEL);
            let derived_label = derived_launchd_label(&opts.data_dir);
            let derived_path = launchd_plist_path_for(&home, &derived_label);
            let default_exists = host.exists(&default_path);
            let default_owned = default_exists
                && host
                    .read_to_string(&default_path)
                    .map(|raw| parse_launchd_plist_target(&raw).matches_data_dir(&opts.data_dir))
                    .unwrap_or(false);
            let derived_owned = host.exists(&derived_path)
                && host
                    .read_to_string(&derived_path)
                    .map(|raw| parse_launchd_plist_target(&raw).matches_data_dir(&opts.data_dir))
                    .unwrap_or(false);

            if default_owned {
                PlanStep {
                    id: StepId::RemoveAutoStart,
                    description: format!(
                        "Unload and remove the launchd agent at {}.",
                        default_path.display()
                    ),
                    done: false,
                    skipped: false,
                    note: false,
                    action: StepAction::RemoveAutoStart {
                        unit_path: default_path,
                        data_dir: Some(opts.data_dir.clone()),
                    },
                }
            } else if derived_owned {
                PlanStep {
                    id: StepId::RemoveAutoStart,
                    description: format!(
                        "Unload and remove the launchd agent at {}.",
                        derived_path.display()
                    ),
                    done: false,
                    skipped: false,
                    note: false,
                    action: StepAction::RemoveAutoStart {
                        unit_path: derived_path,
                        data_dir: Some(opts.data_dir.clone()),
                    },
                }
            } else if default_exists {
                PlanStep {
                    id: StepId::RemoveAutoStart,
                    description: format!(
                        "The launchd agent at {} belongs to a different data folder and will not be touched; no start-up unit was found for {}.",
                        default_path.display(),
                        opts.data_dir.display()
                    ),
                    done: false,
                    skipped: false,
                    note: true,
                    action: StepAction::NoOp,
                }
            } else {
                PlanStep {
                    id: StepId::RemoveAutoStart,
                    description: format!(
                        "No launchd agent found at {}.",
                        default_path.display()
                    ),
                    done: true,
                    skipped: false,
                    note: false,
                    action: StepAction::NoOp,
                }
            }
        }
        Platform::Windows => {
            let default_target = query_windows_task(host, WINDOWS_TASK_NAME);
            let default_owned = default_target.as_ref().is_some_and(|t| {
                (t.data_dir.is_none() && t.daemon_bin.is_none())
                    || t.matches_data_dir(&opts.data_dir)
            });
            if default_owned {
                PlanStep {
                    id: StepId::RemoveAutoStart,
                    description: format!(
                        "Remove the per-user Windows sign-in scheduled task ({WINDOWS_TASK_NAME})."
                    ),
                    done: false,
                    skipped: false,
                    note: false,
                    action: StepAction::RemoveWindowsTask {
                        task_name: WINDOWS_TASK_NAME.to_string(),
                        data_dir: Some(opts.data_dir.clone()),
                    },
                }
            } else {
                let derived_name = derived_windows_task_name(&opts.data_dir);
                let derived_owned = query_windows_task(host, &derived_name)
                    .is_some_and(|t| t.matches_data_dir(&opts.data_dir));
                if derived_owned {
                    PlanStep {
                        id: StepId::RemoveAutoStart,
                        description: format!(
                            "Remove the per-user Windows sign-in scheduled task ({derived_name})."
                        ),
                        done: false,
                        skipped: false,
                    note: false,
                        action: StepAction::RemoveWindowsTask {
                            task_name: derived_name,
                            data_dir: Some(opts.data_dir.clone()),
                        },
                    }
                } else if default_target.is_some() {
                    PlanStep {
                        id: StepId::RemoveAutoStart,
                        description: format!(
                            "The Windows scheduled task ({WINDOWS_TASK_NAME}) belongs to a different data folder and will not be touched; no scheduled task was found for {}.",
                            opts.data_dir.display()
                        ),
                        done: false,
                        skipped: false,
                        note: true,
                    action: StepAction::NoOp,
                    }
                } else {
                    PlanStep {
                        id: StepId::RemoveAutoStart,
                        description: format!(
                            "No per-user Windows sign-in scheduled task ({WINDOWS_TASK_NAME}) found."
                        ),
                        done: true,
                        skipped: false,
                        note: false,
                        action: StepAction::NoOp,
                    }
                }
            }
        }
    };
    steps.push(remove_autostart);

    // Step 2: Data folder (only when explicitly requested)
    let remove_data = if !opts.remove_data_dir {
        PlanStep {
            id: StepId::RemoveDataDir,
            description: format!(
                "Keep the data folder at {}, including its configuration file and sign-in token.",
                opts.data_dir.display()
            ),
            done: false,
            skipped: false,
            note: true,
            action: StepAction::NoOp,
        }
    } else if !host.exists(&opts.data_dir) {
        PlanStep {
            id: StepId::RemoveDataDir,
            description: format!(
                "Data folder at {} is already absent.",
                opts.data_dir.display()
            ),
            done: true,
            skipped: false,
            note: false,
            action: StepAction::NoOp,
        }
    } else {
        PlanStep {
            id: StepId::RemoveDataDir,
            description: format!(
                "Remove the data folder at {}, including its configuration file and sign-in token.",
                opts.data_dir.display()
            ),
            done: false,
            skipped: false,
            note: false,
            action: StepAction::RemoveDataDir {
                path: opts.data_dir.clone(),
            },
        }
    };
    steps.push(remove_data);

    SetupPlan {
        platform,
        steps,
        freehand: None,
        harnesses: Vec::new(),
    }
}

/// Apply a [`SetupPlan`] step by step against `host`, reporting each step's result.
pub fn apply(host: &dyn SetupHost, plan: &SetupPlan) -> ApplyReport {
    let mut results = Vec::with_capacity(plan.steps.len());
    for step in &plan.steps {
        let res = apply_step(host, plan.platform, step);
        results.push(res);
    }
    ApplyReport { results }
}

fn apply_step(host: &dyn SetupHost, platform: Platform, step: &PlanStep) -> StepResult {
    if step.skipped {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Skipped,
            detail: step.description.clone(),
            doctor_rows: None,
        };
    }

    if step.note {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Note,
            detail: step.description.clone(),
            doctor_rows: None,
        };
    }

    if step.done {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::AlreadyDone,
            detail: step.description.clone(),
            doctor_rows: None,
        };
    }

    match &step.action {
        StepAction::NoOp => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::AlreadyDone,
            detail: step.description.clone(),
            doctor_rows: None,
        },
        StepAction::CreateDataDir { path } => apply_create_data_dir(host, platform, step, path),
        StepAction::TightenDataDir { path } => apply_tighten_data_dir(host, platform, step, path),
        StepAction::WriteDefaultConfig {
            path,
            local_model,
            port,
            chat_engine,
            freehand,
        } => apply_write_config(
            host,
            step,
            path,
            local_model.as_ref(),
            *port,
            *chat_engine,
            freehand.as_ref(),
        ),
        StepAction::UpdateConfig {
            path,
            port,
            chat_engine,
        } => apply_update_config(host, step, path, *port, *chat_engine),
        StepAction::CreateAuthToken { path } => apply_create_token(host, platform, step, path),
        StepAction::InstallAutoStart {
            unit_path,
            daemon_bin,
            data_dir,
        } => apply_install_autostart(host, platform, step, unit_path, daemon_bin, data_dir),
        StepAction::InstallWindowsTask {
            task_name,
            daemon_bin,
            data_dir,
        } => apply_install_windows_task(host, step, task_name, daemon_bin, data_dir),
        StepAction::WindowsAutoStartNotBuilt { .. } => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::NotSupported,
            detail: "Automatic start-up via a per-user Windows scheduled task at sign-in is not built yet; start eva-d manually or create a sign-in task yourself.".to_string(),
            doctor_rows: None,
        },
        StepAction::RemoveAutoStart {
            unit_path,
            data_dir,
        } => apply_remove_autostart(host, platform, step, unit_path, data_dir.as_deref()),
        StepAction::RemoveWindowsTask {
            task_name,
            data_dir,
        } => apply_remove_windows_task(host, step, task_name, data_dir.as_deref()),
        StepAction::WindowsRemoveAutoStartNotBuilt => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::NotSupported,
            detail: "Removing a per-user Windows sign-in scheduled task is not built yet.".to_string(),
            doctor_rows: None,
        },
        StepAction::RemoveDataDir { path } => apply_remove_data_dir(host, step, path),
        StepAction::RunDoctor => apply_run_doctor(host, step),
    }
}

fn apply_create_data_dir(
    host: &dyn SetupHost,
    platform: Platform,
    step: &PlanStep,
    path: &Path,
) -> StepResult {
    if host.is_dir(path) {
        let already_tight = match platform {
            Platform::Windows => true,
            Platform::Linux | Platform::MacOs => host
                .path_mode(path)
                .ok()
                .flatten()
                .map(|m| (m & 0o077) == 0)
                .unwrap_or(false),
        };
        if already_tight {
            return StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::AlreadyDone,
                detail: format!("Data folder at {} already exists.", path.display()),
                doctor_rows: None,
            };
        }
    }

    let owner_only = platform != Platform::Windows;
    match host.create_dir_all(path, owner_only) {
        Ok(()) => {
            let detail = match platform {
                Platform::Windows => format!(
                    "Created data folder at {} (inherits the user profile's protection).",
                    path.display()
                ),
                Platform::Linux | Platform::MacOs => format!(
                    "Created owner-only data folder at {} (mode 700).",
                    path.display()
                ),
            };
            StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::Applied,
                detail,
                doctor_rows: None,
            }
        }
        Err(e) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!("Could not create data folder at {}: {e}", path.display()),
            doctor_rows: None,
        },
    }
}

fn apply_tighten_data_dir(
    host: &dyn SetupHost,
    platform: Platform,
    step: &PlanStep,
    path: &Path,
) -> StepResult {
    if platform == Platform::Windows {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::AlreadyDone,
            detail: format!(
                "Data folder at {} inherits the user profile's protection on Windows.",
                path.display()
            ),
            doctor_rows: None,
        };
    }

    if let Ok(Some(mode)) = host.path_mode(path) {
        if (mode & 0o077) == 0 {
            return StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::AlreadyDone,
                detail: format!(
                    "Data folder at {} is already owner-only (mode {:03o}).",
                    path.display(),
                    mode
                ),
                doctor_rows: None,
            };
        }
    }

    match host.set_mode(path, 0o700) {
        Ok(()) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Applied,
            detail: format!(
                "Tightened permissions on {} to owner-only (mode 700).",
                path.display()
            ),
            doctor_rows: None,
        },
        Err(e) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!("Could not tighten permissions on {}: {e}", path.display()),
            doctor_rows: None,
        },
    }
}

fn apply_write_config(
    host: &dyn SetupHost,
    step: &PlanStep,
    path: &Path,
    local_model: Option<&LocalModelChoice>,
    port: u16,
    chat_engine: ChatEngineChoice,
    freehand: Option<&FreehandConfigOptions>,
) -> StepResult {
    // Defensive guard: never overwrite an existing configuration file even on re-apply.
    if host.exists(path) {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::AlreadyDone,
            detail: format!(
                "Kept existing configuration file at {} (not overwritten).",
                path.display()
            ),
            doctor_rows: None,
        };
    }

    let content = render_config_with_options(local_model, port, chat_engine, freehand);
    match host.write_file(path, &content, false) {
        Ok(()) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Applied,
            detail: format!("Wrote default configuration to {}.", path.display()),
            doctor_rows: None,
        },
        Err(e) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!("Could not write configuration to {}: {e}", path.display()),
            doctor_rows: None,
        },
    }
}

fn apply_update_config(
    host: &dyn SetupHost,
    step: &PlanStep,
    path: &Path,
    port: Option<u16>,
    chat_engine: Option<ChatEngineChoice>,
) -> StepResult {
    let raw = match host.read_to_string(path) {
        Ok(raw) => raw,
        Err(e) => {
            return StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::Failed,
                detail: format!("Could not read configuration at {}: {e}", path.display()),
                doctor_rows: None,
            };
        }
    };
    let Some(updated) = merge_missing_config(&raw, port, chat_engine) else {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::AlreadyDone,
            detail: format!("Kept existing configuration file at {}.", path.display()),
            doctor_rows: None,
        };
    };
    match host.write_file(path, &updated, false) {
        Ok(()) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Applied,
            detail: format!("Added missing defaults to {}.", path.display()),
            doctor_rows: None,
        },
        Err(e) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!("Could not update configuration at {}: {e}", path.display()),
            doctor_rows: None,
        },
    }
}

fn merge_missing_config(
    raw: &str,
    port: Option<u16>,
    chat_engine: Option<ChatEngineChoice>,
) -> Option<String> {
    let facts = eva_doctor::settings::inspect_config(raw)?;
    let add_engine = chat_engine.filter(|_| !facts.has_chat_engine);
    let add_port = port.filter(|_| facts.bind.is_none());
    if add_engine.is_none() && add_port.is_none() {
        return None;
    }

    let mut out = raw.to_string();
    if let Some(engine) = add_engine {
        let line = format!("chat_engine = \"{}\"\n", engine.as_str());
        out = if out.is_empty() {
            line
        } else if out.starts_with('[') {
            format!("{line}\n{out}")
        } else {
            format!("{line}{out}")
        };
    }
    if let Some(p) = add_port {
        let bind_line = format!("bind = \"{DEFAULT_BIND_HOST}:{p}\"");
        if let Some(updated) = insert_under_server_header(&out, &bind_line) {
            out = updated;
        } else if facts.has_server_table {
            let dotted = format!("server.{bind_line}\n");
            out = if out.starts_with('[') {
                format!("{dotted}\n{out}")
            } else {
                format!("{dotted}{out}")
            };
        } else {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("[server]\n{bind_line}\nlocal_socket = true\n"));
        }
    }
    Some(out)
}

fn insert_under_server_header(raw: &str, line: &str) -> Option<String> {
    let mut offset = 0usize;
    for chunk in raw.split_inclusive('\n') {
        let header = chunk.split('#').next().unwrap_or("").trim();
        offset += chunk.len();
        if header == "[server]" {
            let mut out = String::with_capacity(raw.len() + line.len() + 2);
            out.push_str(&raw[..offset]);
            if !chunk.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(line);
            out.push('\n');
            out.push_str(&raw[offset..]);
            return Some(out);
        }
    }
    None
}

fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn apply_create_token(
    host: &dyn SetupHost,
    platform: Platform,
    step: &PlanStep,
    path: &Path,
) -> StepResult {
    // Defensive guard: never overwrite an existing sign-in token file.
    if host.exists(path) {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::AlreadyDone,
            detail: format!(
                "Kept existing sign-in token file at {} (not overwritten).",
                path.display()
            ),
            doctor_rows: None,
        };
    }

    let mut raw = [0u8; TOKEN_BYTES];
    if let Err(err) = host.random_bytes(&mut raw) {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!("Could not generate sign-in token: {err}"),
            doctor_rows: None,
        };
    }

    // Keep the encoded token scoped strictly to this write; never include it in any result or error.
    let write_res = {
        let token = encode_hex_lower(&raw);
        let content = format!("{TOKEN_ENV_KEY}={token}\n");
        let owner_only = platform != Platform::Windows;
        host.write_file(path, &content, owner_only)
    };

    match write_res {
        Ok(()) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Applied,
            detail: format!("Stored a new random sign-in token at {}.", path.display()),
            doctor_rows: None,
        },
        Err(e) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!(
                "Could not write sign-in token file at {}: {e}",
                path.display()
            ),
            doctor_rows: None,
        },
    }
}

fn apply_install_autostart(
    host: &dyn SetupHost,
    platform: Platform,
    step: &PlanStep,
    unit_path: &Path,
    daemon_bin: &Path,
    data_dir: &Path,
) -> StepResult {
    let rendered = match platform {
        Platform::Linux => render_systemd_unit(daemon_bin, data_dir),
        Platform::MacOs => {
            let label = launchd_label_from_path(unit_path);
            render_launchd_plist_with_label(&label, daemon_bin, data_dir)
        }
        Platform::Windows => {
            return StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::NotSupported,
                detail: "Automatic start-up via a per-user Windows scheduled task at sign-in is not built yet.".to_string(),
                doctor_rows: None,
            };
        }
    };

    if host.exists(unit_path) {
        let existing = host.read_to_string(unit_path).unwrap_or_default();
        if existing == rendered {
            return StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::AlreadyDone,
                detail: format!(
                    "Start-up unit at {} is already installed and up to date.",
                    unit_path.display()
                ),
                doctor_rows: None,
            };
        }
        let target = match platform {
            Platform::Linux => parse_systemd_unit_target(&existing),
            Platform::MacOs => parse_launchd_plist_target(&existing),
            Platform::Windows => unreachable!("handled above"),
        };
        if !target.matches_both(daemon_bin, data_dir) {
            return StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::Failed,
                detail: format!(
                    "Refused to overwrite start-up unit at {} because it belongs to a different data folder or eva-d binary.",
                    unit_path.display()
                ),
                doctor_rows: None,
            };
        }
    }

    if let Err(e) = host.write_file(unit_path, &rendered, false) {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!(
                "Could not write start-up unit to {}: {e}",
                unit_path.display()
            ),
            doctor_rows: None,
        };
    }

    match platform {
        Platform::Linux => {
            let unit_name = systemd_unit_name_from_path(unit_path);
            if let Err(msg) = run_checked(host, "systemctl", &["--user", "daemon-reload"]) {
                return StepResult {
                    id: step.id,
                    description: step.description.clone(),
                    outcome: StepOutcome::Failed,
                    detail: format!(
                        "Wrote {}, but reloading systemd failed: {msg}",
                        unit_path.display()
                    ),
                    doctor_rows: None,
                };
            }
            if let Err(msg) =
                run_checked(host, "systemctl", &["--user", "enable", &unit_name])
            {
                return StepResult {
                    id: step.id,
                    description: step.description.clone(),
                    outcome: StepOutcome::Failed,
                    detail: format!(
                        "Wrote {}, but enabling {unit_name} failed: {msg}",
                        unit_path.display(),
                    ),
                    doctor_rows: None,
                };
            }
            StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::Applied,
                detail: format!(
                    "Installed and enabled systemd user unit at {}.",
                    unit_path.display()
                ),
                doctor_rows: None,
            }
        }
        Platform::MacOs => {
            let path_str = unit_path.to_string_lossy();
            if let Err(msg) = run_checked(host, "launchctl", &["load", "-w", &path_str]) {
                return StepResult {
                    id: step.id,
                    description: step.description.clone(),
                    outcome: StepOutcome::Failed,
                    detail: format!(
                        "Wrote {}, but loading launchd agent failed: {msg}",
                        unit_path.display()
                    ),
                    doctor_rows: None,
                };
            }
            StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::Applied,
                detail: format!("Installed and loaded launchd agent at {}.", unit_path.display()),
                doctor_rows: None,
            }
        }
        Platform::Windows => unreachable!("handled above"),
    }
}

fn apply_remove_autostart(
    host: &dyn SetupHost,
    platform: Platform,
    step: &PlanStep,
    unit_path: &Path,
    expected_data_dir: Option<&Path>,
) -> StepResult {
    if !host.exists(unit_path) {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::AlreadyDone,
            detail: format!("Start-up unit at {} is already absent.", unit_path.display()),
            doctor_rows: None,
        };
    }

    if let Some(expected_dir) = expected_data_dir {
        let existing = host.read_to_string(unit_path).unwrap_or_default();
        let owned = match platform {
            Platform::Linux => parse_systemd_unit_target(&existing).matches_data_dir(expected_dir),
            Platform::MacOs => parse_launchd_plist_target(&existing).matches_data_dir(expected_dir),
            Platform::Windows => false,
        };
        if !owned {
            return StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::Failed,
                detail: format!(
                    "Refused to remove start-up unit at {} because it belongs to a different data folder.",
                    unit_path.display()
                ),
                doctor_rows: None,
            };
        }
    }

    match platform {
        Platform::Linux => {
            let unit_name = systemd_unit_name_from_path(unit_path);
            if let Err(msg) =
                run_checked(host, "systemctl", &["--user", "disable", &unit_name])
            {
                return StepResult {
                    id: step.id,
                    description: step.description.clone(),
                    outcome: StepOutcome::Failed,
                    detail: format!("Could not disable {unit_name}: {msg}"),
                    doctor_rows: None,
                };
            }
            if let Err(e) = host.remove_file(unit_path) {
                return StepResult {
                    id: step.id,
                    description: step.description.clone(),
                    outcome: StepOutcome::Failed,
                    detail: format!(
                        "Disabled {unit_name}, but could not remove {}: {e}",
                        unit_path.display()
                    ),
                    doctor_rows: None,
                };
            }
            if let Err(msg) = run_checked(host, "systemctl", &["--user", "daemon-reload"]) {
                return StepResult {
                    id: step.id,
                    description: step.description.clone(),
                    outcome: StepOutcome::Failed,
                    detail: format!(
                        "Removed {}, but reloading systemd failed: {msg}",
                        unit_path.display()
                    ),
                    doctor_rows: None,
                };
            }
            StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::Applied,
                detail: format!(
                    "Disabled and removed systemd user unit at {}.",
                    unit_path.display()
                ),
                doctor_rows: None,
            }
        }
        Platform::MacOs => {
            let path_str = unit_path.to_string_lossy();
            if let Err(msg) = run_checked(host, "launchctl", &["unload", "-w", &path_str]) {
                return StepResult {
                    id: step.id,
                    description: step.description.clone(),
                    outcome: StepOutcome::Failed,
                    detail: format!(
                        "Could not unload launchd agent {}: {msg}",
                        unit_path.display()
                    ),
                    doctor_rows: None,
                };
            }
            if let Err(e) = host.remove_file(unit_path) {
                return StepResult {
                    id: step.id,
                    description: step.description.clone(),
                    outcome: StepOutcome::Failed,
                    detail: format!(
                        "Unloaded launchd agent, but could not remove {}: {e}",
                        unit_path.display()
                    ),
                    doctor_rows: None,
                };
            }
            StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::Applied,
                detail: format!("Unloaded and removed launchd agent at {}.", unit_path.display()),
                doctor_rows: None,
            }
        }
        Platform::Windows => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::NotSupported,
            detail: "Removing a per-user Windows sign-in scheduled task is not built yet.".to_string(),
            doctor_rows: None,
        },
    }
}

fn apply_remove_data_dir(host: &dyn SetupHost, step: &PlanStep, path: &Path) -> StepResult {
    if !host.exists(path) {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::AlreadyDone,
            detail: format!("Data folder at {} is already absent.", path.display()),
            doctor_rows: None,
        };
    }

    match host.remove_dir_all(path) {
        Ok(()) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Applied,
            detail: format!("Removed data folder at {}.", path.display()),
            doctor_rows: None,
        },
        Err(e) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!("Could not remove data folder at {}: {e}", path.display()),
            doctor_rows: None,
        },
    }
}

fn apply_run_doctor(host: &dyn SetupHost, step: &PlanStep) -> StepResult {
    match host.run_doctor() {
        Ok(rows) => {
            let counts = eva_doctor::counts(&rows);
            let detail = if counts.warn == 0 && counts.fail == 0 {
                format!("All {} environment checks passed.", rows.len())
            } else {
                format!(
                    "Checked {} items: {} ok, {} warning(s), {} failed, {} skipped.",
                    rows.len(),
                    counts.ok,
                    counts.warn,
                    counts.fail,
                    counts.skip
                )
            };
            StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::Applied,
                detail,
                doctor_rows: Some(rows),
            }
        }
        Err(e) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!("Environment check failed to run: {e}"),
            doctor_rows: None,
        },
    }
}

fn apply_install_windows_task(
    host: &dyn SetupHost,
    step: &PlanStep,
    task_name: &str,
    daemon_bin: &Path,
    data_dir: &Path,
) -> StepResult {
    if let Some(existing) = query_windows_task(host, task_name) {
        let uninspectable = existing.data_dir.is_none() && existing.daemon_bin.is_none();
        if uninspectable || existing.matches_both(daemon_bin, data_dir) {
            return StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::AlreadyDone,
                detail: format!(
                    "Windows sign-in scheduled task ({task_name}) is already registered."
                ),
                doctor_rows: None,
            };
        }
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!(
                "Refused to overwrite Windows sign-in scheduled task ({task_name}) because it belongs to a different data folder or eva-d binary."
            ),
            doctor_rows: None,
        };
    }

    let owned = windows_create_task_args_for(task_name, daemon_bin, data_dir);
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    match run_checked(host, "schtasks", &refs) {
        Ok(()) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Applied,
            detail: format!(
                "Registered per-user Windows sign-in scheduled task ({task_name})."
            ),
            doctor_rows: None,
        },
        Err(msg) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!(
                "Could not register Windows sign-in scheduled task ({task_name}): {msg}"
            ),
            doctor_rows: None,
        },
    }
}

fn apply_remove_windows_task(
    host: &dyn SetupHost,
    step: &PlanStep,
    task_name: &str,
    expected_data_dir: Option<&Path>,
) -> StepResult {
    let Some(existing) = query_windows_task(host, task_name) else {
        return StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::AlreadyDone,
            detail: format!("Windows sign-in scheduled task ({task_name}) is already absent."),
            doctor_rows: None,
        };
    };

    if let Some(expected_dir) = expected_data_dir {
        let uninspectable = existing.data_dir.is_none() && existing.daemon_bin.is_none();
        if !uninspectable && !existing.matches_data_dir(expected_dir) {
            return StepResult {
                id: step.id,
                description: step.description.clone(),
                outcome: StepOutcome::Failed,
                detail: format!(
                    "Refused to remove Windows sign-in scheduled task ({task_name}) because it belongs to a different data folder."
                ),
                doctor_rows: None,
            };
        }
    }

    let owned = windows_delete_task_args_for(task_name);
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    match run_checked(host, "schtasks", &refs) {
        Ok(()) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Applied,
            detail: format!("Removed per-user Windows sign-in scheduled task ({task_name})."),
            doctor_rows: None,
        },
        Err(msg) => StepResult {
            id: step.id,
            description: step.description.clone(),
            outcome: StepOutcome::Failed,
            detail: format!(
                "Could not remove Windows sign-in scheduled task ({task_name}): {msg}"
            ),
            doctor_rows: None,
        },
    }
}

fn run_checked(host: &dyn SetupHost, program: &str, args: &[&str]) -> Result<(), String> {
    let out = host
        .run_command(program, args)
        .map_err(|e| format!("{program} could not be run: {e}"))?;
    if out.success {
        Ok(())
    } else {
        let stderr = out.stderr.trim();
        if stderr.is_empty() {
            Err(format!(
                "{program} exited with status {:?}",
                out.status_code
            ))
        } else {
            Err(stderr.to_string())
        }
    }
}

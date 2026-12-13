//! HTTP routes exposing `eva-local` inspections under `/api/local/*`.
//!
//! Each route returns the canonical serde JSON shape from `eva-local`, accepts `?fresh=1`
//! to bypass the short-TTL cache, enforces Cloudflare Access when configured, and runs
//! blocking probes on Tokio's blocking pool so slow checks never stall other requests.
//!
//! ## Pack routes and local context
//!
//! - `GET /api/local/packs` (`list_with_context`): inspects configured lanes and passes
//!   [`eva_local::PackSetupContext`] with the first enabled reachable local model server on this
//!   computer (`existing_local_model`) and whether a paid model lane is configured
//!   (`has_paid_lane`). Packs that need a local model report `local_model.status = "existing_server"`
//!   when one already answers, and the paid-chat pack reports `status.state = "ready"` only when a
//!   paid lane is configured.
//! - `GET /api/local/packs/{id}/plan` (`plan_with_context`): accepts optional
//!   `?without_local_model=1` and `?download_own_model=1` (to plan downloading the pack's own model
//!   even when a local server already answers) alongside `?fresh=1`.
//! - `POST /api/local/packs/{id}/setup` (`start_with_context`): accepts JSON body
//!   `{"without_local_model": bool, "download_own_model": bool}` (both default to `false`). When
//!   `download_own_model` is `true`, sets `force_own_model` so the pack downloads its own model
//!   even if a local model server is already answering on this computer.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post, put};
use axum::Router;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::EvaConfig;

/// One tool advertised by a plugin account, together with whether the user has allowed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginToolItem {
    pub name: String,
    pub title: String,
    pub summary: String,
    pub reads_only: bool,
    pub allowed: bool,
}

/// Report returned by `GET /api/local/plugins/{account}/tools` and
/// `POST /api/local/plugins/{account}/tools`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginToolsReport {
    pub checked_at: String,
    pub account_id: String,
    pub plugin_name: String,
    pub reachable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub tools: Vec<PluginToolItem>,
}

/// Strictly local maintenance and version status returned by `GET /api/local/update-status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateStatusReport {
    pub current_version: String,
    pub platform: String,
    pub install_mode: String,
    pub data_dir: String,
    pub config_path: String,
    pub backup_hint: String,
}

/// Build an instant, strictly local [`UpdateStatusReport`] without making any network calls
/// or reading any secrets.
pub fn build_update_status(data_dir: &Path, exe_path: Option<&Path>) -> UpdateStatusReport {
    let install_mode = match exe_path {
        Some(exe)
            if exe
                .parent()
                .map(|dir| dir.join(".eva-installed-files").is_file())
                .unwrap_or(false) =>
        {
            "bundle"
        }
        Some(exe) => {
            let lowered = exe.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
            if lowered.contains("/target/debug/") || lowered.contains("/target/release/") {
                "source"
            } else {
                "cargo"
            }
        }
        None => "cargo",
    };

    let backup_hint = if cfg!(windows) {
        "Run 'eva update --check' for the latest release. install.ps1 keeps *.previous backups beside each binary for instant rollback."
    } else {
        "Run 'eva update --check' for the latest release. install.sh keeps *.previous backups beside each binary for instant rollback."
    };

    UpdateStatusReport {
        current_version: env!("CARGO_PKG_VERSION").to_string(),
        platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
        install_mode: install_mode.to_string(),
        data_dir: data_dir.display().to_string(),
        config_path: data_dir.join("eva.toml").display().to_string(),
        backup_hint: backup_hint.to_string(),
    }
}

/// Request body for `POST /api/local/plugins/accounts`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct CreatePluginAccountInput {
    pub service: String,
    pub label: String,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
    #[serde(default)]
    pub read_only: Option<bool>,
    #[serde(default)]
    pub enabled_harnesses: Option<Vec<String>>,
    #[serde(default)]
    pub allow_read_only_tools: Option<bool>,
}

/// Request body for `PUT /api/local/plugins/accounts/{account}`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct UpdatePluginAccountInput {
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub fields: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub secrets: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub read_only: Option<bool>,
    #[serde(default)]
    pub enabled_harnesses: Option<Vec<String>>,
    #[serde(default)]
    pub enabled_projects: Option<Vec<String>>,
    #[serde(default)]
    pub allowed_tools: Option<Vec<String>>,
}

/// Response body for `POST /api/local/plugins/accounts/{account}/test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginAccountTestReport {
    pub ok: bool,
    pub ready: bool,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools_count: Option<usize>,
}

fn map_plugin_err(e: eva_plugins::Error) -> eva_local::LocalError {
    match e.kind() {
        eva_plugins::ErrorKind::NoAccount => eva_local::LocalError::NotFound(e.to_string()),
        eva_plugins::ErrorKind::NoService
        | eva_plugins::ErrorKind::BadAgent
        | eva_plugins::ErrorKind::Validation => eva_local::LocalError::BadRequest(e.to_string()),
        _ => eva_local::LocalError::from(e),
    }
}

fn set_plugin_probe_timeouts(cfg: &mut eva_mcp::PluginConfig) {
    // On first use, a local launcher such as npx or uvx may need to install
    // the server before it can answer initialize. Keep a bound on each step.
    cfg.timeouts.initialize = match &cfg.transport {
        eva_mcp::TransportConfig::Stdio { .. } => Duration::from_secs(35),
        eva_mcp::TransportConfig::Http { .. } => Duration::from_secs(10),
    };
    cfg.timeouts.list_tools = Duration::from_secs(10);
    cfg.timeouts.shutdown = Duration::from_secs(3);
}

/// Probe one plugin account's tools using an injected [`eva_plugins::PluginStore`] and
/// [`eva_plugins::ProgramLookup`], closing the MCP server immediately after listing tools.
pub fn probe_plugin_tools_with_store<V: eva_plugins::Vault>(
    store: &eva_plugins::PluginStore<V>,
    account_id: &str,
    programs: &dyn eva_plugins::ProgramLookup,
) -> Result<PluginToolsReport, eva_local::LocalError> {
    let acct = store.find_account_any(account_id).map_err(map_plugin_err)?;

    let checked_at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let plugin_name = acct.service_label.clone();
    let allowed_set: BTreeSet<String> = acct.allowed_tools.iter().cloned().collect();

    let mut cfg = match store.mcp_config(&acct.id, programs) {
        Ok(c) => c,
        Err(e) => {
            return Ok(PluginToolsReport {
                checked_at,
                account_id: acct.id,
                plugin_name,
                reachable: false,
                error: Some(e.to_string()),
                tools: Vec::new(),
            });
        }
    };

    set_plugin_probe_timeouts(&mut cfg);

    let client = match eva_mcp::McpClient::connect(&cfg) {
        Ok(c) => c,
        Err(e) => {
            return Ok(PluginToolsReport {
                checked_at,
                account_id: acct.id,
                plugin_name,
                reachable: false,
                error: Some(e.to_string()),
                tools: Vec::new(),
            });
        }
    };

    let list_res = client.list_tools();
    let _ = client.shutdown();

    let defs = match list_res {
        Ok(d) => d,
        Err(e) => {
            return Ok(PluginToolsReport {
                checked_at,
                account_id: acct.id,
                plugin_name,
                reachable: false,
                error: Some(e.to_string()),
                tools: Vec::new(),
            });
        }
    };

    let tools = defs
        .into_iter()
        .map(|def| {
            let title = def
                .title
                .as_deref()
                .or_else(|| def.annotations.as_ref().and_then(|a| a.title.as_deref()))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&def.name)
                .to_string();
            let summary = def
                .description
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let reads_only = eva_plugins::tool_reads_only(&def);
            let allowed = allowed_set.contains(&def.name);
            PluginToolItem {
                name: def.name,
                title,
                summary,
                reads_only,
                allowed,
            }
        })
        .collect();

    Ok(PluginToolsReport {
        checked_at,
        account_id: acct.id,
        plugin_name,
        reachable: true,
        error: None,
        tools,
    })
}

/// Persist the user's allowed tool list for `account_id` and return the fresh [`PluginToolsReport`].
pub fn set_plugin_allowed_tools_with_store<V: eva_plugins::Vault>(
    store: &eva_plugins::PluginStore<V>,
    account_id: &str,
    allowed: &[String],
    programs: &dyn eva_plugins::ProgramLookup,
) -> Result<PluginToolsReport, eva_local::LocalError> {
    let acct = store.find_account_any(account_id).map_err(map_plugin_err)?;
    let refs: Vec<&str> = allowed.iter().map(String::as_str).collect();
    store
        .set_allowed_tools(&acct.id, &refs)
        .map_err(map_plugin_err)?;
    probe_plugin_tools_with_store(store, &acct.id, programs)
}

fn find_local_account_in_report(
    report: &eva_local::PluginsReport,
    account_id: &str,
) -> Option<eva_local::LocalPluginAccount> {
    report
        .plugins
        .iter()
        .flat_map(|p| p.accounts.iter())
        .find(|a| a.id == account_id)
        .cloned()
}

fn apply_harnesses<V: eva_plugins::Vault>(
    store: &eva_plugins::PluginStore<V>,
    account_id: &str,
    desired: &[String],
) -> Result<(), eva_local::LocalError> {
    let mut target_set = BTreeSet::new();
    let mut eva = false;
    for raw in desired {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("eva") {
            eva = true;
        } else if !trimmed.is_empty() {
            target_set.insert(eva_plugins::Harness::parse(trimmed).map_err(map_plugin_err)?);
        }
    }
    store
        .set_account_engines(account_id, eva, &target_set)
        .map_err(map_plugin_err)
}

/// Create a plugin account in `data_dir` (storing secrets strictly in [`eva_plugins::ChainedVault`]).
pub fn create_plugin_account_in_dir(
    data_dir: &Path,
    input: CreatePluginAccountInput,
) -> Result<eva_local::LocalPluginAccount, eva_local::LocalError> {
    let store = eva_plugins::PluginStore::open_default(data_dir).map_err(map_plugin_err)?;
    let created = store
        .save_account(
            input.service.trim(),
            input.label.trim(),
            &input.fields,
            &input.secrets,
            None,
            &[],
        )
        .map_err(map_plugin_err)?;

    if let Some(ro) = input.read_only {
        store
            .set_read_only(&created.id, ro)
            .map_err(map_plugin_err)?;
    }

    let harnesses = input
        .enabled_harnesses
        .unwrap_or_else(|| vec!["eva".to_string(), "freehand".to_string()]);
    apply_harnesses(&store, &created.id, &harnesses)?;

    if input.allow_read_only_tools == Some(true) {
        if let Ok(mut cfg) = store.mcp_config_system(&created.id) {
            set_plugin_probe_timeouts(&mut cfg);
            if let Ok(client) = eva_mcp::McpClient::connect(&cfg) {
                if let Ok(defs) = client.list_tools() {
                    let ro_names = eva_plugins::read_only_tool_names(&defs);
                    if !ro_names.is_empty() {
                        let refs: Vec<&str> = ro_names.iter().map(String::as_str).collect();
                        let _ = store.set_allowed_tools(&created.id, &refs);
                    }
                }
                let _ = client.shutdown();
            }
        }
    }

    let report = eva_local::plugins_with_vault(data_dir, eva_plugins::ChainedVault::for_dir(data_dir))?;
    find_local_account_in_report(&report, &created.id)
        .ok_or_else(|| eva_local::LocalError::NotFound("Created account not found after save.".into()))
}

/// Update an existing plugin account in `data_dir` (accepting id, name, or unique service slug).
pub fn update_plugin_account_in_dir(
    data_dir: &Path,
    account_query: &str,
    input: UpdatePluginAccountInput,
) -> Result<eva_local::LocalPluginAccount, eva_local::LocalError> {
    let store = eva_plugins::PluginStore::open_default(data_dir).map_err(map_plugin_err)?;
    let existing = store
        .find_account_any(account_query)
        .map_err(map_plugin_err)?;

    let new_label = input
        .label
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&existing.label);
    let fields = input.fields.unwrap_or_default();
    let secrets = input.secrets.unwrap_or_default();
    if new_label != existing.label || !fields.is_empty() || !secrets.is_empty() {
        store
            .save_account(
                &existing.service,
                new_label,
                &fields,
                &secrets,
                Some(&existing.id),
                &[],
            )
            .map_err(map_plugin_err)?;
    }

    if let Some(ro) = input.read_only {
        store
            .set_read_only(&existing.id, ro)
            .map_err(map_plugin_err)?;
    }

    if let Some(harnesses) = input.enabled_harnesses {
        apply_harnesses(&store, &existing.id, &harnesses)?;
    }

    if let Some(projects) = input.enabled_projects {
        let mut desired_projects = BTreeSet::new();
        for p in &projects {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                desired_projects.insert(trimmed.to_string());
                let path = crate::config::expand_tilde(trimmed);
                store
                    .set_enabled(&existing.id, None, Some(&path), true, false)
                    .map_err(map_plugin_err)?;
            }
        }
        for prev in &existing.projects {
            if !desired_projects.contains(&prev.path) {
                let path = Path::new(&prev.path);
                if path.is_dir() {
                    let _ = store.set_enabled(&existing.id, None, Some(path), false, false);
                }
            }
        }
    }

    if let Some(tools) = input.allowed_tools {
        let refs: Vec<&str> = tools.iter().map(String::as_str).collect();
        store
            .set_allowed_tools(&existing.id, &refs)
            .map_err(map_plugin_err)?;
    }

    let report = eva_local::plugins_with_vault(data_dir, eva_plugins::ChainedVault::for_dir(data_dir))?;
    find_local_account_in_report(&report, &existing.id)
        .ok_or_else(|| eva_local::LocalError::NotFound("Updated account not found after save.".into()))
}

/// Delete a plugin account and its vault secrets from `data_dir`.
pub fn delete_plugin_account_in_dir(
    data_dir: &Path,
    account_query: &str,
) -> Result<(), eva_local::LocalError> {
    let store = eva_plugins::PluginStore::open_default(data_dir).map_err(map_plugin_err)?;
    let existing = store
        .find_account_any(account_query)
        .map_err(map_plugin_err)?;
    store.delete_account(&existing.id).map_err(map_plugin_err)?;
    Ok(())
}

/// Verify plugin account readiness and (when a tool server is ready) probe its MCP tools.
pub fn test_plugin_account_in_dir(
    data_dir: &Path,
    account_query: &str,
) -> Result<PluginAccountTestReport, eva_local::LocalError> {
    let store = eva_plugins::PluginStore::open_default(data_dir).map_err(map_plugin_err)?;
    let readiness = store
        .test_account_ready_system(account_query)
        .map_err(map_plugin_err)?;

    if !readiness.ready {
        let _ = store.record_tested(&readiness.account_id, false, 0);
        return Ok(PluginAccountTestReport {
            ok: false,
            ready: false,
            detail: readiness.summary,
            tools_count: None,
        });
    }

    if readiness.transport == eva_plugins::Transport::None {
        let _ = store.record_tested(&readiness.account_id, true, 0);
        return Ok(PluginAccountTestReport {
            ok: true,
            ready: true,
            detail: readiness.summary,
            tools_count: None,
        });
    }

    let probe = probe_plugin_tools_with_store(&store, &readiness.account_id, &eva_plugins::PathLookup)?;
    if probe.reachable {
        let count = probe.tools.len();
        let _ = store.record_tested(&readiness.account_id, true, count as u64);
        Ok(PluginAccountTestReport {
            ok: true,
            ready: true,
            detail: format!(
                "{} connected cleanly ({count} tool{} available).",
                readiness.service_label,
                if count == 1 { "" } else { "s" }
            ),
            tools_count: Some(count),
        })
    } else {
        let _ = store.record_tested(&readiness.account_id, false, 0);
        Ok(PluginAccountTestReport {
            ok: false,
            ready: true,
            detail: probe
                .error
                .unwrap_or_else(|| format!("{} did not answer the connection test.", readiness.service_label)),
            tools_count: Some(0),
        })
    }
}

/// Injectable backend for `/api/local/*` handlers so tests can supply deterministic fakes
/// without touching real host tools, files, or sockets.
pub trait LocalProvider: Send + Sync + 'static {
    fn doctor(&self, fresh: bool) -> Result<eva_local::DoctorReport, eva_local::LocalError>;
    fn hardware(&self, fresh: bool) -> eva_local::HardwareReport;
    fn servers(&self, fresh: bool) -> eva_local::ServersReport;
    fn models(&self) -> Result<eva_local::ModelsReport, eva_local::LocalError>;
    fn recommendation(
        &self,
        fresh: bool,
    ) -> Result<eva_local::RecommendationReport, eva_local::LocalError>;
    fn machines(&self, fresh: bool) -> eva_local::MachinesReport;
    fn check_machine(
        &self,
        name: &str,
    ) -> Result<eva_local::MachineCheckReport, eva_local::LocalError>;
    fn plugins(&self, fresh: bool) -> Result<eva_local::PluginsReport, eva_local::LocalError>;
    fn plugin_tools(&self, account_id: &str) -> Result<PluginToolsReport, eva_local::LocalError>;
    fn set_plugin_allowed_tools(
        &self,
        account_id: &str,
        allowed: Vec<String>,
    ) -> Result<PluginToolsReport, eva_local::LocalError>;
    fn create_plugin_account(
        &self,
        _input: CreatePluginAccountInput,
    ) -> Result<eva_local::LocalPluginAccount, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Creating plugin accounts is not supported by this provider.".into(),
        ))
    }
    fn update_plugin_account(
        &self,
        _account_id: &str,
        _input: UpdatePluginAccountInput,
    ) -> Result<eva_local::LocalPluginAccount, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Updating plugin accounts is not supported by this provider.".into(),
        ))
    }
    fn delete_plugin_account(&self, _account_id: &str) -> Result<(), eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Deleting plugin accounts is not supported by this provider.".into(),
        ))
    }
    fn test_plugin_account(
        &self,
        _account_id: &str,
    ) -> Result<PluginAccountTestReport, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Testing plugin accounts is not supported by this provider.".into(),
        ))
    }
    fn kits(&self, fresh: bool) -> eva_local::KitsReport;
    fn suggest_kits(
        &self,
        folder: &Path,
    ) -> Result<eva_local::KitSuggestionReport, eva_local::LocalError>;
    fn carry_session(
        &self,
        folder: &Path,
        id: &str,
    ) -> Result<eva_local::CarrySessionReport, eva_local::LocalError>;
    fn lanes(&self, fresh: bool) -> eva_local::LanesReport;
    fn packs(&self, fresh: bool) -> Result<eva_local::PacksReport, eva_local::LocalError>;
    fn pack_plan(
        &self,
        id: &str,
        without_local_model: bool,
        download_own_model: bool,
        fresh: bool,
    ) -> Result<eva_local::PackPlanReport, eva_local::LocalError>;
    fn pack_setup(
        &self,
        id: &str,
        without_local_model: bool,
        download_own_model: bool,
    ) -> Result<eva_local::PackJobReport, eva_local::LocalError>;
    fn pack_job(&self, job: &str) -> Result<eva_local::PackJobReport, eva_local::LocalError>;
    fn pack_job_stop(&self, job: &str) -> Result<eva_local::PackJobReport, eva_local::LocalError>;
    fn pack_remove(&self, id: &str) -> Result<eva_local::PackRemoveReport, eva_local::LocalError>;
}

/// Returns `true` when `base_url` points to a loopback / local address on this computer.
fn url_host_is_this_computer(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return false;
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
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        match host_port.rsplit_once(':') {
            Some((h, port)) if !h.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h,
            _ => host_port,
        }
    };
    matches!(
        host.trim().to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1" | "0.0.0.0"
    )
}

fn is_paid_lane_kind(kind: &eva_router::LaneKind) -> bool {
    match kind {
        eva_router::LaneKind::Vertex { .. } | eva_router::LaneKind::Cli { .. } => true,
        eva_router::LaneKind::OpenAi {
            base_url, api_key, ..
        } => !url_host_is_this_computer(base_url) || !api_key.trim().is_empty(),
    }
}

/// Build [`eva_local::PackSetupContext`] from configured lanes and their probe report.
///
/// - `existing_local_model`: the first enabled OpenAI-compatible lane on this computer whose probe
///   entry is reachable.
/// - `has_paid_lane`: `Some(true)` if any enabled lane is Vertex, CLI, or a remote/keyed OpenAI
///   lane; `Some(false)` otherwise.
/// - `force_own_model`: `true` when the caller explicitly requested `"download_own_model": true`.
pub fn pack_setup_context_from_lanes(
    lanes: &[eva_router::Lane],
    report: &eva_local::LanesReport,
    force_own_model: bool,
) -> eva_local::PackSetupContext {
    let existing_local_model = lanes.iter().find_map(|lane| {
        if !lane.enabled {
            return None;
        }
        let eva_router::LaneKind::OpenAi {
            base_url, model, ..
        } = &lane.kind
        else {
            return None;
        };
        if !url_host_is_this_computer(base_url) {
            return None;
        }
        let reachable = report
            .lanes
            .iter()
            .find(|r| r.id == lane.id)
            .is_some_and(|r| r.reachable);
        if !reachable {
            return None;
        }
        Some(eva_local::ExistingLocalModel {
            label: lane.display_label(&lane.id).to_string(),
            address: base_url.trim().to_string(),
            model: model.trim().to_string(),
        })
    });

    let has_paid = lanes
        .iter()
        .any(|lane| lane.enabled && is_paid_lane_kind(&lane.kind));

    eva_local::PackSetupContext {
        existing_local_model,
        force_own_model,
        has_paid_lane: Some(has_paid),
    }
}

/// Default production provider backed by `eva-local`'s cached host probes.
#[derive(Debug)]
pub struct RealLocalProvider {
    cfg: Arc<EvaConfig>,
    data_dir: PathBuf,
    models_dir: Option<PathBuf>,
    cache: eva_local::LocalCache,
    packs: Arc<eva_local::PackJobManager>,
    #[cfg(test)]
    hardware_override: Option<eva_hardware::HardwareInfo>,
    #[cfg(test)]
    lanes_override: Option<eva_local::LanesReport>,
}

impl RealLocalProvider {
    #[allow(dead_code)]
    pub fn new(cfg: Arc<EvaConfig>) -> Self {
        Self::with_data_dir(cfg, crate::config::default_data_dir())
    }

    pub fn with_data_dir(cfg: Arc<EvaConfig>, data_dir: PathBuf) -> Self {
        let models_dir = eva_local::default_models_dir();
        let packs = Arc::new(eva_local::PackJobManager::new(
            Arc::new(eva_local::RealPackHost::new()),
            data_dir.clone(),
            models_dir,
        ));
        Self {
            cfg,
            data_dir,
            models_dir: None,
            cache: eva_local::LocalCache::new(),
            packs,
            #[cfg(test)]
            hardware_override: None,
            #[cfg(test)]
            lanes_override: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_pack_host(
        cfg: Arc<EvaConfig>,
        host: Arc<dyn eva_local::PackHost + Send + Sync>,
        data_dir: PathBuf,
        models_dir: PathBuf,
        hardware: eva_hardware::HardwareInfo,
    ) -> Self {
        let packs = Arc::new(eva_local::PackJobManager::new(
            host,
            data_dir.clone(),
            models_dir.clone(),
        ));
        Self {
            cfg,
            data_dir,
            models_dir: Some(models_dir),
            cache: eva_local::LocalCache::new(),
            packs,
            hardware_override: Some(hardware),
            lanes_override: Some(eva_local::LanesReport {
                checked_at: "2026-12-04T00:00:00Z".to_string(),
                lanes: Vec::new(),
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_lanes_override(mut self, report: eva_local::LanesReport) -> Self {
        self.lanes_override = Some(report);
        self
    }

    fn hardware_for_packs(&self, fresh: bool) -> eva_local::HardwareReport {
        #[cfg(test)]
        if let Some(ref hw) = self.hardware_override {
            return eva_local::HardwareReport {
                checked_at: "2026-12-04T00:00:00Z".to_string(),
                hardware: hw.clone(),
            };
        }
        eva_local::hardware(fresh)
    }

    fn lanes_for_packs(&self, lanes: &[eva_router::Lane], fresh: bool) -> eva_local::LanesReport {
        #[cfg(test)]
        if let Some(ref report) = self.lanes_override {
            return report.clone();
        }
        eva_local::lanes(lanes, fresh)
    }

    fn pack_context(&self, fresh: bool, force_own_model: bool) -> eva_local::PackSetupContext {
        let lanes = self.cfg.effective_lanes();
        let report = self.lanes_for_packs(&lanes, fresh);
        pack_setup_context_from_lanes(&lanes, &report, force_own_model)
    }
}

impl LocalProvider for RealLocalProvider {
    fn doctor(&self, fresh: bool) -> Result<eva_local::DoctorReport, eva_local::LocalError> {
        eva_local::doctor(fresh)
    }

    fn hardware(&self, fresh: bool) -> eva_local::HardwareReport {
        eva_local::hardware(fresh)
    }

    fn servers(&self, fresh: bool) -> eva_local::ServersReport {
        eva_local::servers(fresh)
    }

    fn models(&self) -> Result<eva_local::ModelsReport, eva_local::LocalError> {
        let dir = self
            .models_dir
            .clone()
            .unwrap_or_else(eva_local::default_models_dir);
        eva_local::models(&dir)
    }

    fn recommendation(
        &self,
        fresh: bool,
    ) -> Result<eva_local::RecommendationReport, eva_local::LocalError> {
        eva_local::recommendation(fresh)
    }

    fn machines(&self, fresh: bool) -> eva_local::MachinesReport {
        let mgr = eva_machines::Machines::new(self.data_dir.clone(), eva_machines::SystemHost::new());
        self.cache.machines_with(&mgr, fresh)
    }

    fn check_machine(
        &self,
        name: &str,
    ) -> Result<eva_local::MachineCheckReport, eva_local::LocalError> {
        let mgr = eva_machines::Machines::new(self.data_dir.clone(), eva_machines::SystemHost::new());
        let res = self.cache.check_machine_with(&mgr, name);
        eva_local::invalidate_machines_cache();
        res
    }

    fn plugins(&self, fresh: bool) -> Result<eva_local::PluginsReport, eva_local::LocalError> {
        self.cache.plugins_with(&self.data_dir, fresh)
    }

    fn plugin_tools(&self, account_id: &str) -> Result<PluginToolsReport, eva_local::LocalError> {
        let store = eva_plugins::PluginStore::open_default(&self.data_dir).map_err(map_plugin_err)?;
        probe_plugin_tools_with_store(&store, account_id, &eva_plugins::PathLookup)
    }

    fn set_plugin_allowed_tools(
        &self,
        account_id: &str,
        allowed: Vec<String>,
    ) -> Result<PluginToolsReport, eva_local::LocalError> {
        let store = eva_plugins::PluginStore::open_default(&self.data_dir).map_err(map_plugin_err)?;
        let res = set_plugin_allowed_tools_with_store(&store, account_id, &allowed, &eva_plugins::PathLookup);
        self.cache.invalidate_plugins();
        eva_local::invalidate_plugins_cache();
        res
    }

    fn create_plugin_account(
        &self,
        input: CreatePluginAccountInput,
    ) -> Result<eva_local::LocalPluginAccount, eva_local::LocalError> {
        let res = create_plugin_account_in_dir(&self.data_dir, input);
        self.cache.invalidate_plugins();
        eva_local::invalidate_plugins_cache();
        res
    }

    fn update_plugin_account(
        &self,
        account_id: &str,
        input: UpdatePluginAccountInput,
    ) -> Result<eva_local::LocalPluginAccount, eva_local::LocalError> {
        let res = update_plugin_account_in_dir(&self.data_dir, account_id, input);
        self.cache.invalidate_plugins();
        eva_local::invalidate_plugins_cache();
        res
    }

    fn delete_plugin_account(&self, account_id: &str) -> Result<(), eva_local::LocalError> {
        let res = delete_plugin_account_in_dir(&self.data_dir, account_id);
        self.cache.invalidate_plugins();
        eva_local::invalidate_plugins_cache();
        res
    }

    fn test_plugin_account(
        &self,
        account_id: &str,
    ) -> Result<PluginAccountTestReport, eva_local::LocalError> {
        let res = test_plugin_account_in_dir(&self.data_dir, account_id);
        self.cache.invalidate_plugins();
        eva_local::invalidate_plugins_cache();
        res
    }

    fn kits(&self, fresh: bool) -> eva_local::KitsReport {
        eva_local::kits(fresh)
    }

    fn suggest_kits(
        &self,
        folder: &Path,
    ) -> Result<eva_local::KitSuggestionReport, eva_local::LocalError> {
        eva_local::suggest_kits(folder)
    }

    fn carry_session(
        &self,
        folder: &Path,
        id: &str,
    ) -> Result<eva_local::CarrySessionReport, eva_local::LocalError> {
        eva_local::carry_session(folder, id)
    }

    fn lanes(&self, _fresh: bool) -> eva_local::LanesReport {
        let lanes = self.cfg.effective_lanes();
        let not_ready = self.cfg.lane_not_ready_reasons();
        eva_local::lanes_with_probe(&lanes, |list| {
            eva_router::Router::new(list.to_vec())
                .with_not_ready(not_ready)
                .probe_all()
        })
    }

    fn packs(&self, fresh: bool) -> Result<eva_local::PacksReport, eva_local::LocalError> {
        let hw = self.hardware_for_packs(fresh);
        let ctx = self.pack_context(fresh, false);
        self.packs.list_with_context(&hw.hardware, &ctx)
    }

    fn pack_plan(
        &self,
        id: &str,
        without_local_model: bool,
        download_own_model: bool,
        fresh: bool,
    ) -> Result<eva_local::PackPlanReport, eva_local::LocalError> {
        let hw = self.hardware_for_packs(fresh);
        let ctx = self.pack_context(fresh, download_own_model);
        self.packs
            .plan_with_context(id, &hw.hardware, without_local_model, &ctx)
    }

    fn pack_setup(
        &self,
        id: &str,
        without_local_model: bool,
        download_own_model: bool,
    ) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
        let hw = self.hardware_for_packs(false);
        let ctx = self.pack_context(false, download_own_model);
        self.packs
            .start_with_context(id, &hw.hardware, without_local_model, &ctx)
    }

    fn pack_job(&self, job: &str) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
        self.packs.status(job)
    }

    fn pack_job_stop(&self, job: &str) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
        self.packs.stop(job)
    }

    fn pack_remove(&self, id: &str) -> Result<eva_local::PackRemoveReport, eva_local::LocalError> {
        self.packs.remove_pack(id)
    }
}

#[derive(Clone)]
struct LocalState {
    cfg: Arc<EvaConfig>,
    provider: Arc<dyn LocalProvider>,
}

#[derive(Debug, Default, Deserialize)]
struct FreshQuery {
    #[serde(default)]
    fresh: Option<String>,
}

impl FreshQuery {
    fn is_fresh(&self) -> bool {
        matches!(
            self.fresh
                .as_deref()
                .map(str::trim)
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("1" | "true" | "yes")
        )
    }
}

#[derive(Debug, Default, Deserialize)]
struct FolderQuery {
    #[serde(default)]
    folder: Option<String>,
    #[serde(default)]
    fresh: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct CarrySessionInput {
    #[serde(default)]
    folder: String,
    #[serde(default)]
    id: String,
}

#[derive(Debug, Default, Deserialize)]
struct PackPlanQuery {
    #[serde(default)]
    fresh: Option<String>,
    #[serde(default)]
    without_local_model: Option<String>,
    #[serde(default)]
    download_own_model: Option<String>,
}

impl PackPlanQuery {
    fn is_fresh(&self) -> bool {
        parse_bool_flag(self.fresh.as_deref())
    }

    fn without_local_model(&self) -> bool {
        parse_bool_flag(self.without_local_model.as_deref())
    }

    fn download_own_model(&self) -> bool {
        parse_bool_flag(self.download_own_model.as_deref())
    }
}

#[derive(Debug, Default, Deserialize)]
struct PackSetupInput {
    #[serde(default)]
    without_local_model: bool,
    #[serde(default)]
    download_own_model: bool,
}

#[derive(Debug, Default, Deserialize)]
struct SetAllowedToolsInput {
    #[serde(default)]
    allowed: Vec<String>,
}

fn parse_bool_flag(raw: Option<&str>) -> bool {
    matches!(
        raw.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1" | "true" | "yes")
    )
}

fn err(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into(), "code": code }))).into_response()
}

fn local_err(e: eva_local::LocalError) -> Response {
    match e {
        eva_local::LocalError::NotFound(msg) => err(StatusCode::NOT_FOUND, "not_found", msg),
        eva_local::LocalError::BadRequest(msg) => err(StatusCode::BAD_REQUEST, "bad_request", msg),
        eva_local::LocalError::Conflict(msg) => err(StatusCode::CONFLICT, "conflict", msg),
        other => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", other.to_string()),
    }
}

/// Same Cloudflare Access rule as `check_cf_access` in `main.rs` and `route.rs`.
fn owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err(err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "Cloudflare Zero Trust Access header missing or email not allowlisted",
        ))
    }
}

async fn api_doctor(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.doctor(fresh)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Running local doctor checks failed.",
        ),
    }
}

async fn api_update_status(
    State(s): State<LocalState>,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let data_dir = crate::config::default_data_dir();
    let exe = std::env::current_exe().ok();
    Json(build_update_status(&data_dir, exe.as_deref())).into_response()
}

async fn api_hardware(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.hardware(fresh)).await {
        Ok(report) => Json(report).into_response(),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Inspecting local hardware failed.",
        ),
    }
}

async fn api_servers(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.servers(fresh)).await {
        Ok(report) => Json(report).into_response(),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Scanning local model servers failed.",
        ),
    }
}

async fn api_models(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(_q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.models()).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Listing local models failed.",
        ),
    }
}

async fn api_recommendation(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.recommendation(fresh)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", e.to_string()),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Computing local model recommendation failed.",
        ),
    }
}

async fn api_machines(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.machines(fresh)).await {
        Ok(report) => Json(report).into_response(),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Listing attached machines failed.",
        ),
    }
}

async fn api_machine_check(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(name): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.check_machine(&name)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Checking the attached machine failed.",
        ),
    }
}

async fn api_plugins(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.plugins(fresh)).await {
        Ok(Ok(mut report)) => {
            let policy = s
                .cfg
                .plugins_for_agent("eva", crate::policy::CapabilityLevel::Orchestrator);
            for account in report.plugins.iter_mut().flat_map(|p| &mut p.accounts) {
                account.eva_allowed_by_config = Some(match &policy {
                    crate::config::PluginSelection::All => true,
                    crate::config::PluginSelection::Accounts(ids) => ids.contains(&account.id),
                    crate::config::PluginSelection::None => false,
                });
            }
            Json(report).into_response()
        }
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Listing plugins failed.",
        ),
    }
}

async fn api_plugin_tools(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(account): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.plugin_tools(&account)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Checking plugin tools failed.",
        ),
    }
}

async fn api_plugin_tools_set(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(account): AxumPath<String>,
    Json(body): Json<SetAllowedToolsInput>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || {
        provider.set_plugin_allowed_tools(&account, body.allowed)
    })
    .await
    {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Updating allowed plugin tools failed.",
        ),
    }
}

async fn api_plugin_account_create(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Json(body): Json<CreatePluginAccountInput>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.create_plugin_account(body)).await {
        Ok(Ok(account)) => (StatusCode::OK, Json(json!({ "ok": true, "account": account }))).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Creating the plugin account failed.",
        ),
    }
}

async fn api_plugin_account_update(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(account): AxumPath<String>,
    Json(body): Json<UpdatePluginAccountInput>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.update_plugin_account(&account, body)).await {
        Ok(Ok(account)) => (StatusCode::OK, Json(json!({ "ok": true, "account": account }))).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Updating the plugin account failed.",
        ),
    }
}

async fn api_plugin_account_delete(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(account): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.delete_plugin_account(&account)).await {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Removing the plugin account failed.",
        ),
    }
}

async fn api_plugin_account_test(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(account): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.test_plugin_account(&account)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Testing the plugin account failed.",
        ),
    }
}

async fn api_kits(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.kits(fresh)).await {
        Ok(report) => Json(report).into_response(),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Listing starter kits failed.",
        ),
    }
}

async fn api_kits_suggest(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FolderQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let _ = &q.fresh;
    let folder = match eva_local::validate_existing_folder(q.folder.as_deref().unwrap_or("")) {
        Ok(p) => p,
        Err(e) => return local_err(e),
    };
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.suggest_kits(&folder)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Suggesting starter kits failed.",
        ),
    }
}

async fn api_sessions_carry(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Json(body): Json<CarrySessionInput>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let folder = match eva_local::validate_existing_folder(&body.folder) {
        Ok(p) => p,
        Err(e) => return local_err(e),
    };
    let id = body.id.trim().to_string();
    if id.is_empty() {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Choose a session to carry over.",
        );
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.carry_session(&folder, &id)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Carrying the session over failed.",
        ),
    }
}

async fn api_lanes(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.lanes(fresh)).await {
        Ok(report) => Json(report).into_response(),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Checking configured model lanes failed.",
        ),
    }
}

/// `GET /api/local/packs`: lists every pack using local lane context (existing reachable local
/// model server and whether a paid model lane is configured).
async fn api_packs(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.packs(fresh)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Listing packs failed.",
        ),
    }
}

/// `GET /api/local/packs/{id}/plan`: returns the setup plan using local lane context; accepts
/// `?without_local_model=1`, `?download_own_model=1`, and `?fresh=1`.
async fn api_pack_plan(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<PackPlanQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let without_local_model = q.without_local_model();
    let download_own_model = q.download_own_model();
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || {
        provider.pack_plan(&id, without_local_model, download_own_model, fresh)
    })
    .await
    {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Planning pack setup failed.",
        ),
    }
}

/// `POST /api/local/packs/{id}/setup`: starts a background pack setup job using local lane
/// context; accepts `{"without_local_model": bool, "download_own_model": bool}`.
async fn api_pack_setup(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    body: Bytes,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let input = if body.is_empty() {
        PackSetupInput::default()
    } else {
        match serde_json::from_slice::<PackSetupInput>(&body) {
            Ok(parsed) => parsed,
            Err(_) => {
                return err(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "Invalid JSON body for pack setup.",
                );
            }
        }
    };
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || {
        provider.pack_setup(&id, input.without_local_model, input.download_own_model)
    })
    .await
    {
        Ok(Ok(report)) => (StatusCode::ACCEPTED, Json(report)).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Starting pack setup failed.",
        ),
    }
}

async fn api_pack_job(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(job): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.pack_job(&job)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Checking pack setup progress failed.",
        ),
    }
}

async fn api_pack_job_stop(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(job): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.pack_job_stop(&job)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Stopping pack setup failed.",
        ),
    }
}

async fn api_pack_remove(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.pack_remove(&id)).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Removing the pack failed.",
        ),
    }
}

/// Mount all `/api/local/*` routes using the real host provider with the default data directory.
#[allow(dead_code)]
pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>) -> Router<S> {
    routes_with_data_dir(cfg, crate::config::default_data_dir())
}

/// Mount all `/api/local/*` routes bound strictly to the daemon's `data_dir` (eliminating data-dir split-brain).
pub fn routes_with_data_dir<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    data_dir: PathBuf,
) -> Router<S> {
    let provider = Arc::new(RealLocalProvider::with_data_dir(Arc::clone(&cfg), data_dir));
    routes_with_provider(cfg, provider)
}

/// Mount all `/api/local/*` routes with an injected [`LocalProvider`] (for tests).
pub fn routes_with_provider<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    provider: Arc<dyn LocalProvider>,
) -> Router<S> {
    let factories_cfg = Arc::clone(&cfg);
    Router::new()
        .route("/api/local/doctor", get(api_doctor))
        .route("/api/local/hardware", get(api_hardware))
        .route("/api/local/servers", get(api_servers))
        .route("/api/local/models", get(api_models))
        .route("/api/local/recommendation", get(api_recommendation))
        .route("/api/local/machines", get(api_machines))
        .route("/api/local/machines/{name}/check", post(api_machine_check))
        .route("/api/local/plugins", get(api_plugins))
        .route("/api/local/plugins/accounts", post(api_plugin_account_create))
        .route(
            "/api/local/plugins/accounts/{account}",
            put(api_plugin_account_update).delete(api_plugin_account_delete),
        )
        .route(
            "/api/local/plugins/accounts/{account}/test",
            post(api_plugin_account_test),
        )
        .route(
            "/api/local/plugins/{account}/tools",
            get(api_plugin_tools).post(api_plugin_tools_set),
        )
        .route("/api/local/kits", get(api_kits))
        .route("/api/local/kits/suggest", get(api_kits_suggest))
        .route("/api/local/sessions/carry", post(api_sessions_carry))
        .route("/api/local/lanes", get(api_lanes))
        .route("/api/local/packs", get(api_packs))
        .route("/api/local/packs/{id}/plan", get(api_pack_plan))
        .route("/api/local/packs/{id}/setup", post(api_pack_setup))
        .route("/api/local/packs/jobs/{job}", get(api_pack_job))
        .route("/api/local/packs/jobs/{job}/stop", post(api_pack_job_stop))
        .route("/api/local/packs/{id}", delete(api_pack_remove))
        .route("/api/local/update-status", get(api_update_status))
        .with_state(LocalState { cfg, provider })
        .merge(crate::factories_api::routes(factories_cfg))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use serde_json::Value;

    struct FakeProvider {
        doctor_calls: AtomicUsize,
        doctor_fresh_calls: AtomicUsize,
        servers_fresh_calls: AtomicUsize,
        hardware_fresh_calls: AtomicUsize,
        recommendation_fresh_calls: AtomicUsize,
        machines_fresh_calls: AtomicUsize,
        plugins_fresh_calls: AtomicUsize,
        kits_fresh_calls: AtomicUsize,
        lanes_fresh_calls: AtomicUsize,
        doctor_delay: Duration,
    }

    impl FakeProvider {
        fn new() -> Self {
            Self {
                doctor_calls: AtomicUsize::new(0),
                doctor_fresh_calls: AtomicUsize::new(0),
                servers_fresh_calls: AtomicUsize::new(0),
                hardware_fresh_calls: AtomicUsize::new(0),
                recommendation_fresh_calls: AtomicUsize::new(0),
                machines_fresh_calls: AtomicUsize::new(0),
                plugins_fresh_calls: AtomicUsize::new(0),
                kits_fresh_calls: AtomicUsize::new(0),
                lanes_fresh_calls: AtomicUsize::new(0),
                doctor_delay: Duration::ZERO,
            }
        }

        fn sample_doctor() -> eva_local::DoctorReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "rows": [
                    {
                        "id": "data-dir",
                        "title": "Data folder",
                        "status": "ok",
                        "detail": "/home/user/.eva is writable",
                        "fix": ""
                    }
                ],
                "counts": { "ok": 1, "warn": 0, "fail": 0, "skip": 0 }
            }))
            .expect("valid sample doctor report")
        }

        fn sample_hardware() -> eva_local::HardwareReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "hardware": {
                    "schema": 1,
                    "os": "linux",
                    "arch": "x86_64",
                    "cpu": "Example CPU",
                    "cpu_cores": 8,
                    "ram_gib": 32.0,
                    "ram_free_gib": 20.0,
                    "unified": false,
                    "gpus": [],
                    "primary": null,
                    "gpu_vendor": "none",
                    "backend": "cpu",
                    "memory_kind": "ram",
                    "memory_gib": null,
                    "free_gib": null,
                    "working_set_gib": null,
                    "working_set_source": null,
                    "label": "32.0 GiB RAM (CPU)",
                    "unknown": [],
                    "notes": []
                }
            }))
            .expect("valid sample hardware report")
        }

        fn sample_servers() -> eva_local::ServersReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "endpoints": [],
                "hints": []
            }))
            .expect("valid sample servers report")
        }

        fn sample_models() -> eva_local::ModelsReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "library": "/home/user/.eva/models",
                "meta": {
                    "schema": 1,
                    "updated": "2026-01-01",
                    "engine_build": "b1000"
                },
                "models": []
            }))
            .expect("valid sample models report")
        }

        fn sample_recommendation() -> eva_local::RecommendationReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "hardware": {
                    "backend": "cpu",
                    "ram_gib": 32.0,
                    "memory_gib": null,
                    "free_gib": null,
                    "working_set_gib": null,
                    "gpu_vendor": null,
                    "unknown": [],
                    "notes": []
                },
                "recommendation": {
                    "pick": null,
                    "alternatives": [],
                    "backend": "cpu",
                    "sizing_backend": "cpu",
                    "budget": {
                        "kind": "ram",
                        "total_gib": 32.0,
                        "usable_gib": 24.0,
                        "rule": "system memory minus the larger of 4.0 GiB and 25%"
                    },
                    "reason": "No catalog model fits 32 GiB of system memory.",
                    "warnings": []
                }
            }))
            .expect("valid sample recommendation report")
        }

        fn sample_machines() -> eva_local::MachinesReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "add_command": eva_local::ADD_MACHINE_COMMAND,
                "machines": [
                    {
                        "name": "gpu-box",
                        "target": "user@192.0.2.10",
                        "address": "192.0.2.10",
                        "user": "user",
                        "port": 2222,
                        "require_pq_kex": true,
                        "pair_command": "eva machines pair gpu-box",
                        "last_check": {
                            "checked_at": "2026-12-04T00:00:00Z",
                            "reachable": true,
                            "kex_algorithm": "mlkem768x25519-sha256",
                            "pq_kex": true
                        }
                    }
                ]
            }))
            .expect("valid sample machines report")
        }

        fn sample_plugins() -> eva_local::PluginsReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "plugins": [
                    {
                        "id": "github",
                        "label": "GitHub",
                        "category": "Code",
                        "summary": "Read and work with repositories, issues and pull requests.",
                        "added": true,
                        "needs_key": false,
                        "key_state": "ready"
                    }
                ]
            }))
            .expect("valid sample plugins report")
        }

        fn sample_kits() -> eva_local::KitsReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "kits": [
                    {
                        "id": "general",
                        "name": "General",
                        "summary": "A plain starting setup for everyday coding.",
                        "skills": [
                            {
                                "name": "review",
                                "description": "Review a change before it lands."
                            }
                        ]
                    }
                ]
            }))
            .expect("valid sample kits report")
        }

        fn sample_kit_suggestion(folder: &Path) -> eva_local::KitSuggestionReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "folder": folder.to_string_lossy(),
                "suggested": "web",
                "alternatives": ["general"],
                "evidence": { "web": ["package.json"] },
                "scanned": 5,
                "truncated": false
            }))
            .expect("valid sample kit suggestion report")
        }

        fn sample_lanes() -> eva_local::LanesReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "lanes": [
                    {
                        "id": "local_gpu",
                        "label": "Local GPU",
                        "kind": "OpenAI-compatible server",
                        "enabled": true,
                        "read_only": false,
                        "host": "127.0.0.1",
                        "reachable": true,
                        "needs_reauth": false,
                        "detail": "reachable"
                    }
                ]
            }))
            .expect("valid sample lanes report")
        }
    }

    impl LocalProvider for FakeProvider {
        fn doctor(&self, fresh: bool) -> Result<eva_local::DoctorReport, eva_local::LocalError> {
            self.doctor_calls.fetch_add(1, Ordering::SeqCst);
            if fresh {
                self.doctor_fresh_calls.fetch_add(1, Ordering::SeqCst);
            }
            if !self.doctor_delay.is_zero() {
                std::thread::sleep(self.doctor_delay);
            }
            Ok(Self::sample_doctor())
        }

        fn hardware(&self, fresh: bool) -> eva_local::HardwareReport {
            if fresh {
                self.hardware_fresh_calls.fetch_add(1, Ordering::SeqCst);
            }
            Self::sample_hardware()
        }

        fn servers(&self, fresh: bool) -> eva_local::ServersReport {
            if fresh {
                self.servers_fresh_calls.fetch_add(1, Ordering::SeqCst);
            }
            Self::sample_servers()
        }

        fn models(&self) -> Result<eva_local::ModelsReport, eva_local::LocalError> {
            Ok(Self::sample_models())
        }

        fn recommendation(
            &self,
            fresh: bool,
        ) -> Result<eva_local::RecommendationReport, eva_local::LocalError> {
            if fresh {
                self.recommendation_fresh_calls
                    .fetch_add(1, Ordering::SeqCst);
            }
            Ok(Self::sample_recommendation())
        }

        fn machines(&self, fresh: bool) -> eva_local::MachinesReport {
            if fresh {
                self.machines_fresh_calls.fetch_add(1, Ordering::SeqCst);
            }
            Self::sample_machines()
        }

        fn check_machine(
            &self,
            name: &str,
        ) -> Result<eva_local::MachineCheckReport, eva_local::LocalError> {
            match name {
                "gpu-box" => Ok(eva_local::MachineCheckReport {
                    checked_at: "2026-12-04T00:00:00Z".to_string(),
                    machine: Self::sample_machines().machines.into_iter().next().unwrap(),
                }),
                "offline-box" => Ok(eva_local::MachineCheckReport {
                    checked_at: "2026-12-04T00:00:00Z".to_string(),
                    machine: eva_local::MachineEntry {
                        name: "offline-box".to_string(),
                        target: "user@192.0.2.20".to_string(),
                        address: "192.0.2.20".to_string(),
                        user: Some("user".to_string()),
                        port: None,
                        require_pq_kex: false,
                        pair_command: "eva machines pair offline-box".to_string(),
                        last_check: Some(eva_local::MachineCheck {
                            checked_at: "2026-12-04T00:00:00Z".to_string(),
                            reachable: Some(false),
                            kex_algorithm: None,
                            pq_kex: None,
                            error: Some("Connection refused".to_string()),
                        }),
                    },
                }),
                other => Err(eva_local::LocalError::NotFound(format!(
                    "No attached machine named '{other}'."
                ))),
            }
        }

        fn plugins(&self, fresh: bool) -> Result<eva_local::PluginsReport, eva_local::LocalError> {
            if fresh {
                self.plugins_fresh_calls.fetch_add(1, Ordering::SeqCst);
            }
            Ok(Self::sample_plugins())
        }

        fn plugin_tools(
            &self,
            account_id: &str,
        ) -> Result<PluginToolsReport, eva_local::LocalError> {
            Err(eva_local::LocalError::NotFound(format!(
                "Unknown plugin account '{account_id}'."
            )))
        }

        fn set_plugin_allowed_tools(
            &self,
            account_id: &str,
            _allowed: Vec<String>,
        ) -> Result<PluginToolsReport, eva_local::LocalError> {
            Err(eva_local::LocalError::NotFound(format!(
                "Unknown plugin account '{account_id}'."
            )))
        }

        fn kits(&self, fresh: bool) -> eva_local::KitsReport {
            if fresh {
                self.kits_fresh_calls.fetch_add(1, Ordering::SeqCst);
            }
            Self::sample_kits()
        }

        fn suggest_kits(
            &self,
            folder: &Path,
        ) -> Result<eva_local::KitSuggestionReport, eva_local::LocalError> {
            Ok(Self::sample_kit_suggestion(folder))
        }

        fn carry_session(
            &self,
            folder: &Path,
            id: &str,
        ) -> Result<eva_local::CarrySessionReport, eva_local::LocalError> {
            if id == "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef" {
                let carried_id = "carry-0123456789abcdef0123456789abcdef".to_string();
                Ok(eva_local::CarrySessionReport {
                    checked_at: "2026-12-04T00:00:00Z".to_string(),
                    continue_command: format!("eva chat --session {carried_id}"),
                    id: carried_id,
                    source_tool: "Claude Code".to_string(),
                    source_id: "sess-123".to_string(),
                    source_title: "Fix build script".to_string(),
                    folder: folder.to_string_lossy().into_owned(),
                    message_count: 5,
                })
            } else if id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
                Err(eva_local::LocalError::NotFound(
                    "That session was not found in this folder.".to_string(),
                ))
            } else {
                Err(eva_local::LocalError::BadRequest(
                    "That session identifier is not valid.".to_string(),
                ))
            }
        }

        fn lanes(&self, fresh: bool) -> eva_local::LanesReport {
            if fresh {
                self.lanes_fresh_calls.fetch_add(1, Ordering::SeqCst);
            }
            Self::sample_lanes()
        }

        fn packs(&self, _fresh: bool) -> Result<eva_local::PacksReport, eva_local::LocalError> {
            Ok(eva_local::PacksReport {
                checked_at: "2026-12-04T00:00:00Z".to_string(),
                packs: Vec::new(),
            })
        }

        fn pack_plan(
            &self,
            id: &str,
            _without_local_model: bool,
            _download_own_model: bool,
            _fresh: bool,
        ) -> Result<eva_local::PackPlanReport, eva_local::LocalError> {
            Err(eva_local::LocalError::NotFound(format!(
                "Unknown pack '{id}'."
            )))
        }

        fn pack_setup(
            &self,
            id: &str,
            _without_local_model: bool,
            _download_own_model: bool,
        ) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
            Err(eva_local::LocalError::NotFound(format!(
                "Unknown pack '{id}'."
            )))
        }

        fn pack_job(&self, job: &str) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
            Err(eva_local::LocalError::NotFound(format!(
                "Unknown pack setup job '{job}'."
            )))
        }

        fn pack_job_stop(
            &self,
            job: &str,
        ) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
            Err(eva_local::LocalError::NotFound(format!(
                "Unknown pack setup job '{job}'."
            )))
        }

        fn pack_remove(
            &self,
            id: &str,
        ) -> Result<eva_local::PackRemoveReport, eva_local::LocalError> {
            Err(eva_local::LocalError::NotFound(format!(
                "Unknown pack '{id}'."
            )))
        }
    }

    #[tokio::test]
    async fn local_routes_return_canonical_json_and_honor_fresh_and_cf_access() {
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".to_string()];
        let cfg = Arc::new(cfg);
        let provider = Arc::new(FakeProvider::new());
        let app: Router = routes_with_provider(Arc::clone(&cfg), provider.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let got = tokio::task::spawn_blocking(move || {
            let call = |path: &str, email: Option<&str>| -> (u16, Value) {
                let mut req = ureq::get(&format!("{base}{path}"));
                if let Some(e) = email {
                    req = req.set("cf-access-authenticated-user-email", e);
                }
                match req.call() {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };
            vec![
                call("/api/local/doctor", None),
                call("/api/local/doctor", Some("owner@example.com")),
                call("/api/local/doctor?fresh=1", Some("owner@example.com")),
                call("/api/local/hardware?fresh=1", Some("owner@example.com")),
                call("/api/local/servers?fresh=1", Some("owner@example.com")),
                call("/api/local/models", Some("owner@example.com")),
                call(
                    "/api/local/recommendation?fresh=1",
                    Some("owner@example.com"),
                ),
            ]
        })
        .await
        .unwrap();

        let codes: Vec<u16> = got.iter().map(|g| g.0).collect();
        assert_eq!(codes, [403, 200, 200, 200, 200, 200, 200]);
        assert_eq!(got[0].1["code"], "forbidden");

        let _: eva_local::DoctorReport = serde_json::from_value(got[1].1.clone()).unwrap();
        let _: eva_local::HardwareReport = serde_json::from_value(got[3].1.clone()).unwrap();
        let _: eva_local::ServersReport = serde_json::from_value(got[4].1.clone()).unwrap();
        let _: eva_local::ModelsReport = serde_json::from_value(got[5].1.clone()).unwrap();
        let _: eva_local::RecommendationReport =
            serde_json::from_value(got[6].1.clone()).unwrap();

        assert_eq!(provider.doctor_calls.load(Ordering::SeqCst), 2);
        assert_eq!(provider.doctor_fresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(provider.hardware_fresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(provider.servers_fresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            provider.recommendation_fresh_calls.load(Ordering::SeqCst),
            1
        );
    }

    #[tokio::test]
    async fn slow_local_doctor_does_not_block_concurrent_hardware_request() {
        let cfg = Arc::new(EvaConfig::default());
        let mut fake = FakeProvider::new();
        fake.doctor_delay = Duration::from_millis(250);
        let provider = Arc::new(fake);
        let app: Router = routes_with_provider(cfg, provider);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let base_doc = base.clone();
        let slow_doctor = tokio::task::spawn_blocking(move || {
            ureq::get(&format!("{base_doc}/api/local/doctor"))
                .call()
                .unwrap()
                .status()
        });

        tokio::time::sleep(Duration::from_millis(30)).await;
        let hw_elapsed = tokio::task::spawn_blocking(move || {
            let start = Instant::now();
            let status = ureq::get(&format!("{base}/api/local/hardware"))
                .call()
                .unwrap()
                .status();
            (status, start.elapsed())
        })
        .await
        .unwrap();

        assert_eq!(hw_elapsed.0, 200);
        assert!(
            hw_elapsed.1 < Duration::from_millis(200),
            "hardware request was blocked by slow doctor: {:?}",
            hw_elapsed.1
        );
        assert_eq!(slow_doctor.await.unwrap(), 200);
    }

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("eva-daemon-local-{label}-{pid}-{n}"));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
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

    fn bearer_app(
        cfg: Arc<EvaConfig>,
        provider: Arc<dyn LocalProvider>,
        token: &str,
        db_path: PathBuf,
    ) -> Router {
        let db = crate::db::EvaDb::open(db_path).expect("temp db");
        let app_state = crate::AppState {
            cfg: Arc::clone(&cfg),
            db,
            health_cache: Arc::new(std::sync::RwLock::new(
                crate::CachedSystemHealth::default(),
            )),
            api_bearer: Some(Arc::from(token)),
            local_socket: false,
            auth_limiter: Arc::new(crate::auth_limit::AuthRateLimiter::default()),
            phone: Default::default(),
            questions: Arc::new(crate::questions_api::QuestionBroker::new()),
            terminal: Arc::new(eva_terminal::TerminalManager::new(
                eva_terminal::TerminalConfig::default(),
            )),
            work_sessions: None,
        };
        routes_with_provider(cfg, provider).route_layer(axum::middleware::from_fn_with_state(
            app_state,
            crate::require_api_bearer,
        ))
    }

    #[tokio::test]
    async fn new_local_routes_require_bearer_token_and_return_documented_shapes() {
        let tmp = TempDir::new("routes");
        let folder = tmp.path().to_string_lossy().into_owned();
        let cfg = Arc::new(EvaConfig::default());
        let provider = Arc::new(FakeProvider::new());
        let app = bearer_app(
            cfg,
            provider.clone(),
            "demo-bearer-token",
            tmp.path().join("eva.db"),
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let folder_q = folder.clone();
        let results = tokio::task::spawn_blocking(move || {
            let get_call = |path: &str, token: Option<&str>| -> (u16, Option<String>, Value) {
                let mut req = ureq::get(&format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("authorization", &format!("Bearer {t}"));
                }
                match req.call() {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").map(ToString::to_string),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(c, r)) => (
                        c,
                        r.header("www-authenticate").map(ToString::to_string),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("{e}"),
                }
            };
            let post_call = |path: &str, token: Option<&str>| -> (u16, Option<String>, Value) {
                let mut req = ureq::post(&format!("{base}{path}"));
                if let Some(t) = token {
                    req = req.set("authorization", &format!("Bearer {t}"));
                }
                match req.call() {
                    Ok(r) => (
                        r.status(),
                        r.header("www-authenticate").map(ToString::to_string),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(ureq::Error::Status(c, r)) => (
                        c,
                        r.header("www-authenticate").map(ToString::to_string),
                        r.into_json().unwrap_or(Value::Null),
                    ),
                    Err(e) => panic!("{e}"),
                }
            };

            let good = Some("demo-bearer-token");
            let wrong = Some("wrong-token");
            vec![
                get_call("/api/local/machines", None),
                post_call("/api/local/machines/gpu-box/check", wrong),
                get_call("/api/local/plugins", None),
                get_call("/api/local/kits", None),
                get_call(&format!("/api/local/kits/suggest?folder={folder_q}"), None),
                get_call("/api/local/machines?fresh=1", good),
                post_call("/api/local/machines/gpu-box/check", good),
                post_call("/api/local/machines/offline-box/check", good),
                post_call("/api/local/machines/unknown-box/check", good),
                get_call("/api/local/plugins?fresh=1", good),
                get_call("/api/local/kits?fresh=1", good),
                get_call(&format!("/api/local/kits/suggest?folder={folder_q}"), good),
            ]
        })
        .await
        .unwrap();

        // First 5 calls: missing or wrong bearer token -> 401 with WWW-Authenticate: Bearer.
        for item in &results[..5] {
            assert_eq!(item.0, 401);
            assert_eq!(item.1.as_deref(), Some("Bearer"));
        }

        // Valid bearer token calls:
        assert_eq!(results[5].0, 200);
        let machines: eva_local::MachinesReport =
            serde_json::from_value(results[5].2.clone()).unwrap();
        assert_eq!(machines.add_command, eva_local::ADD_MACHINE_COMMAND);
        assert_eq!(machines.machines.len(), 1);
        assert_eq!(machines.machines[0].pair_command, "eva machines pair gpu-box");

        assert_eq!(results[6].0, 200);
        let check_ok: eva_local::MachineCheckReport =
            serde_json::from_value(results[6].2.clone()).unwrap();
        assert_eq!(
            check_ok.machine.last_check.as_ref().unwrap().reachable,
            Some(true)
        );
        assert_eq!(
            check_ok.machine.last_check.as_ref().unwrap().pq_kex,
            Some(true)
        );

        assert_eq!(results[7].0, 200);
        let check_off: eva_local::MachineCheckReport =
            serde_json::from_value(results[7].2.clone()).unwrap();
        assert_eq!(
            check_off.machine.last_check.as_ref().unwrap().reachable,
            Some(false)
        );

        assert_eq!(results[8].0, 404);
        assert_eq!(results[8].2["code"], "not_found");

        assert_eq!(results[9].0, 200);
        let plugins: eva_local::PluginsReport =
            serde_json::from_value(results[9].2.clone()).unwrap();
        assert_eq!(plugins.plugins.len(), 1);
        assert!(plugins.plugins[0].added);
        assert!(!plugins.plugins[0].needs_key);

        assert_eq!(results[10].0, 200);
        let kits: eva_local::KitsReport = serde_json::from_value(results[10].2.clone()).unwrap();
        assert_eq!(kits.kits.len(), 1);
        assert_eq!(kits.kits[0].skills.len(), 1);

        assert_eq!(results[11].0, 200);
        let suggest: eva_local::KitSuggestionReport =
            serde_json::from_value(results[11].2.clone()).unwrap();
        assert_eq!(suggest.suggested, "web");

        assert_eq!(provider.machines_fresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(provider.plugins_fresh_calls.load(Ordering::SeqCst), 1);
        assert_eq!(provider.kits_fresh_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn folder_and_limit_validation_return_400_with_plain_message() {
        let tmp = TempDir::new("validate");
        let file_path = tmp.path().join("not-a-dir.txt");
        std::fs::write(&file_path, "hello").unwrap();
        let missing_path = tmp.path().join("does-not-exist");

        let cfg = Arc::new(EvaConfig::default());
        let provider = Arc::new(FakeProvider::new());
        let app: Router = routes_with_provider(cfg, provider);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let file_s = file_path.to_string_lossy().into_owned();
        let missing_s = missing_path.to_string_lossy().into_owned();

        let bad_cases = tokio::task::spawn_blocking(move || {
            let paths = [
                "/api/local/kits/suggest".to_string(),
                "/api/local/kits/suggest?folder=".to_string(),
                format!("/api/local/kits/suggest?folder={missing_s}"),
                format!("/api/local/kits/suggest?folder={file_s}"),
            ];
            paths
                .into_iter()
                .map(|p| match ureq::get(&format!("{base}{p}")).call() {
                    Ok(r) => (p, r.status(), r.into_json::<Value>().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(c, r)) => {
                        (p, c, r.into_json::<Value>().unwrap_or(Value::Null))
                    }
                    Err(e) => panic!("{e}"),
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap();

        for (path, status, body) in bad_cases {
            assert_eq!(status, 400, "expected 400 for {path}, got {body}");
            assert_eq!(body["code"], "bad_request", "path={path}");
            assert!(
                body["error"].as_str().is_some_and(|m| !m.is_empty()),
                "expected plain error message for {path}"
            );
        }
    }

    #[tokio::test]
    async fn plugins_and_sessions_routes_never_expose_secrets_or_message_text() {
        struct TempBackedProvider {
            data_dir: PathBuf,
            home_dir: PathBuf,
        }

        struct FixedSessionsEnv {
            home: PathBuf,
            data: PathBuf,
        }

        impl eva_local::SessionsEnv for FixedSessionsEnv {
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

        impl LocalProvider for TempBackedProvider {
            fn doctor(&self, _fresh: bool) -> Result<eva_local::DoctorReport, eva_local::LocalError> {
                Ok(FakeProvider::sample_doctor())
            }
            fn hardware(&self, _fresh: bool) -> eva_local::HardwareReport {
                FakeProvider::sample_hardware()
            }
            fn servers(&self, _fresh: bool) -> eva_local::ServersReport {
                FakeProvider::sample_servers()
            }
            fn models(&self) -> Result<eva_local::ModelsReport, eva_local::LocalError> {
                Ok(FakeProvider::sample_models())
            }
            fn recommendation(
                &self,
                _fresh: bool,
            ) -> Result<eva_local::RecommendationReport, eva_local::LocalError> {
                Ok(FakeProvider::sample_recommendation())
            }
            fn machines(&self, _fresh: bool) -> eva_local::MachinesReport {
                FakeProvider::sample_machines()
            }
            fn check_machine(
                &self,
                name: &str,
            ) -> Result<eva_local::MachineCheckReport, eva_local::LocalError> {
                Err(eva_local::LocalError::NotFound(name.to_string()))
            }
            fn plugins(&self, _fresh: bool) -> Result<eva_local::PluginsReport, eva_local::LocalError> {
                eva_local::plugins_with_vault(&self.data_dir, eva_local::UnavailablePluginsVault)
            }
            fn plugin_tools(
                &self,
                account_id: &str,
            ) -> Result<PluginToolsReport, eva_local::LocalError> {
                Err(eva_local::LocalError::NotFound(format!(
                    "Unknown plugin account '{account_id}'."
                )))
            }
            fn set_plugin_allowed_tools(
                &self,
                account_id: &str,
                _allowed: Vec<String>,
            ) -> Result<PluginToolsReport, eva_local::LocalError> {
                Err(eva_local::LocalError::NotFound(format!(
                    "Unknown plugin account '{account_id}'."
                )))
            }
            fn kits(&self, _fresh: bool) -> eva_local::KitsReport {
                FakeProvider::sample_kits()
            }
            fn suggest_kits(
                &self,
                folder: &Path,
            ) -> Result<eva_local::KitSuggestionReport, eva_local::LocalError> {
                Ok(FakeProvider::sample_kit_suggestion(folder))
            }
            fn carry_session(
                &self,
                folder: &Path,
                id: &str,
            ) -> Result<eva_local::CarrySessionReport, eva_local::LocalError> {
                let env = FixedSessionsEnv {
                    home: self.home_dir.clone(),
                    data: self.data_dir.clone(),
                };
                let target_dir = self.data_dir.join("sessions");
                eva_local::carry_session_with(&env, folder, id, &target_dir)
            }
            fn lanes(&self, _fresh: bool) -> eva_local::LanesReport {
                FakeProvider::sample_lanes()
            }
            fn packs(&self, _fresh: bool) -> Result<eva_local::PacksReport, eva_local::LocalError> {
                Ok(eva_local::PacksReport {
                    checked_at: "2026-12-04T00:00:00Z".to_string(),
                    packs: Vec::new(),
                })
            }
            fn pack_plan(
                &self,
                id: &str,
                _without_local_model: bool,
                _download_own_model: bool,
                _fresh: bool,
            ) -> Result<eva_local::PackPlanReport, eva_local::LocalError> {
                Err(eva_local::LocalError::NotFound(format!(
                    "Unknown pack '{id}'."
                )))
            }
            fn pack_setup(
                &self,
                id: &str,
                _without_local_model: bool,
                _download_own_model: bool,
            ) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
                Err(eva_local::LocalError::NotFound(format!(
                    "Unknown pack '{id}'."
                )))
            }
            fn pack_job(
                &self,
                job: &str,
            ) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
                Err(eva_local::LocalError::NotFound(format!(
                    "Unknown pack setup job '{job}'."
                )))
            }
            fn pack_job_stop(
                &self,
                job: &str,
            ) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
                Err(eva_local::LocalError::NotFound(format!(
                    "Unknown pack setup job '{job}'."
                )))
            }
            fn pack_remove(
                &self,
                id: &str,
            ) -> Result<eva_local::PackRemoveReport, eva_local::LocalError> {
                Err(eva_local::LocalError::NotFound(format!(
                    "Unknown pack '{id}'."
                )))
            }
        }

        let tmp = TempDir::new("no-leak");
        let data_dir = tmp.path().join("data");
        let home_dir = tmp.path().join("home");
        let project = tmp.path().join("demo-repo");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&home_dir).unwrap();
        std::fs::create_dir_all(&project).unwrap();

        // Populate integrations.json with a GitHub account that has its token stored (no secret in file).
        let integrations = json!({
            "version": 1,
            "accounts": {
                "0123456789abcdef": {
                    "id": "0123456789abcdef",
                    "service": "github",
                    "label": "Work",
                    "name": "github-work",
                    "fields": {},
                    "has": { "token": true },
                    "created": "2026-12-04T00:00:00Z",
                    "updated": "2026-12-04T00:00:00Z",
                    "enabled": { "harnesses": {}, "projects": {} },
                    "read_only": true
                }
            }
        });
        std::fs::write(
            data_dir.join("integrations.json"),
            serde_json::to_vec_pretty(&integrations).unwrap(),
        )
        .unwrap();

        // Populate a real Claude Code transcript with distinctive message text.
        let private_body = "TRANSCRIPT_SECRET_BODY_MUST_NOT_APPEAR";
        let encoded = project
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>();
        let claude_dir = home_dir.join(".claude").join("projects").join(encoded);
        std::fs::create_dir_all(&claude_dir).unwrap();
        let transcript = format!(
            "{}\n{}\n",
            json!({
                "type": "user",
                "sessionId": "sess-no-leak",
                "cwd": project.to_string_lossy(),
                "timestamp": "2026-12-04T00:00:00Z",
                "message": { "role": "user", "content": "Refactor daemon routes" }
            }),
            json!({
                "type": "assistant",
                "sessionId": "sess-no-leak",
                "cwd": project.to_string_lossy(),
                "timestamp": "2026-12-04T00:01:00Z",
                "message": { "role": "assistant", "content": [{ "type": "text", "text": private_body }] }
            })
        );
        std::fs::write(claude_dir.join("sess-no-leak.jsonl"), transcript).unwrap();

        let secret_marker = "test-token-value-must-not-leak-0001";
        let _ = eva_plugins::Vault::put(
            &eva_plugins::FileVault::new(data_dir.join("vault.json")),
            "eva.plugins",
            "0123456789abcdef:token",
            secret_marker,
        );
        let cfg = Arc::new(EvaConfig::default());
        let provider = Arc::new(TempBackedProvider { data_dir, home_dir });
        let app: Router = routes_with_provider(cfg, provider);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let _ = (&project, private_body);
        let plugins_raw = tokio::task::spawn_blocking(move || {
            ureq::get(&format!("{base}/api/local/plugins"))
                .call()
                .unwrap()
                .into_string()
                .unwrap()
        })
        .await
        .unwrap();

        assert!(!plugins_raw.contains(secret_marker));
        assert!(!plugins_raw.contains(private_body));
        let plugins_report: eva_local::PluginsReport = serde_json::from_str(&plugins_raw).unwrap();
        let item = plugins_report
            .plugins
            .iter()
            .find(|p| p.id == "github")
            .unwrap();
        assert!(item.added);
        assert_eq!(item.account_id.as_deref(), Some("0123456789abcdef"));
        assert_eq!(item.accounts.len(), 1);
        assert_eq!(item.accounts[0].id, "0123456789abcdef");
        assert!(!item.needs_key);
        assert_eq!(item.key_state, eva_local::PluginKeyState::Unknown);
        let gitlab = plugins_report
            .plugins
            .iter()
            .find(|p| p.id == "gitlab")
            .unwrap();
        assert!(!gitlab.added);
        assert!(gitlab.needs_key);
        assert_eq!(gitlab.key_state, eva_local::PluginKeyState::Needed);
    }

    #[tokio::test]
    async fn carry_session_and_lanes_routes_honor_cf_access_idempotency_and_errors() {
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".to_string()];
        let cfg = Arc::new(cfg);
        let provider = Arc::new(FakeProvider::new());
        let app: Router = routes_with_provider(Arc::clone(&cfg), provider.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let tmp = TempDir::new("carry-lanes-route");
        let folder = tmp.path().to_string_lossy().into_owned();
        let valid_id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let missing_id = "a".repeat(64);

        let res = tokio::task::spawn_blocking(move || {
            let get_call = |path: &str, email: Option<&str>| -> (u16, Value) {
                let mut req = ureq::get(&format!("{base}{path}"));
                if let Some(e) = email {
                    req = req.set("cf-access-authenticated-user-email", e);
                }
                match req.call() {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };
            let post_call = |path: &str, email: Option<&str>, body: Value| -> (u16, Value) {
                let mut req = ureq::post(&format!("{base}{path}"));
                if let Some(e) = email {
                    req = req.set("cf-access-authenticated-user-email", e);
                }
                match req.send_json(body) {
                    Ok(r) => (r.status(), r.into_json().unwrap_or(Value::Null)),
                    Err(ureq::Error::Status(c, r)) => (c, r.into_json().unwrap_or(Value::Null)),
                    Err(e) => panic!("{e}"),
                }
            };

            vec![
                // Lanes: 403 without CF Access, 200 with CF Access + fresh=1.
                get_call("/api/local/lanes", None),
                get_call("/api/local/lanes?fresh=1", Some("owner@example.com")),
                // Carry: 403 without CF Access.
                post_call(
                    "/api/local/sessions/carry",
                    None,
                    json!({ "folder": folder, "id": valid_id }),
                ),
                // Carry: 200 first time and 200 idempotent second time.
                post_call(
                    "/api/local/sessions/carry",
                    Some("owner@example.com"),
                    json!({ "folder": folder, "id": valid_id }),
                ),
                post_call(
                    "/api/local/sessions/carry",
                    Some("owner@example.com"),
                    json!({ "folder": folder, "id": valid_id }),
                ),
                // Carry: 400 on nonexistent folder, blank id, malformed id.
                post_call(
                    "/api/local/sessions/carry",
                    Some("owner@example.com"),
                    json!({ "folder": "/nonexistent-folder-carry-test", "id": valid_id }),
                ),
                post_call(
                    "/api/local/sessions/carry",
                    Some("owner@example.com"),
                    json!({ "folder": folder, "id": "  " }),
                ),
                post_call(
                    "/api/local/sessions/carry",
                    Some("owner@example.com"),
                    json!({ "folder": folder, "id": "bad-id" }),
                ),
                // Carry: 404 on unknown valid 64-hex id.
                post_call(
                    "/api/local/sessions/carry",
                    Some("owner@example.com"),
                    json!({ "folder": folder, "id": missing_id }),
                ),
            ]
        })
        .await
        .unwrap();

        let codes: Vec<u16> = res.iter().map(|r| r.0).collect();
        assert_eq!(codes, [403, 200, 403, 200, 200, 400, 400, 400, 404]);

        let lanes_report: eva_local::LanesReport = serde_json::from_value(res[1].1.clone()).unwrap();
        assert_eq!(lanes_report.lanes.len(), 1);
        assert_eq!(lanes_report.lanes[0].host.as_deref(), Some("127.0.0.1"));
        assert_eq!(provider.lanes_fresh_calls.load(Ordering::SeqCst), 1);

        let carried_1: eva_local::CarrySessionReport =
            serde_json::from_value(res[3].1.clone()).unwrap();
        let carried_2: eva_local::CarrySessionReport =
            serde_json::from_value(res[4].1.clone()).unwrap();
        assert_eq!(carried_1.id, carried_2.id);
        assert_eq!(carried_1.continue_command, carried_2.continue_command);
        assert_eq!(carried_1.message_count, 5);
    }

    // -----------------------------------------------------------------------
    // Fake PackHost + full HTTP integration tests for /api/local/packs/*
    // -----------------------------------------------------------------------

    mod pack_http_tests {
        use super::*;

        use std::collections::{BTreeMap, HashMap};
        use std::io::{self, Cursor, Read};
        use std::sync::atomic::AtomicBool;
        use std::sync::Mutex;

        use eva_catalog::{
            Backend as CatBackend, CancelToken, Catalog, CatalogEntry, CatalogFile, CatalogFs,
            CatalogMemoryModel, CatalogMeta, CatalogSettings, DiskSpace, DownloadRegistry,
            FileRole, HttpClient, HttpError, HttpStream, KvPrecision, RealFs, Status, ToolCalling,
        };
        use eva_engines::{
            Asset, AssetCatalog, Backend as EngineBackend, CommandOutput, EngineError, EngineHost,
            System, LLAMA_REPO, LLAMA_TAG, LLAMA_TARGET,
        };
        use eva_hardware::{
            Backend as HwBackend, GpuInfo, GpuSource, GpuVendor, HardwareInfo, MemoryKind, OsKind,
            SCHEMA_VERSION,
        };
        use eva_packs::{PackError, PackHost};

        fn crc32(data: &[u8]) -> u32 {
            let mut crc: u32 = 0xFFFF_FFFF;
            for &byte in data {
                crc ^= u32::from(byte);
                for _ in 0..8 {
                    if crc & 1 != 0 {
                        crc = (crc >> 1) ^ 0xEDB8_8320;
                    } else {
                        crc >>= 1;
                    }
                }
            }
            !crc
        }

        fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
            let mut out = Vec::new();
            let mut central = Vec::new();
            for &(name, data) in entries {
                let name_bytes = name.as_bytes();
                let offset = out.len() as u32;
                let crc = crc32(data);
                let size = data.len() as u32;
                out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
                out.extend_from_slice(&20u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(&crc.to_le_bytes());
                out.extend_from_slice(&size.to_le_bytes());
                out.extend_from_slice(&size.to_le_bytes());
                out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
                out.extend_from_slice(&0u16.to_le_bytes());
                out.extend_from_slice(name_bytes);
                out.extend_from_slice(data);

                central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
                central.extend_from_slice(&20u16.to_le_bytes());
                central.extend_from_slice(&20u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&crc.to_le_bytes());
                central.extend_from_slice(&size.to_le_bytes());
                central.extend_from_slice(&size.to_le_bytes());
                central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u16.to_le_bytes());
                central.extend_from_slice(&0u32.to_le_bytes());
                central.extend_from_slice(&offset.to_le_bytes());
                central.extend_from_slice(name_bytes);
            }
            let cd_offset = out.len() as u32;
            let cd_size = central.len() as u32;
            let count = entries.len() as u16;
            out.extend_from_slice(&central);
            out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&cd_size.to_le_bytes());
            out.extend_from_slice(&cd_offset.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out
        }

        fn sha256_hex(input: &[u8]) -> String {
            const K: [u32; 64] = [
                0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1,
                0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
                0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
                0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
                0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
                0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
                0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
                0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
                0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
                0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
                0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
            ];
            let mut h: [u32; 8] = [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c,
                0x1f83d9ab, 0x5be0cd19,
            ];
            let bit_len = (input.len() as u64).wrapping_mul(8);
            let mut msg = input.to_vec();
            msg.push(0x80);
            while (msg.len() % 64) != 56 {
                msg.push(0);
            }
            msg.extend_from_slice(&bit_len.to_be_bytes());
            for chunk in msg.chunks_exact(64) {
                let mut w = [0u32; 64];
                for i in 0..16 {
                    w[i] = u32::from_be_bytes([
                        chunk[i * 4],
                        chunk[i * 4 + 1],
                        chunk[i * 4 + 2],
                        chunk[i * 4 + 3],
                    ]);
                }
                for i in 16..64 {
                    let s0 =
                        w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                    let s1 =
                        w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                    w[i] = w[i - 16]
                        .wrapping_add(s0)
                        .wrapping_add(w[i - 7])
                        .wrapping_add(s1);
                }
                let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
                for i in 0..64 {
                    let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
                    let ch = (e & f) ^ ((!e) & g);
                    let t1 = hh
                        .wrapping_add(s1)
                        .wrapping_add(ch)
                        .wrapping_add(K[i])
                        .wrapping_add(w[i]);
                    let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
                    let maj = (a & b) ^ (a & c) ^ (b & c);
                    let t2 = s0.wrapping_add(maj);
                    hh = g;
                    g = f;
                    f = e;
                    e = d.wrapping_add(t1);
                    d = c;
                    c = b;
                    b = a;
                    a = t1.wrapping_add(t2);
                }
                h[0] = h[0].wrapping_add(a);
                h[1] = h[1].wrapping_add(b);
                h[2] = h[2].wrapping_add(c);
                h[3] = h[3].wrapping_add(d);
                h[4] = h[4].wrapping_add(e);
                h[5] = h[5].wrapping_add(f);
                h[6] = h[6].wrapping_add(g);
                h[7] = h[7].wrapping_add(hh);
            }
            let mut hex = String::with_capacity(64);
            for word in h {
                hex.push_str(&format!("{word:08x}"));
            }
            hex
        }

        fn hw_gpu_16gb() -> HardwareInfo {
            HardwareInfo {
                schema: SCHEMA_VERSION,
                os: OsKind::Linux,
                arch: "x86_64".to_string(),
                cpu: "Generic Desktop CPU".to_string(),
                cpu_cores: 12,
                ram_gib: 32.0,
                ram_free_gib: 24.0,
                unified: false,
                gpus: vec![GpuInfo::new(
                    GpuVendor::Nvidia,
                    "Sample 16 GB Card",
                    Some(16.0),
                    Some(15.2),
                    GpuSource::NvidiaSmi,
                    None,
                    Some("560.0".to_string()),
                )],
                primary: Some(0),
                gpu_vendor: GpuVendor::Nvidia,
                backend: HwBackend::Cuda,
                memory_kind: MemoryKind::Vram,
                memory_gib: Some(16.0),
                free_gib: Some(15.2),
                working_set_gib: None,
                working_set_source: None,
                label: "Sample 16 GB Card".to_string(),
                unknown: Vec::new(),
                notes: Vec::new(),
            }
        }

        fn hw_tiny_4gb() -> HardwareInfo {
            HardwareInfo {
                schema: SCHEMA_VERSION,
                os: OsKind::Linux,
                arch: "x86_64".to_string(),
                cpu: "Tiny CPU".to_string(),
                cpu_cores: 2,
                ram_gib: 4.0,
                ram_free_gib: 2.5,
                unified: false,
                gpus: Vec::new(),
                primary: None,
                gpu_vendor: GpuVendor::None,
                backend: HwBackend::Cpu,
                memory_kind: MemoryKind::Ram,
                memory_gib: Some(4.0),
                free_gib: Some(2.5),
                working_set_gib: None,
                working_set_source: None,
                label: "4 GiB RAM, CPU only".to_string(),
                unknown: Vec::new(),
                notes: Vec::new(),
            }
        }

        struct FakeDiskSpace {
            free: u64,
        }

        impl DiskSpace for FakeDiskSpace {
            fn free_bytes(&self, _folder: &Path) -> io::Result<u64> {
                Ok(self.free)
            }
        }

        struct GatedReader {
            inner: Cursor<Vec<u8>>,
            chunk_size: usize,
            gate: Option<Arc<AtomicBool>>,
        }

        impl Read for GatedReader {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if let Some(ref gate) = self.gate {
                    while !gate.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                let max_len = buf.len().min(self.chunk_size.max(1));
                self.inner.read(&mut buf[..max_len])
            }
        }

        struct FakeHttpClient {
            responses: HashMap<String, Vec<u8>>,
            total_calls: AtomicUsize,
            gate_on_model: Option<Arc<AtomicBool>>,
        }

        impl FakeHttpClient {
            fn new(gate_on_model: Option<Arc<AtomicBool>>) -> Self {
                Self {
                    responses: HashMap::new(),
                    total_calls: AtomicUsize::new(0),
                    gate_on_model,
                }
            }

            fn insert(&mut self, url: impl Into<String>, body: Vec<u8>) {
                self.responses.insert(url.into(), body);
            }

            fn calls(&self) -> usize {
                self.total_calls.load(Ordering::SeqCst)
            }
        }

        impl HttpClient for FakeHttpClient {
            fn get(
                &self,
                url: &str,
                headers: &[(String, String)],
                _timeout: Duration,
            ) -> Result<HttpStream, HttpError> {
                self.total_calls.fetch_add(1, Ordering::SeqCst);
                let Some(data) = self.responses.get(url) else {
                    return Ok(HttpStream {
                        status: 404,
                        headers: BTreeMap::new(),
                        body: Box::new(Cursor::new(Vec::new())),
                    });
                };
                let mut start = 0usize;
                for (k, v) in headers {
                    if k.eq_ignore_ascii_case("range") {
                        if let Some(rest) = v.strip_prefix("bytes=") {
                            if let Some(from) = rest.strip_suffix('-') {
                                if let Ok(n) = from.parse::<usize>() {
                                    start = n.min(data.len());
                                }
                            }
                        }
                    }
                }
                let slice = data[start..].to_vec();
                let mut resp_headers = BTreeMap::new();
                resp_headers.insert("content-length".to_string(), slice.len().to_string());
                let status = if start > 0 { 206 } else { 200 };
                let gate = if url.contains("/resolve/main/") {
                    self.gate_on_model.clone()
                } else {
                    None
                };
                Ok(HttpStream {
                    status,
                    headers: resp_headers,
                    body: Box::new(GatedReader {
                        inner: Cursor::new(slice),
                        chunk_size: 4096,
                        gate,
                    }),
                })
            }
        }

        struct FakeEngineHost {
            free_bytes: u64,
            http: FakeHttpClient,
        }

        impl EngineHost for FakeEngineHost {
            fn system(&self) -> System {
                System::Linux
            }
            fn arch(&self) -> String {
                "x86_64".to_string()
            }
            fn which(&self, _program: &str) -> Option<PathBuf> {
                None
            }
            fn file_exists(&self, path: &Path) -> bool {
                path.is_file()
            }
            fn env_var(&self, _key: &str) -> Option<String> {
                None
            }
            fn run_command(
                &self,
                _program: &Path,
                _args: &[&str],
                _env: &[(&str, &str)],
                _timeout: Duration,
            ) -> io::Result<CommandOutput> {
                Ok(CommandOutput {
                    status: 1,
                    stdout: String::new(),
                    stderr: "not found".to_string(),
                })
            }
            fn run_command_cancellable(
                &self,
                _program: &Path,
                _args: &[&str],
                _env: &[(&str, &str)],
                _cancel: Option<&CancelToken>,
            ) -> Result<i32, EngineError> {
                Ok(0)
            }
            fn linux_drm_root(&self) -> PathBuf {
                PathBuf::from("/nonexistent-drm-root-for-tests")
            }
            fn linux_find_vulkan_library(&self) -> bool {
                false
            }
            fn windows_display_adapters(&self) -> Vec<(String, String)> {
                Vec::new()
            }
            fn free_space(&self, _path: &Path) -> io::Result<u64> {
                Ok(self.free_bytes)
            }
            fn http_client(&self) -> &dyn HttpClient {
                &self.http
            }
        }

        struct FakePackHost {
            engine: FakeEngineHost,
            disk: FakeDiskSpace,
            fs: RealFs,
            model_catalog: Catalog,
            engine_catalog: AssetCatalog,
            registry: DownloadRegistry,
            _lock: Mutex<()>,
        }

        impl FakePackHost {
            fn new(model_bytes: Vec<u8>, gate_on_model: Option<Arc<AtomicBool>>) -> Self {
                let engine_zip = build_stored_zip(&[
                    ("llama-server", b"#!/bin/sh\necho ok\n"),
                    ("llama-server.exe", b"fake-exe"),
                ]);
                let engine_sha = sha256_hex(&engine_zip);
                let asset = Asset::new(
                    LLAMA_REPO,
                    LLAMA_TAG,
                    "llama-test-cpu.zip",
                    LLAMA_TARGET,
                    engine_sha,
                    engine_zip.len() as u64,
                );
                let engine_url = asset.download_url();

                let mut engine_catalog = AssetCatalog {
                    llama: BTreeMap::new(),
                    unsloth: BTreeMap::new(),
                    strata: BTreeMap::new(),
                };
                engine_catalog
                    .llama
                    .insert((System::Linux, EngineBackend::Cpu), vec![asset.clone()]);
                engine_catalog
                    .llama
                    .insert((System::Linux, EngineBackend::Cuda), vec![asset]);

                let model_sha = sha256_hex(&model_bytes);
                let model_repo = "example/test-model";
                let model_file = "test-model.gguf";
                let model_url = format!(
                    "{}/{model_repo}/resolve/main/{model_file}",
                    eva_catalog::DEFAULT_HUB
                );

                let entry = CatalogEntry {
                    id: "test-small".to_string(),
                    model: "test-small".to_string(),
                    label: "Test Small Model".to_string(),
                    repo: model_repo.to_string(),
                    revision: "main".to_string(),
                    engine: "llama.cpp".to_string(),
                    licence: "Apache-2.0".to_string(),
                    licence_note: String::new(),
                    backends: vec![CatBackend::Cpu, CatBackend::Cuda, CatBackend::Vulkan],
                    min_memory_gib: 8.0,
                    rank: 1,
                    status: Status::Measured,
                    tool_calling: ToolCalling::Good,
                    why: "Synthetic test model.".to_string(),
                    settings: CatalogSettings {
                        engine: "llama.cpp".to_string(),
                        kv: "q8_0".to_string(),
                        draft: false,
                        lora: false,
                        vision: false,
                        context: 32_768,
                        thinking: None,
                        engine_args: None,
                    },
                    kv: KvPrecision::Q8_0,
                    extras: Vec::new(),
                    files: vec![CatalogFile {
                        repo: model_repo.to_string(),
                        revision: "main".to_string(),
                        path: model_file.to_string(),
                        name: model_file.to_string(),
                        bytes: model_bytes.len() as u64,
                        sha256: Some(model_sha),
                        role: FileRole::Weights,
                    }],
                    download_bytes: model_bytes.len() as u64,
                    resident_bytes: 5 * 1024 * 1024 * 1024,
                    lora_bytes: 0,
                    memory_model: CatalogMemoryModel::Measured { need_gib: 6.0 },
                    drafter: Vec::new(),
                    evidence: None,
                    measured_on: None,
                };

                let mut http = FakeHttpClient::new(gate_on_model);
                http.insert(engine_url, engine_zip);
                http.insert(model_url, model_bytes);

                Self {
                    engine: FakeEngineHost {
                        free_bytes: 200 * 1024 * 1024 * 1024,
                        http,
                    },
                    disk: FakeDiskSpace {
                        free: 200 * 1024 * 1024 * 1024,
                    },
                    fs: RealFs,
                    model_catalog: Catalog {
                        meta: CatalogMeta {
                            schema: 1,
                            updated: "2026-01-01".to_string(),
                            engine_build: LLAMA_TAG.to_string(),
                        },
                        entries: vec![entry],
                    },
                    engine_catalog,
                    registry: DownloadRegistry::new(),
                    _lock: Mutex::new(()),
                }
            }

            fn http_calls(&self) -> usize {
                self.engine.http.calls()
            }
        }

        impl PackHost for FakePackHost {
            fn engine_host(&self) -> &dyn EngineHost {
                &self.engine
            }
            fn http_client(&self) -> &dyn HttpClient {
                &self.engine.http
            }
            fn disk_space(&self) -> &dyn DiskSpace {
                &self.disk
            }
            fn catalog_fs(&self) -> &dyn CatalogFs {
                &self.fs
            }
            fn model_catalog(&self) -> Result<Catalog, PackError> {
                Ok(self.model_catalog.clone())
            }
            fn engine_catalog(&self) -> AssetCatalog {
                self.engine_catalog.clone()
            }
            fn download_registry(&self) -> Option<&DownloadRegistry> {
                Some(&self.registry)
            }
        }

        fn req_json(
            method: &str,
            url: &str,
            token: Option<&str>,
            body: Option<Value>,
        ) -> (u16, Option<String>, Value) {
            let mut req = match method {
                "GET" => ureq::get(url),
                "POST" => ureq::post(url),
                "DELETE" => ureq::delete(url),
                other => panic!("unsupported method {other}"),
            };
            if let Some(t) = token {
                req = req.set("authorization", &format!("Bearer {t}"));
            }
            let resp = match body {
                Some(b) => req.send_json(b),
                None => req.call(),
            };
            match resp {
                Ok(r) => (
                    r.status(),
                    r.header("www-authenticate").map(ToString::to_string),
                    r.into_json().unwrap_or(Value::Null),
                ),
                Err(ureq::Error::Status(code, r)) => (
                    code,
                    r.header("www-authenticate").map(ToString::to_string),
                    r.into_json().unwrap_or(Value::Null),
                ),
                Err(e) => panic!("{method} {url} failed: {e}"),
            }
        }

        #[tokio::test]
        async fn packs_routes_token_shapes_lifecycle_stop_resume_409_and_shared_remove() {
            let tmp = TempDir::new("packs-http");
            let data_dir = tmp.path().join("data");
            let models_dir = data_dir.join("models");
            std::fs::create_dir_all(&data_dir).unwrap();

            let gate = Arc::new(AtomicBool::new(false));
            let host = Arc::new(FakePackHost::new(
                vec![b'p'; 24 * 1024],
                Some(Arc::clone(&gate)),
            ));
            let cfg = Arc::new(EvaConfig::default());
            let provider = Arc::new(RealLocalProvider::with_pack_host(
                Arc::clone(&cfg),
                Arc::clone(&host) as Arc<dyn eva_local::PackHost + Send + Sync>,
                data_dir.clone(),
                models_dir.clone(),
                hw_gpu_16gb(),
            ));
            let app = bearer_app(
                Arc::clone(&cfg),
                provider,
                "pack-secret-token",
                tmp.path().join("eva.db"),
            );

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

            let host_ref = Arc::clone(&host);
            let gate_ref = Arc::clone(&gate);
            tokio::task::spawn_blocking(move || {
                let tok = Some("pack-secret-token");

                // 1. Every pack route requires the bearer token (401 + WWW-Authenticate: Bearer).
                for (method, path) in [
                    ("GET", "/api/local/packs"),
                    ("GET", "/api/local/packs/coding-helper/plan"),
                    ("POST", "/api/local/packs/coding-helper/setup"),
                    ("GET", "/api/local/packs/jobs/pack-job-1"),
                    ("POST", "/api/local/packs/jobs/pack-job-1/stop"),
                    ("DELETE", "/api/local/packs/coding-helper"),
                ] {
                    let (status, www, _) = req_json(method, &format!("{base}{path}"), None, None);
                    assert_eq!(status, 401, "{method} {path} without token");
                    assert_eq!(www.as_deref(), Some("Bearer"));
                    let (status_bad, _, _) =
                        req_json(method, &format!("{base}{path}"), Some("wrong"), None);
                    assert_eq!(status_bad, 401, "{method} {path} with wrong token");
                }

                // 2. GET /api/local/packs and GET /api/local/packs/{id}/plan perform zero HTTP fetches.
                let (st, _, list_val) =
                    req_json("GET", &format!("{base}/api/local/packs"), tok, None);
                assert_eq!(st, 200);
                let list: eva_local::PacksReport = serde_json::from_value(list_val).unwrap();
                assert!(!list.checked_at.is_empty());
                assert!(list.packs.len() >= 5);
                let coding = list
                    .packs
                    .iter()
                    .find(|p| p.id == "coding-helper")
                    .expect("coding-helper");
                assert_eq!(coding.status, eva_local::LocalPackStatus::NotSetUp);
                assert!(coding.download_bytes > 0);
                assert!(!coding.needs.is_empty());

                let (st, _, plan_val) = req_json(
                    "GET",
                    &format!("{base}/api/local/packs/coding-helper/plan"),
                    tok,
                    None,
                );
                assert_eq!(st, 200);
                let plan: eva_local::PackPlanReport = serde_json::from_value(plan_val).unwrap();
                assert!(plan.can_apply);
                assert!(plan.total_download_bytes > 0);
                assert!(matches!(
                    plan.local_model,
                    eva_local::LocalPackModel::Selected { .. }
                ));
                assert_eq!(host_ref.http_calls(), 0, "GET routes must not fetch");

                // Unknown pack plan -> 404.
                let (st, _, err_val) = req_json(
                    "GET",
                    &format!("{base}/api/local/packs/no-such-pack/plan"),
                    tok,
                    None,
                );
                assert_eq!(st, 404);
                assert_eq!(err_val["code"], "not_found");

                // 3. POST /api/local/packs/coding-helper/setup starts background job (202).
                let (st, _, start_val) = req_json(
                    "POST",
                    &format!("{base}/api/local/packs/coding-helper/setup"),
                    tok,
                    None,
                );
                assert_eq!(st, 202);
                let started: eva_local::PackJobReport = serde_json::from_value(start_val).unwrap();
                assert!(started.state.is_active());
                let job_id = started.job_id.clone();

                // 4. Second setup while one is running -> 409 Conflict with plain sentence.
                let (st, _, conflict_val) = req_json(
                    "POST",
                    &format!("{base}/api/local/packs/private-chat/setup"),
                    tok,
                    None,
                );
                assert_eq!(st, 409);
                assert_eq!(conflict_val["code"], "conflict");
                assert!(conflict_val["error"]
                    .as_str()
                    .is_some_and(|m| !m.is_empty()));

                // Wait until the engine step finishes and job reaches step 2 (model download gate).
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let (st, _, poll_val) = req_json(
                        "GET",
                        &format!("{base}/api/local/packs/jobs/{job_id}"),
                        tok,
                        None,
                    );
                    assert_eq!(st, 200);
                    let snap: eva_local::PackJobReport = serde_json::from_value(poll_val).unwrap();
                    if snap.step_index >= 2 || !snap.state.is_active() {
                        break;
                    }
                    assert!(Instant::now() < deadline, "timed out waiting for step 2");
                    std::thread::sleep(Duration::from_millis(10));
                }

                // 5. POST /api/local/packs/jobs/{job}/stop stops cleanly.
                let (st, _, stop_val) = req_json(
                    "POST",
                    &format!("{base}/api/local/packs/jobs/{job_id}/stop"),
                    tok,
                    None,
                );
                assert_eq!(st, 200);
                let stopping: eva_local::PackJobReport = serde_json::from_value(stop_val).unwrap();
                assert!(stopping.cancel_requested);
                gate_ref.store(true, Ordering::SeqCst);

                let deadline = Instant::now() + Duration::from_secs(5);
                let stopped = loop {
                    let (_, _, poll_val) = req_json(
                        "GET",
                        &format!("{base}/api/local/packs/jobs/{job_id}"),
                        tok,
                        None,
                    );
                    let snap: eva_local::PackJobReport = serde_json::from_value(poll_val).unwrap();
                    if !snap.state.is_active() {
                        break snap;
                    }
                    assert!(Instant::now() < deadline, "timed out waiting for stop");
                    std::thread::sleep(Duration::from_millis(10));
                };
                assert_eq!(stopped.state, eva_local::PackJobState::Stopped);
                assert!(stopped.error.is_none());

                // Pack now shows as partly_set_up.
                let (_, _, mid_val) =
                    req_json("GET", &format!("{base}/api/local/packs"), tok, None);
                let mid: eva_local::PacksReport = serde_json::from_value(mid_val).unwrap();
                let coding = mid.packs.iter().find(|p| p.id == "coding-helper").unwrap();
                assert!(matches!(
                    coding.status,
                    eva_local::LocalPackStatus::PartlySetUp { .. }
                ));

                // 6. Start again -> continues where it stopped and finishes.
                let (st, _, resume_val) = req_json(
                    "POST",
                    &format!("{base}/api/local/packs/coding-helper/setup"),
                    tok,
                    Some(json!({ "without_local_model": false })),
                );
                assert_eq!(st, 202);
                let resumed: eva_local::PackJobReport = serde_json::from_value(resume_val).unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                let done = loop {
                    let (_, _, poll_val) = req_json(
                        "GET",
                        &format!("{base}/api/local/packs/jobs/{}", resumed.job_id),
                        tok,
                        None,
                    );
                    let snap: eva_local::PackJobReport = serde_json::from_value(poll_val).unwrap();
                    if !snap.state.is_active() {
                        break snap;
                    }
                    assert!(Instant::now() < deadline, "timed out waiting for resume");
                    std::thread::sleep(Duration::from_millis(10));
                };
                assert_eq!(done.state, eva_local::PackJobState::Done);
                assert_eq!(done.overall_done_bytes, done.overall_total_bytes);

                let (_, _, ready_val) =
                    req_json("GET", &format!("{base}/api/local/packs"), tok, None);
                let ready: eva_local::PacksReport = serde_json::from_value(ready_val).unwrap();
                let coding = ready
                    .packs
                    .iter()
                    .find(|p| p.id == "coding-helper")
                    .unwrap();
                assert_eq!(coding.status, eva_local::LocalPackStatus::Ready);

                // 7. Set up private-chat (shares the same model and engine), then DELETE coding-helper.
                let (st, _, p2_val) = req_json(
                    "POST",
                    &format!("{base}/api/local/packs/private-chat/setup"),
                    tok,
                    None,
                );
                assert_eq!(st, 202);
                let p2: eva_local::PackJobReport = serde_json::from_value(p2_val).unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let (_, _, poll_val) = req_json(
                        "GET",
                        &format!("{base}/api/local/packs/jobs/{}", p2.job_id),
                        tok,
                        None,
                    );
                    let snap: eva_local::PackJobReport = serde_json::from_value(poll_val).unwrap();
                    if !snap.state.is_active() {
                        assert_eq!(snap.state, eva_local::PackJobState::Done);
                        break;
                    }
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(10));
                }

                let (st, _, del_val) = req_json(
                    "DELETE",
                    &format!("{base}/api/local/packs/coding-helper"),
                    tok,
                    None,
                );
                assert_eq!(st, 200);
                let removed: eva_local::PackRemoveReport = serde_json::from_value(del_val).unwrap();
                assert!(removed.was_installed);
                assert!(!removed.removed_files.is_empty());
                assert!(removed
                    .kept_shared_files
                    .iter()
                    .any(|p| p.ends_with("test-model.gguf")));
            })
            .await
            .unwrap();
        }

        #[tokio::test]
        async fn pack_plan_reports_no_fit_on_small_machine_and_jobs_vanish_after_restart() {
            let tmp = TempDir::new("packs-nofit");
            let data_dir = tmp.path().join("data");
            let models_dir = data_dir.join("models");
            std::fs::create_dir_all(&data_dir).unwrap();

            let host = Arc::new(FakePackHost::new(vec![b'q'; 4096], None));
            let cfg = Arc::new(EvaConfig::default());
            let provider = Arc::new(RealLocalProvider::with_pack_host(
                Arc::clone(&cfg),
                Arc::clone(&host) as Arc<dyn eva_local::PackHost + Send + Sync>,
                data_dir.clone(),
                models_dir.clone(),
                hw_tiny_4gb(),
            ));
            let app: Router = routes_with_provider(Arc::clone(&cfg), provider);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

            tokio::task::spawn_blocking(move || {
                // private-chat cannot fit on 4 GiB RAM.
                let (st, _, plan_val) = req_json(
                    "GET",
                    &format!("{base}/api/local/packs/private-chat/plan"),
                    None,
                    None,
                );
                assert_eq!(st, 200);
                let plan: eva_local::PackPlanReport = serde_json::from_value(plan_val).unwrap();
                assert!(!plan.can_apply);
                assert!(plan.refusal.is_some());
                assert!(matches!(
                    plan.local_model,
                    eva_local::LocalPackModel::NoFit { .. }
                ));

                // Starting setup for a refused plan returns 400.
                let (st, _, err_val) = req_json(
                    "POST",
                    &format!("{base}/api/local/packs/private-chat/setup"),
                    None,
                    None,
                );
                assert_eq!(st, 400);
                assert_eq!(err_val["code"], "bad_request");

                // Unknown job id (such as after a daemon restart) returns 404.
                let (st, _, err_val) = req_json(
                    "GET",
                    &format!("{base}/api/local/packs/jobs/pack-job-999"),
                    None,
                    None,
                );
                assert_eq!(st, 404);
                assert_eq!(err_val["code"], "not_found");
            })
            .await
            .unwrap();
        }

        #[tokio::test]
        async fn pack_routes_reflect_reachable_local_lane_download_own_model_and_paid_lane() {
            let tmp = TempDir::new("packs-ctx");
            let data_dir = tmp.path().join("data");
            let models_dir = data_dir.join("models");
            std::fs::create_dir_all(&data_dir).unwrap();

            // 1. Reachable local OpenAI lane on 127.0.0.1, no paid lane.
            let mut cfg_local = EvaConfig::default();
            cfg_local.lanes = vec![serde_json::from_value(json!({
                "id": "local_srv",
                "label": "Local Server",
                "kind": "openai",
                "enabled": true,
                "base_url": "http://127.0.0.1:8080/v1",
                "model": "qwen-local"
            }))
            .unwrap()];
            let lanes_reachable: eva_local::LanesReport = serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "lanes": [
                    {
                        "id": "local_srv",
                        "label": "Local Server",
                        "kind": "OpenAI-compatible server",
                        "enabled": true,
                        "read_only": false,
                        "host": "127.0.0.1",
                        "reachable": true,
                        "needs_reauth": false,
                        "detail": "reachable"
                    }
                ]
            }))
            .unwrap();

            let host = Arc::new(FakePackHost::new(vec![b'm'; 4096], None));
            let cfg_local = Arc::new(cfg_local);
            let provider = Arc::new(
                RealLocalProvider::with_pack_host(
                    Arc::clone(&cfg_local),
                    Arc::clone(&host) as Arc<dyn eva_local::PackHost + Send + Sync>,
                    data_dir.clone(),
                    models_dir.clone(),
                    hw_gpu_16gb(),
                )
                .with_lanes_override(lanes_reachable),
            );
            let app: Router = routes_with_provider(Arc::clone(&cfg_local), provider);
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

            tokio::task::spawn_blocking(move || {
                // List: private-chat offers the existing local server; paid-chat is NOT ready.
                let (st, _, list_val) =
                    req_json("GET", &format!("{base}/api/local/packs"), None, None);
                assert_eq!(st, 200);
                let list: eva_local::PacksReport = serde_json::from_value(list_val).unwrap();
                let private = list.packs.iter().find(|p| p.id == "private-chat").unwrap();
                match &private.local_model {
                    eva_local::LocalPackModel::ExistingServer {
                        label,
                        address,
                        model,
                        ..
                    } => {
                        assert_eq!(label, "Local Server");
                        assert_eq!(address, "http://127.0.0.1:8080/v1");
                        assert_eq!(model, "qwen-local");
                    }
                    other => panic!("expected ExistingServer, got {other:?}"),
                }
                assert_eq!(private.download_bytes, 0);

                // Set up paid-chat with no paid lane -> must be PartlySetUp, NOT Ready.
                let (st, _, paid_setup_val) = req_json(
                    "POST",
                    &format!("{base}/api/local/packs/paid-chat/setup"),
                    None,
                    None,
                );
                assert_eq!(st, 202);
                let paid_job: eva_local::PackJobReport =
                    serde_json::from_value(paid_setup_val).unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let (_, _, poll_val) = req_json(
                        "GET",
                        &format!("{base}/api/local/packs/jobs/{}", paid_job.job_id),
                        None,
                        None,
                    );
                    let snap: eva_local::PackJobReport = serde_json::from_value(poll_val).unwrap();
                    if !snap.state.is_active() {
                        assert_eq!(snap.state, eva_local::PackJobState::Done);
                        break;
                    }
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(10));
                }
                let (st, _, list_after_paid_val) =
                    req_json("GET", &format!("{base}/api/local/packs"), None, None);
                assert_eq!(st, 200);
                let list_after_paid: eva_local::PacksReport =
                    serde_json::from_value(list_after_paid_val).unwrap();
                let paid = list_after_paid
                    .packs
                    .iter()
                    .find(|p| p.id == "paid-chat")
                    .unwrap();
                assert!(
                    matches!(paid.status, eva_local::LocalPackStatus::PartlySetUp { .. }),
                    "paid-chat must be PartlySetUp (not Ready) when no paid lane is configured, got {:?}",
                    paid.status
                );

                // Plan default uses existing server (0 download); ?download_own_model=1 selects own model.
                let (st, _, plan_default_val) = req_json(
                    "GET",
                    &format!("{base}/api/local/packs/private-chat/plan"),
                    None,
                    None,
                );
                assert_eq!(st, 200);
                let plan_default: eva_local::PackPlanReport =
                    serde_json::from_value(plan_default_val).unwrap();
                assert!(matches!(
                    plan_default.local_model,
                    eva_local::LocalPackModel::ExistingServer { .. }
                ));
                assert_eq!(plan_default.total_download_bytes, 0);

                let (st, _, plan_own_val) = req_json(
                    "GET",
                    &format!("{base}/api/local/packs/private-chat/plan?download_own_model=1"),
                    None,
                    None,
                );
                assert_eq!(st, 200);
                let plan_own: eva_local::PackPlanReport =
                    serde_json::from_value(plan_own_val).unwrap();
                assert!(matches!(
                    plan_own.local_model,
                    eva_local::LocalPackModel::Selected { .. }
                ));
                assert!(plan_own.total_download_bytes > 0);

                // POST /setup with {"download_own_model": true} downloads the pack's own model.
                let (st, _, setup_val) = req_json(
                    "POST",
                    &format!("{base}/api/local/packs/private-chat/setup"),
                    None,
                    Some(json!({ "download_own_model": true })),
                );
                assert_eq!(st, 202);
                let job: eva_local::PackJobReport = serde_json::from_value(setup_val).unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                let done = loop {
                    let (_, _, poll_val) = req_json(
                        "GET",
                        &format!("{base}/api/local/packs/jobs/{}", job.job_id),
                        None,
                        None,
                    );
                    let snap: eva_local::PackJobReport = serde_json::from_value(poll_val).unwrap();
                    if !snap.state.is_active() {
                        break snap;
                    }
                    assert!(Instant::now() < deadline, "timed out waiting for own model setup");
                    std::thread::sleep(Duration::from_millis(10));
                };
                assert_eq!(done.state, eva_local::PackJobState::Done);
                assert!(done.overall_done_bytes > 0, "expected model download bytes");
            })
            .await
            .unwrap();

            // 2. Unreachable local lane + configured paid lane -> private-chat selects download,
            //    paid-chat reports Ready.
            let tmp2 = TempDir::new("packs-ctx-paid");
            let data_dir2 = tmp2.path().join("data");
            let models_dir2 = data_dir2.join("models");
            std::fs::create_dir_all(&data_dir2).unwrap();

            let mut cfg_paid = EvaConfig::default();
            cfg_paid.lanes = vec![
                serde_json::from_value(json!({
                    "id": "local_down",
                    "label": "Down Local",
                    "kind": "openai",
                    "enabled": true,
                    "base_url": "http://127.0.0.1:8081/v1",
                    "model": "qwen-down"
                }))
                .unwrap(),
                serde_json::from_value(json!({
                    "id": "cloud_paid",
                    "label": "Cloud Paid",
                    "kind": "openai",
                    "enabled": true,
                    "base_url": "https://api.example.com/v1",
                    "model": "paid-model",
                    "api_key": "demo-key"
                }))
                .unwrap(),
            ];
            let lanes_down: eva_local::LanesReport = serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "lanes": [
                    {
                        "id": "local_down",
                        "label": "Down Local",
                        "kind": "OpenAI-compatible server",
                        "enabled": true,
                        "read_only": false,
                        "host": "127.0.0.1",
                        "reachable": false,
                        "needs_reauth": false,
                        "detail": "unreachable"
                    }
                ]
            }))
            .unwrap();

            let host2 = Arc::new(FakePackHost::new(vec![b'm'; 4096], None));
            let cfg_paid = Arc::new(cfg_paid);
            let provider2 = Arc::new(
                RealLocalProvider::with_pack_host(
                    Arc::clone(&cfg_paid),
                    Arc::clone(&host2) as Arc<dyn eva_local::PackHost + Send + Sync>,
                    data_dir2,
                    models_dir2,
                    hw_gpu_16gb(),
                )
                .with_lanes_override(lanes_down),
            );
            let app2: Router = routes_with_provider(Arc::clone(&cfg_paid), provider2);
            let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base2 = format!("http://{}", listener2.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener2, app2).await.unwrap() });

            tokio::task::spawn_blocking(move || {
                let (st, _, list_val) =
                    req_json("GET", &format!("{base2}/api/local/packs"), None, None);
                assert_eq!(st, 200);
                let list: eva_local::PacksReport = serde_json::from_value(list_val).unwrap();
                let private = list.packs.iter().find(|p| p.id == "private-chat").unwrap();
                assert!(
                    matches!(private.local_model, eva_local::LocalPackModel::Selected { .. }),
                    "unreachable local lane must not be offered as existing server"
                );
                // Set up paid-chat with a paid lane configured -> must report Ready.
                let (st, _, paid_setup_val) = req_json(
                    "POST",
                    &format!("{base2}/api/local/packs/paid-chat/setup"),
                    None,
                    None,
                );
                assert_eq!(st, 202);
                let paid_job: eva_local::PackJobReport =
                    serde_json::from_value(paid_setup_val).unwrap();
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let (_, _, poll_val) = req_json(
                        "GET",
                        &format!("{base2}/api/local/packs/jobs/{}", paid_job.job_id),
                        None,
                        None,
                    );
                    let snap: eva_local::PackJobReport = serde_json::from_value(poll_val).unwrap();
                    if !snap.state.is_active() {
                        assert_eq!(snap.state, eva_local::PackJobState::Done);
                        break;
                    }
                    assert!(Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(10));
                }
                let (st, _, list_val2) =
                    req_json("GET", &format!("{base2}/api/local/packs"), None, None);
                assert_eq!(st, 200);
                let list2: eva_local::PacksReport = serde_json::from_value(list_val2).unwrap();
                let paid = list2.packs.iter().find(|p| p.id == "paid-chat").unwrap();
                assert_eq!(
                    paid.status,
                    eva_local::LocalPackStatus::Ready,
                    "paid-chat must be ready when a paid lane is configured"
                );
            })
            .await
            .unwrap();
        }
    }

    #[test]
    fn local_lanes_report_surfaces_not_ready_reasons_and_never_leaks_secret() {
        use eva_plugins::{MemoryVault, Vault, VAULT_SERVICE};

        let planted = "sk-planted-local-lanes-556677";
        let toml_txt = r#"
[[lanes]]
id = "env-unset"
kind = "openai"
enabled = true
base_url = "https://api.example.com/v1"
model = "demo-a"
api_key_env = "DEMO_UNSET_KEY"

[[lanes]]
id = "vault-unset"
kind = "openai"
enabled = true
base_url = "https://api.example.com/v1"
model = "demo-b"
api_key_vault = "lane:vault-unset"

[[lanes]]
id = "both-keys"
kind = "openai"
enabled = true
base_url = "https://api.example.com/v1"
model = "demo-c"
api_key_env = "DEMO_PRESENT_KEY"
api_key_vault = "lane:present"
"#;
        let vault = MemoryVault::new();
        vault.put(VAULT_SERVICE, "lane:present", planted).unwrap();
        let mut cfg = crate::config::load_config_str(toml_txt).unwrap();
        cfg.resolve_lane_keys_with(
            |k| if k == "DEMO_PRESENT_KEY" { Some(planted.to_string()) } else { None },
            &vault,
        );

        let backend = RealLocalProvider::new(Arc::new(cfg));
        let report = backend.lanes(true);
        assert_eq!(report.lanes.len(), 3);
        assert!(!report.lanes[0].reachable);
        assert_eq!(report.lanes[0].detail, "the key variable DEMO_UNSET_KEY is not set");
        assert!(!report.lanes[1].reachable);
        assert_eq!(report.lanes[1].detail, "the vault key 'lane:vault-unset' is not set");
        assert!(!report.lanes[2].reachable);
        assert!(report.lanes[2].detail.contains("both api_key_env and api_key_vault"));

        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains(planted), "secret leaked in local lanes JSON!");
    }

    #[tokio::test]
    async fn update_status_route_is_local_enforces_cf_access_and_detects_install_mode() {
        let dir = std::env::temp_dir().join(format!(
            "eva-update-status-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_bin = dir.join("eva-d");
        std::fs::write(&fake_bin, b"").unwrap();

        let cargo_report = build_update_status(&dir, Some(&fake_bin));
        assert_eq!(cargo_report.install_mode, "cargo");
        assert_eq!(cargo_report.current_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(
            cargo_report.platform,
            format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
        );
        assert_eq!(cargo_report.data_dir, dir.display().to_string());
        assert!(cargo_report.config_path.ends_with("eva.toml"));
        assert!(cargo_report.backup_hint.contains("*.previous"));

        std::fs::write(dir.join(".eva-installed-files"), b"eva\neva-d\n").unwrap();
        let bundle_report = build_update_status(&dir, Some(&fake_bin));
        assert_eq!(bundle_report.install_mode, "bundle");

        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".to_string()];
        let cfg = Arc::new(cfg);
        let provider = Arc::new(FakeProvider::new());
        let app: Router = routes_with_provider(Arc::clone(&cfg), provider);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let (unauth_code, ok_code, ok_body) = tokio::task::spawn_blocking(move || {
            let unauth = match ureq::get(&format!("{base}/api/local/update-status")).call() {
                Ok(r) => r.status(),
                Err(ureq::Error::Status(c, _)) => c,
                Err(e) => panic!("{e}"),
            };
            let ok = ureq::get(&format!("{base}/api/local/update-status"))
                .set("cf-access-authenticated-user-email", "owner@example.com")
                .call()
                .unwrap();
            (unauth, ok.status(), ok.into_json::<Value>().unwrap())
        })
        .await
        .unwrap();

        assert_eq!(unauth_code, 403);
        assert_eq!(ok_code, 200);
        let parsed: UpdateStatusReport = serde_json::from_value(ok_body).unwrap();
        assert_eq!(parsed.current_version, env!("CARGO_PKG_VERSION"));
        assert!(parsed.config_path.ends_with("eva.toml"));
        assert!(parsed.backup_hint.contains("*.previous"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn plugin_account_crud_lifecycle_and_cache_invalidation() {
        let dir = std::env::temp_dir().join(format!(
            "eva-plugin-crud-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let app: Router = routes_with_data_dir(Arc::clone(&cfg), dir.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let dir_check = dir.clone();
        let secret_val = "test-crud-token-never-in-json-0002";
        tokio::task::spawn_blocking(move || {
            // Prime cache BEFORE creating an account.
            let before: Value = ureq::get(&format!("{base}/api/local/plugins"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            let gh_before = before["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == "github")
                .unwrap();
            assert_eq!(gh_before["added"], false);

            // Create account via POST /api/local/plugins/accounts.
            let created: Value = ureq::post(&format!("{base}/api/local/plugins/accounts"))
                .send_json(json!({
                    "service": "github",
                    "label": "Demo Work",
                    "secrets": { "token": secret_val },
                    "read_only": true,
                    "enabled_harnesses": ["eva", "freehand"]
                }))
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(created["ok"], true);
            let account_id = created["account"]["id"].as_str().unwrap().to_string();
            assert_eq!(account_id.len(), 16);
            assert_eq!(created["account"]["label"], "Demo Work");
            assert_eq!(
                created["account"]["enabled_harnesses"],
                json!(["eva", "freehand"])
            );

            // Secret must NEVER appear in integrations.json or API response.
            let raw_integrations =
                std::fs::read_to_string(dir_check.join("integrations.json")).unwrap();
            assert!(!raw_integrations.contains(secret_val));

            // Subsequent GET /api/local/plugins (WITHOUT ?fresh=1) sees the account immediately!
            let after_create_raw = ureq::get(&format!("{base}/api/local/plugins"))
                .call()
                .unwrap()
                .into_string()
                .unwrap();
            assert!(!after_create_raw.contains(secret_val));
            let after_create: Value = serde_json::from_str(&after_create_raw).unwrap();
            let gh_after = after_create["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == "github")
                .unwrap();
            assert_eq!(gh_after["added"], true);
            assert_eq!(gh_after["account_id"], account_id);
            assert_eq!(
                gh_after["accounts"][0]["enabled_harnesses"],
                json!(["eva", "freehand"])
            );
            assert_eq!(gh_after["accounts"][0]["eva_allowed_by_config"], true);

            // Lookup via service slug ("github") on /tools does NOT 404 (find_account_any fix).
            let tools_by_slug = ureq::get(&format!("{base}/api/local/plugins/github/tools"))
                .call()
                .unwrap();
            assert_eq!(tools_by_slug.status(), 200);
            let tools_json: Value = tools_by_slug.into_json().unwrap();
            assert_eq!(tools_json["account_id"], account_id);

            // An empty selection turns all engines off. A later update can opt in again.
            let disabled: Value =
                ureq::put(&format!("{base}/api/local/plugins/accounts/{account_id}"))
                    .send_json(json!({ "enabled_harnesses": [] }))
                    .unwrap()
                    .into_json()
                    .unwrap();
            assert_eq!(disabled["account"]["enabled_harnesses"], json!([]));
            assert_eq!(disabled["account"]["read_only"], true);

            // Update account via PUT /api/local/plugins/accounts/{id}.
            let updated: Value =
                ureq::put(&format!("{base}/api/local/plugins/accounts/{account_id}"))
                    .send_json(json!({
                        "label": "Demo Updated",
                        "read_only": false,
                        "enabled_harnesses": ["eva", "freehand", "claude"]
                    }))
                    .unwrap()
                    .into_json()
                    .unwrap();
            assert_eq!(updated["ok"], true);
            assert_eq!(updated["account"]["label"], "Demo Updated");
            assert_eq!(updated["account"]["read_only"], false);
            let harnesses: Vec<&str> = updated["account"]["enabled_harnesses"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(Value::as_str)
                .collect();
            assert!(harnesses.contains(&"eva"));
            assert!(harnesses.contains(&"freehand"));
            assert!(harnesses.contains(&"claude"));

            // Test account endpoint returns structured status report.
            let tested: Value = ureq::post(&format!(
                "{base}/api/local/plugins/accounts/{account_id}/test"
            ))
            .send_json(json!({}))
            .unwrap()
            .into_json()
            .unwrap();
            assert!(tested.get("ok").and_then(Value::as_bool).is_some());
            assert!(tested.get("ready").and_then(Value::as_bool).is_some());
            assert!(tested.get("detail").and_then(Value::as_str).is_some());

            // Delete account + verify cache busted immediately.
            let deleted: Value =
                ureq::delete(&format!("{base}/api/local/plugins/accounts/{account_id}"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap();
            assert_eq!(deleted["ok"], true);

            let after_delete: Value = ureq::get(&format!("{base}/api/local/plugins"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            let gh_gone = after_delete["plugins"]
                .as_array()
                .unwrap()
                .iter()
                .find(|p| p["id"] == "github")
                .unwrap();
            assert_eq!(gh_gone["added"], false);
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }
}

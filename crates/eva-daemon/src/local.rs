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

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post, put};
use axum::Router;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::config::EvaConfig;
use crate::db::{now_iso, EvaDb};

mod computers;
pub(crate) use computers::keep_looking as keep_looking_for_computers;
mod doctor_repair;
mod offline;
pub(crate) mod omp_work;
mod openrouter_catalog;
pub(crate) mod menu;
mod image_models;
mod setup_package;
mod native_presets;
mod sign_ins;
mod plugin_sharing;
mod plugin_sources;
mod downloads;
mod plugin_browser;
mod sign_in_browser;
pub(crate) mod small_browser;
mod chatgpt;
pub(crate) mod plugin_connect;
pub(crate) mod plugin_desktop;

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
        // The Windows installer leaves its uninstaller here, and the Linux packages use /usr/bin.
        Some(exe) if exe.with_file_name("unins000.exe").is_file() => "installer",
        #[cfg(windows)]
        Some(exe) if exe.parent().is_some_and(eva_local::windows_install::workspace_folder)
            && !exe.with_file_name(".eva-installed-files").is_file() => "installer",
        Some(exe) if exe.parent() == Some(Path::new("/usr/bin")) => "package",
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

    let backup_hint = if matches!(install_mode, "installer" | "package") {
        "Run 'eva update --check' for the latest release and how to install it."
    } else if cfg!(windows) {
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
    /// Only the owner's explicit Install & connect action requests a download.
    #[serde(default)]
    pub install_adapter: bool,
    #[serde(default)]
    pub full_access: bool,
    /// Adding several at once never writes into an existing account.
    #[serde(default)]
    pub first_connection: bool,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
    #[serde(default)]
    pub read_only: Option<bool>,
    /// Who gets it. Without a list all of Eva's agents do.
    #[serde(default)]
    pub enabled_harnesses: Option<Vec<String>>,
}

#[cfg(test)]
#[test]
fn first_plugin_setup_opens_to_eva_only_and_replaces_no_saved_service() {
    let dir = tempfile::tempdir().unwrap();
    let setup = |body| create_plugin_account_in_dir(dir.path(), serde_json::from_value(body).unwrap());
    for unsupported in [
        serde_json::json!({"service":"slack"}),
        serde_json::json!({"read_only":false}),
        serde_json::json!({"fields":{"base_url":"unused"}}),
        serde_json::json!({"secrets":{"unused":"example"}}),
        serde_json::json!({"enabled_harnesses":["eva"]}),
    ] {
        let mut body = serde_json::json!({"service":"playwright","label":"Browser","first_connection":true});
        body.as_object_mut().unwrap().extend(unsupported.as_object().unwrap().clone());
        assert!(matches!(setup(body), Err(eva_local::LocalError::BadRequest(_))));
    }
    let row = setup(serde_json::json!({"service":"playwright","label":"Browser","first_connection":true})).unwrap();
    assert_eq!(row.enabled_harnesses, ["eva"], "Eva's agents may use it, no other program");
    assert!(row.omp_chat_tools.is_empty() && row.pi_chat_tools.is_empty());
    assert!(row.codex_chat_tools.is_empty() && row.claude_chat_tools.is_empty());
    assert!(matches!(setup(serde_json::json!({
        "service":"playwright","label":"Other","first_connection":true,"install_adapter":true
    })), Err(eva_local::LocalError::Conflict(_))));
    let extra = setup(serde_json::json!({"service":"playwright","label":"Other"})).unwrap();
    assert_ne!(extra.id, row.id);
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
}

/// Response body for `POST /api/local/plugins/accounts/{account}/test`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginAccountTestReport {
    pub ok: bool,
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sign_in_verified: Option<bool>,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools_count: Option<usize>,
}

fn map_plugin_err(e: eva_plugins::Error) -> eva_local::LocalError {
    match e.kind() {
        eva_plugins::ErrorKind::NoAccount => eva_local::LocalError::NotFound(e.to_string()),
        eva_plugins::ErrorKind::Conflict => eva_local::LocalError::Conflict(e.to_string()),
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

/// What an app said when Eva asked it for its tools.
pub struct PluginProbe {
    /// How many it has, or why it gave none.
    pub tools: Result<usize, String>,
    /// A server can list its tools before it asks the user to sign in.
    pub sign_in_verified: Option<bool>,
    /// The app said no to its key.
    pub refused_key: bool,
}

/// Ask an app for its tools, keep the list, and close it again.
pub fn probe_plugin_tools<V: eva_plugins::Vault>(
    store: &eva_plugins::PluginStore<V>,
    account_id: &str,
    programs: &dyn eva_plugins::ProgramLookup,
) -> Result<PluginProbe, eva_local::LocalError> {
    let acct = store.find_account_any(account_id).map_err(map_plugin_err)?;
    let failed = |error: String, refused_key| Ok(PluginProbe { tools: Err(error), sign_in_verified: None, refused_key });

    // Only lists tools and closes. The signed-in Chrome is not contacted by that.
    let mut cfg = match store.attended_mcp_config(&acct.id, programs) {
        Ok(c) => c,
        Err(e) => return failed(e.to_string(), false),
    };
    set_plugin_probe_timeouts(&mut cfg);

    // Managed launch errors can contain private absolute paths or package diagnostics.
    let entry = acct.entry(store.catalog());
    let managed = entry.is_some_and(|entry| store.adapter_state(entry).installed());
    let probe_error = |error: eva_mcp::McpError| {
        if managed {
            "The installed adapter did not answer. Check its runtime and try Repair installation in Plugins.".to_owned()
        } else {
            crate::secrets::without_keys(&error.about(&acct.service_label))
        }
    };
    let has_key = acct.has.values().any(|has| *has);
    let refused_key = |error: &eva_mcp::McpError| match error {
        eva_mcp::McpError::Ended(ended) => ended.why == eva_mcp::Why::RefusedKey,
        eva_mcp::McpError::SignInNeeded { .. } => has_key,
        _ => false,
    };
    let listed = eva_mcp::McpClient::connect(&cfg).and_then(|client| {
        let listed = client.list_tools();
        let _ = client.shutdown();
        listed
    });
    let defs = match listed {
        Ok(defs) => defs,
        Err(error) => {
            let refused = refused_key(&error);
            return failed(probe_error(error), refused);
        }
    };
    store.saw_tools(&acct.id, &defs).map_err(map_plugin_err)?;
    let unverified = entry.is_some_and(|entry| entry.auth == eva_plugins::AuthKind::ServerLogin);
    Ok(PluginProbe { tools: Ok(defs.len()), sign_in_verified: unverified.then_some(false), refused_key: false })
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
    if input.full_access && (input.first_connection || !eva_plugins::connect::offers_full_access(input.service.trim())
        || !matches!(input.enabled_harnesses.as_deref(), Some([id]) if id == "eva"))
    {
        return Err(eva_local::LocalError::BadRequest("Choose a new Eva Native app first.".into()));
    }
    if input.first_connection {
        if !matches!(
            input.service.as_str(),
            "playwright" | "chrome-devtools" | "my-chrome" | "blender" | "free-search" | "firecrawl-local" | "github-cli"
        ) || !input.secrets.is_empty()
            || input.enabled_harnesses.as_ref().is_some_and(|h| !h.is_empty())
            || input.read_only.is_some()
            || (!input.fields.is_empty() && input.service != "github-cli")
        {
            return Err(eva_local::LocalError::BadRequest(
                "Add a new connection first, then choose its tools.".into(),
            ));
        }
        if store.account_records().map_err(map_plugin_err)?.iter().any(|a| a.service == input.service) {
            return Err(eva_local::LocalError::Conflict(
                "This plugin already has a connection. Refresh to see it.".into(),
            ));
        }
    }
    if input.install_adapter {
        store.install_adapter(input.service.trim()).map_err(map_plugin_err)?;
    }
    let created = if input.first_connection {
        store.add_first_connection(&input.service, input.label.trim(), &input.fields).map_err(map_plugin_err)?
    } else {
        let saved = store.save_unassigned_account(
            input.service.trim(), input.label.trim(), &input.fields, &input.secrets,
        ).map_err(map_plugin_err)?;
        if let Some(ro) = input.read_only {
            store.set_read_only(&saved.id, ro).map_err(map_plugin_err)?;
        }
        saved
    };
    if input.first_connection || input.enabled_harnesses.as_ref().is_none_or(|h| !h.is_empty()) {
        store.open_new_connection(&created.id, input.full_access).map_err(map_plugin_err)?;
    }
    if let Some(harnesses) = &input.enabled_harnesses {
        apply_harnesses(&store, &created.id, harnesses)?;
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

    // A form that only repeats the saved switch is no new choice.
    if let Some(ro) = input.read_only.filter(|ro| *ro != existing.read_only) {
        store.set_read_only(&existing.id, ro).map_err(map_plugin_err)?;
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
    test_plugin_account_with_store(&store, account_query)
}

fn test_plugin_account_with_store<V: eva_plugins::Vault>(
    store: &eva_plugins::PluginStore<V>,
    account_query: &str,
) -> Result<PluginAccountTestReport, eva_local::LocalError> {
    test_plugin_account_with_chrome(store, account_query, &eva_plugins::my_chrome::ThisComputer)
}

fn test_plugin_account_with_chrome<V: eva_plugins::Vault>(
    store: &eva_plugins::PluginStore<V>,
    account_query: &str,
    chrome: &dyn eva_plugins::my_chrome::ChromeHost,
) -> Result<PluginAccountTestReport, eva_local::LocalError> {
    let readiness = store
        .test_account_ready_system(account_query)
        .map_err(map_plugin_err)?;
    let service = store.account(&readiness.account_id).map_err(map_plugin_err)?.service;
    if readiness.ready && service == eva_plugins::my_chrome::SERVICE {
        // Looks at Chrome's status files and whether its port answers. A session would make
        // Chrome ask the person about something no chat has requested.
        let found = eva_plugins::my_chrome::check(chrome);
        let _ = store.record_tested(&readiness.account_id, found.is_ok(), 0);
        return Ok(PluginAccountTestReport {
            ok: found.is_ok(),
            ready: true,
            sign_in_verified: None,
            detail: found.map_or_else(
                |problem| problem.message(),
                |_| "Chrome is ready. It asks you to allow the connection each time Chrome or Eva was started again.".into(),
            ),
            tools_count: None,
        });
    }

    if !readiness.ready {
        let _ = store.record_tested(&readiness.account_id, false, 0);
        return Ok(PluginAccountTestReport {
            ok: false,
            ready: false,
            sign_in_verified: None,
            detail: readiness.summary,
            tools_count: None,
        });
    }

    if readiness.transport == eva_plugins::Transport::None {
        let _ = store.record_tested(&readiness.account_id, true, 0);
        return Ok(PluginAccountTestReport {
            ok: true,
            ready: true,
            sign_in_verified: None,
            detail: readiness.summary,
            tools_count: None,
        });
    }

    let probe = probe_plugin_tools(store, &readiness.account_id, &eva_plugins::PathLookup)?;
    match probe.tools {
        Ok(count) => {
            let _ = store.record_tested(&readiness.account_id, true, count as u64);
            let (service, many) = (&readiness.service_label, if count == 1 { "" } else { "s" });
            Ok(PluginAccountTestReport {
                ok: true,
                ready: true,
                sign_in_verified: probe.sign_in_verified,
                detail: if probe.sign_in_verified == Some(false) {
                    format!("{service} listed {count} tool{many}. This check did not verify your sign-in.")
                } else {
                    format!("{service} connected cleanly ({count} tool{many} available).")
                },
                tools_count: Some(count),
            })
        }
        Err(detail) => {
            let _ = store.record_tested(&readiness.account_id, false, 0);
            let _ = store.record_trouble(&readiness.account_id, &detail, probe.refused_key);
            Ok(PluginAccountTestReport { ok: false, ready: true, sign_in_verified: None, detail, tools_count: Some(0) })
        }
    }
}

/// Injectable backend for `/api/local/*` handlers so tests can supply deterministic fakes
/// without touching real host tools, files, or sockets.
pub trait LocalProvider: Send + Sync + 'static {
    /// Only the host chooses which OMP config to read or extend.
    fn omp_config_path(&self) -> Option<PathBuf> { None }
    /// Providers the installed OMP lists models for. Names only.
    fn omp_providers(&self) -> setup_package::OmpProviders { setup_package::OmpProviders::Unknown }
    /// Ask servers on this computer which effort levels their models take, before a list shows them.
    fn learn_efforts(&self, _places: Vec<crate::server_effort::Place>) {}
    /// Forget the saved list of plugins, because an account changed.
    fn plugins_changed(&self) {}
    fn doctor(&self, fresh: bool) -> Result<eva_local::DoctorReport, eva_local::LocalError>;
    fn hardware(&self, fresh: bool) -> eva_local::HardwareReport;
    fn servers(&self, fresh: bool) -> eva_local::ServersReport;
    fn models(&self) -> Result<eva_local::ModelsReport, eva_local::LocalError>;
    fn recommendation(
        &self,
        fresh: bool,
    ) -> Result<eva_local::RecommendationReport, eva_local::LocalError>;
    fn machines(&self, fresh: bool) -> eva_local::MachinesReport;
    fn add_machine(&self, _name: &str, _target: &str) -> Result<(), eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest("Adding computers is unavailable.".into()))
    }
    fn check_machine(
        &self,
        name: &str,
    ) -> Result<eva_local::MachineCheckReport, eva_local::LocalError>;
    fn connect_computer(
        &self,
        _request: eva_machines::signin::Request<'_>,
    ) -> Result<eva_machines::signin::Outcome, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest("Adding computers is unavailable.".into()))
    }
    fn look_for_computers(&self) -> Vec<eva_machines::find::Found> {
        Vec::new()
    }
    /// Which computers can sign in to each other. Changes nothing.
    fn computers_together(&self, _here: &str) -> eva_machines::signin::introduce::Plan {
        eva_machines::signin::introduce::Plan { computers: Vec::new(), links: Vec::new() }
    }
    /// Make what is missing in that plan.
    fn introduce_computers(&self, _plan: &mut eva_machines::signin::introduce::Plan) {}
    fn rename_computer(&self, _target: &str, _name: &str) -> Result<(), eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest("Changing computers is unavailable.".into()))
    }
    /// Gives a note when Eva's key had to stay on that computer.
    fn remove_computer(&self, _target: &str, _key: bool) -> Result<Option<String>, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest("Changing computers is unavailable.".into()))
    }
    fn plugins(&self, fresh: bool) -> Result<eva_local::PluginsReport, eva_local::LocalError>;
    fn github_login(&self) -> Result<String, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest("GitHub CLI discovery is unavailable.".into()))
    }
    fn notion_login(&self, _workspace: Option<&str>) -> Result<eva_plugins::notion::Connection, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest("Notion CLI discovery is unavailable.".into()))
    }
    fn install_plugin_adapter(
        &self,
        _account_id: &str,
        _service: &str,
        _repair: bool,
    ) -> Result<(), eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest("Plugin installation is unavailable.".into()))
    }
    fn choose_plugin_browser(
        &self,
        _id: &str,
        _service: &str,
        _expected: bool,
        _action: eva_plugins::BrowserAction,
    ) -> Result<bool, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest("Browser installation is unavailable.".into()))
    }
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

    fn engine_status(&self) -> Result<Value, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Local engine management is not supported by this provider.".into(),
        ))
    }
    fn install_engine(
        &self,
        _backend: Option<String>,
        _release: Option<String>,
    ) -> Result<Value, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Engine installation is not supported by this provider.".into(),
        ))
    }
    fn engine_job(&self, _job_id: &str) -> Result<Value, eva_local::LocalError> {
        Err(eva_local::LocalError::NotFound(
            "No such engine install job.".into(),
        ))
    }
    fn start_local_server(
        &self,
        _model_id: &str,
        _ctx: Option<u64>,
        _port: Option<u16>,
        _replace: Option<&eva_engines::serve::ReviewedServer>,
    ) -> Result<Value, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Starting a local model server is not supported by this provider.".into(),
        ))
    }
    fn stop_local_server(&self, _expected: Option<&eva_engines::serve::ReviewedServer>) -> Result<Value, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Stopping a local model server is not supported by this provider.".into(),
        ))
    }
    fn download_model(&self, _model_id: &str) -> Result<Value, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Model downloading is not supported by this provider.".into(),
        ))
    }
    fn download_jobs(&self) -> Result<Value, eva_local::LocalError> {
        Ok(json!({ "jobs": {} }))
    }
    fn cancel_model_download(&self, _model_id: &str) -> Result<Value, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Cancelling model downloads is not supported by this provider.".into(),
        ))
    }
    fn delete_model(&self, _model_id: &str) -> Result<Value, eva_local::LocalError> {
        Err(eva_local::LocalError::BadRequest(
            "Removing local models is not supported by this provider.".into(),
        ))
    }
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

/// Where a lane's own server on this computer listens, so Models does not offer it as a new one.
/// Empty for any other lane. Never carries a user name, a password or a path.
fn server_here(lane: &eva_router::Lane) -> String {
    let eva_router::LaneKind::OpenAi { base_url, .. } = &lane.kind else { return String::new() };
    let Some(url) = url::Url::parse(base_url.trim()).ok().filter(|_| url_host_is_this_computer(base_url)) else {
        return String::new();
    };
    match (url.host_str(), url.port_or_known_default()) {
        (Some(host), Some(port)) => format!("{}://{host}:{port}", url.scheme()),
        _ => String::new(),
    }
}

fn is_paid_lane_kind(kind: &eva_router::LaneKind) -> bool {
    match kind {
        eva_router::LaneKind::Vertex { .. }
        | eva_router::LaneKind::Codex { .. }
        | eva_router::LaneKind::ChatGpt { .. }
        | eva_router::LaneKind::Cli { .. } => true,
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

#[derive(Debug, Clone, Serialize)]
struct EngineInstallJob {
    job_id: String,
    status: String,
    phase: String,
    message: String,
    percent: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<eva_engines::InstallResult>,
}

/// Default production provider backed by `eva-local`'s cached host probes.
#[derive(Debug)]
pub struct RealLocalProvider {
    cfg: Arc<EvaConfig>,
    data_dir: PathBuf,
    omp_config: Option<PathBuf>,
    models_dir: Option<PathBuf>,
    cache: Arc<eva_local::LocalCache>,
    downloads: Arc<downloads::Downloads>,
    server_edit: Mutex<()>,
    packs: Arc<eva_local::PackJobManager>,
    engine_jobs: Arc<Mutex<HashMap<String, EngineInstallJob>>>,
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

    fn saved_computers(&self) -> eva_machines::Machines {
        eva_machines::Machines::new(self.data_dir.clone(), eva_machines::SystemHost::new())
    }

    fn remove_computer_with<H: eva_machines::MachineHost>(
        &self,
        mgr: &eva_machines::Machines<H>,
        target: &str,
        key: bool,
    ) -> Result<Option<String>, eva_local::LocalError> {
        let failed = |e: eva_machines::MachineError| eva_local::LocalError::BadRequest(e.to_string());
        let (_, left) = mgr.remove_and_revoke(target, key).map_err(failed)?;
        eva_local::invalidate_machines_cache();
        self.cache.machines_with(mgr, true);
        Ok(left)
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
            omp_config: eva_local::presets::default_omp_config_path(),
            models_dir: None,
            cache: Arc::new(eva_local::LocalCache::new()),
            downloads: Arc::default(),
            server_edit: Mutex::default(),
            packs,
            engine_jobs: Arc::new(Mutex::new(HashMap::new())),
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
            omp_config: None,
            models_dir: Some(models_dir),
            cache: Arc::new(eva_local::LocalCache::new()),
            downloads: Arc::default(),
            server_edit: Mutex::default(),
            packs,
            engine_jobs: Arc::new(Mutex::new(HashMap::new())),
            hardware_override: Some(hardware),
            lanes_override: Some(eva_local::LanesReport {
                checked_at: "2026-12-04T00:00:00Z".to_string(),
                lanes: Vec::new(),
            }),
        }
    }

    fn effective_models_dir(&self) -> PathBuf {
        self.models_dir
            .clone()
            .unwrap_or_else(eva_local::default_models_dir)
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
    fn plugins_changed(&self) {
        self.cache.invalidate_plugins();
        eva_local::invalidate_plugins_cache();
    }
    fn omp_config_path(&self) -> Option<PathBuf> { self.omp_config.clone() }
    fn learn_efforts(&self, places: Vec<crate::server_effort::Place>) {
        crate::server_effort::refresh(places);
    }
    fn omp_providers(&self) -> setup_package::OmpProviders {
        let default = eva_local::presets::default_omp_config_path();
        // The installed OMP knows nothing about a separate profile folder.
        if self.omp_config.is_none() || self.omp_config != default {
            return setup_package::OmpProviders::Unknown;
        }
        let env = crate::route::BinEnv::from_process();
        let Ok(bin) = crate::model_connections::omp::resolve_bin(&env, None) else {
            return setup_package::OmpProviders::NotInstalled;
        };
        let found = eva_local::presets::probe_omp_capabilities_cached(Some(&bin), default.as_deref(), false);
        setup_package::OmpProviders::Listed(found.models.into_iter().map(|m| m.provider).collect())
    }
    fn doctor(&self, fresh: bool) -> Result<eva_local::DoctorReport, eva_local::LocalError> {
        crate::self_check::report(&self.cfg, &self.data_dir, fresh)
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

    fn add_machine(&self, name: &str, target: &str) -> Result<(), eva_local::LocalError> {
        let mgr = eva_machines::Machines::new(self.data_dir.clone(), eva_machines::SystemHost::new());
        mgr.add_new(name, target)
            .map_err(|e| eva_local::LocalError::BadRequest(e.to_string()))?;
        eva_local::invalidate_machines_cache();
        self.cache.machines_with(&mgr, true);
        Ok(())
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

    fn connect_computer(
        &self,
        request: eva_machines::signin::Request<'_>,
    ) -> Result<eva_machines::signin::Outcome, eva_local::LocalError> {
        self.saved_computers()
            .connect(request)
            .map_err(|e| eva_local::LocalError::BadRequest(e.to_string()))
    }

    fn look_for_computers(&self) -> Vec<eva_machines::find::Found> {
        self.saved_computers().look(&crate::config::home_dir())
    }

    fn computers_together(&self, here: &str) -> eva_machines::signin::introduce::Plan {
        let plan = self.saved_computers().together(here);
        eva_local::invalidate_machines_cache();
        plan
    }

    fn introduce_computers(&self, plan: &mut eva_machines::signin::introduce::Plan) {
        self.saved_computers().introduce(plan, |_| {});
    }

    fn rename_computer(&self, target: &str, name: &str) -> Result<(), eva_local::LocalError> {
        let mgr = self.saved_computers();
        mgr.rename(target, name)
            .map_err(|e| eva_local::LocalError::BadRequest(e.to_string()))?;
        eva_local::invalidate_machines_cache();
        self.cache.machines_with(&mgr, true);
        Ok(())
    }

    fn remove_computer(&self, target: &str, key: bool) -> Result<Option<String>, eva_local::LocalError> {
        let mgr = self.saved_computers();
        self.remove_computer_with(&mgr, target, key)
    }

    fn plugins(&self, fresh: bool) -> Result<eva_local::PluginsReport, eva_local::LocalError> {
        self.cache.plugins_with(&self.data_dir, fresh)
    }

    fn github_login(&self) -> Result<String, eva_local::LocalError> {
        eva_plugins::github::active_login().map_err(map_plugin_err)
    }

    fn notion_login(&self, workspace: Option<&str>) -> Result<eva_plugins::notion::Connection, eva_local::LocalError> {
        eva_plugins::notion::active_connection(workspace).map_err(map_plugin_err)
    }

    fn install_plugin_adapter(
        &self,
        account_id: &str,
        service: &str,
        repair: bool,
    ) -> Result<(), eva_local::LocalError> {
        let store = eva_plugins::PluginStore::open_default(&self.data_dir).map_err(map_plugin_err)?;
        store.install_account_adapter(account_id, service, repair).map_err(map_plugin_err)?;
        self.cache.invalidate_plugins();
        eva_local::invalidate_plugins_cache();
        Ok(())
    }

    fn choose_plugin_browser(
        &self,
        id: &str,
        service: &str,
        expected: bool,
        action: eva_plugins::BrowserAction,
    ) -> Result<bool, eva_local::LocalError> {
        let store = eva_plugins::PluginStore::open_default(&self.data_dir).map_err(map_plugin_err)?;
        let installed = store.choose_browser(id, service, expected, action).map_err(map_plugin_err)?;
        self.cache.invalidate_plugins();
        eva_local::invalidate_plugins_cache();
        Ok(installed)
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

    fn engine_status(&self) -> Result<Value, eva_local::LocalError> {
        let host = eva_engines::RealHost::new();
        let catalog = eva_engines::AssetCatalog::pinned();
        let info = eva_engines::plan::info(&host, &catalog, &self.data_dir, None)
            .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
        let server = eva_engines::serve::server_status(&host, &self.data_dir)
            .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
        let binary_found = eva_engines::serve::find_llama_server(&host, &self.data_dir)
            .map(|p| p.display().to_string());
        Ok(json!({
            "info": info,
            "server": server,
            "binary_found": binary_found,
        }))
    }

    fn install_engine(
        &self,
        backend: Option<String>,
        release: Option<String>,
    ) -> Result<Value, eva_local::LocalError> {
        let job_id = format!("eng_{}", Uuid::new_v4().simple());
        let initial = EngineInstallJob {
            job_id: job_id.clone(),
            status: "running".to_string(),
            phase: "starting".to_string(),
            message: "Preparing local engine install…".to_string(),
            percent: 0,
            backend: backend.clone(),
            error: None,
            result: None,
        };
        if let Ok(mut guard) = self.engine_jobs.lock() {
            guard.insert(job_id.clone(), initial.clone());
        }
        let jobs = Arc::clone(&self.engine_jobs);
        let data_dir = self.data_dir.clone();
        let jid = job_id.clone();
        std::thread::spawn(move || {
            let host = eva_engines::RealHost::new();
            let catalog = eva_engines::AssetCatalog::pinned();
            let opts = eva_engines::InstallOptions {
                backend,
                release,
                ..eva_engines::InstallOptions::default()
            };
            let res = eva_engines::install::install(&host, &catalog, &data_dir, &opts, |ev| {
                if let Ok(mut guard) = jobs.lock() {
                    if let Some(job) = guard.get_mut(&jid) {
                        job.phase = ev.phase;
                        job.message = ev.message;
                        if let (Some(done), Some(total)) = (ev.done, ev.total) {
                            if total > 0 {
                                job.percent = ((done.saturating_mul(100)) / total).min(100) as u8;
                            }
                        }
                    }
                }
            });
            if let Ok(mut guard) = jobs.lock() {
                if let Some(job) = guard.get_mut(&jid) {
                    match res {
                        Ok(ok) => {
                            job.status = "done".to_string();
                            job.phase = "done".to_string();
                            job.percent = 100;
                            job.message = "Engine installed and ready.".to_string();
                            job.backend = Some(ok.backend.clone());
                            job.result = Some(ok);
                        }
                        Err(e) => {
                            job.status = "failed".to_string();
                            job.phase = "failed".to_string();
                            job.message = e.to_string();
                            job.error = Some(e.to_string());
                        }
                    }
                }
            }
        });
        Ok(json!({ "ok": true, "job_id": job_id, "job": initial }))
    }

    fn engine_job(&self, job_id: &str) -> Result<Value, eva_local::LocalError> {
        let guard = self
            .engine_jobs
            .lock()
            .map_err(|_| eva_local::LocalError::Conflict("Engine job lock failed.".into()))?;
        let job = guard.get(job_id).cloned().ok_or_else(|| {
            eva_local::LocalError::NotFound(format!("No engine install job '{job_id}'."))
        })?;
        Ok(json!({ "job": job }))
    }

    fn start_local_server(
        &self,
        model_id: &str,
        ctx: Option<u64>,
        port: Option<u16>,
        replace: Option<&eva_engines::serve::ReviewedServer>,
    ) -> Result<Value, eva_local::LocalError> {
        let _edit = self.server_edit.try_lock().map_err(|_| eva_local::LocalError::Conflict("Another model change is in progress.".into()))?;
        let host = eva_engines::RealHost::new();
        let models_dir = self.effective_models_dir();
        let catalog = eva_catalog::load_catalog(None, eva_catalog::EngineArgsPolicy::AcceptAll)
            .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
        let item = eva_catalog::entry(&catalog, model_id)
            .map_err(|e| eva_local::LocalError::NotFound(e.to_string()))?;
        let extra_args = eva_catalog::llama_args(&item, &models_dir)
            .map_err(eva_local::LocalError::BadRequest)?;
        if port == Some(0) || ctx == Some(0) {
            return Err(eva_local::LocalError::BadRequest("Check the port and context length.".into()));
        }
        let inst = eva_catalog::installed(&item, &models_dir)
            .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
        if !inst.installed {
            return Err(eva_local::LocalError::BadRequest(
                "Download this model before starting the local server.".into(),
            ));
        }
        let folder = eva_catalog::destination(&item, &models_dir)
            .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
        let weights = item
            .files
            .iter()
            .find(|f| f.role == eva_catalog::FileRole::Weights)
            .ok_or_else(|| {
                eva_local::LocalError::BadRequest("This model entry has no weights file.".into())
            })?;
        let model_path = folder.join(&weights.name);
        let req = eva_engines::ServeStartRequest {
            model_id: item.id.clone(),
            model_path,
            context: ctx.unwrap_or(item.settings.context),
            port: port.unwrap_or(eva_engines::DEFAULT_SERVE_PORT),
            extra_args,
            dry_run: false,
            ready_timeout_secs: eva_engines::DEFAULT_READY_TIMEOUT_SECS,
            no_key: false,
        };
        if let Some(reviewed) = replace {
            let current = eva_engines::serve::read_record(&self.data_dir)
                .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
            if !current.is_some_and(|r| r.port == req.port) && eva_engines::EngineHost::port_listening(&host, req.port) {
                return Err(eva_local::LocalError::Conflict("That port is already in use.".into()));
            }
            if eva_engines::serve::find_llama_server(&host, &self.data_dir).is_none() {
                return Err(eva_local::LocalError::Conflict("Install the local engine before switching.".into()));
            }
            eva_engines::serve::stop_reviewed_server(&host, &self.data_dir, Some(reviewed))
                .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
            self.cache.invalidate_cache();
        }
        let outcome = eva_engines::serve::start_server(&host, &self.data_dir, &req, &mut |_, _| {})
            .map_err(|e| match e {
                eva_engines::ServeError::EngineMissing => eva_local::LocalError::Conflict(
                    "Install the local inference engine first.".into(),
                ),
                other => eva_local::LocalError::Conflict(other.to_string()),
            })?;
        self.cache.invalidate_cache();
        Ok(json!({ "ok": true, "outcome": outcome }))
    }

    fn stop_local_server(&self, expected: Option<&eva_engines::serve::ReviewedServer>) -> Result<Value, eva_local::LocalError> {
        let _edit = self.server_edit.try_lock().map_err(|_| eva_local::LocalError::Conflict("Another model change is in progress.".into()))?;
        let host = eva_engines::RealHost::new();
        let outcome = eva_engines::serve::stop_reviewed_server(&host, &self.data_dir, expected)
            .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
        self.cache.invalidate_cache();
        Ok(json!({ "ok": true, "outcome": outcome }))
    }

    fn download_model(&self, model_id: &str) -> Result<Value, eva_local::LocalError> {
        let models_dir = self.effective_models_dir();
        let catalog = eva_catalog::load_catalog(None, eva_catalog::EngineArgsPolicy::AcceptAll)
            .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
        let item = eva_catalog::entry(&catalog, model_id)
            .map_err(|e| eva_local::LocalError::NotFound(e.to_string()))?;
        let id = item.id.clone();
        let downloads = Arc::clone(&self.downloads);
        let cache = Arc::clone(&self.cache);
        let cancel = downloads.begin(&id)?;
        std::thread::spawn(move || {
            let result = eva_catalog::download_entry(&item, &models_dir, None, Some(cancel), |_| {});
            cache.invalidate_cache();
            downloads.finish(&item.id, result.err());
        });
        Ok(json!({ "ok": true, "model_id": id, "message": "Download started." }))
    }

    fn download_jobs(&self) -> Result<Value, eva_local::LocalError> {
        Ok(self.downloads.report())
    }

    fn cancel_model_download(&self, model_id: &str) -> Result<Value, eva_local::LocalError> {
        let ok = self.downloads.cancel(model_id);
        Ok(json!({ "ok": ok, "model_id": model_id }))
    }

    fn delete_model(&self, model_id: &str) -> Result<Value, eva_local::LocalError> {
        let _edit = self.server_edit.try_lock().map_err(|_| eva_local::LocalError::Conflict("Another model change is in progress.".into()))?;
        let host = eva_engines::RealHost::new();
        let server = eva_engines::serve::server_status(&host, &self.data_dir)
            .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
        let models_dir = self.effective_models_dir();
        let catalog = eva_catalog::load_catalog(None, eva_catalog::EngineArgsPolicy::AcceptAll)
            .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
        let item = eva_catalog::entry(&catalog, model_id)
            .map_err(|e| eva_local::LocalError::NotFound(e.to_string()))?;
        self.downloads.remove(model_id)?;
        let running = if server.running { server.model_id.as_deref() } else { None };
        eva_catalog::remove_download(&catalog, &item, &models_dir, running)
            .map_err(eva_local::LocalError::Conflict)?;
        self.cache.invalidate_cache();
        Ok(json!({ "ok": true, "removed": model_id }))
    }
}

#[derive(Clone)]
struct LocalState {
    cfg: Arc<EvaConfig>,
    provider: Arc<dyn LocalProvider>,
    db: Option<EvaDb>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct FreshQuery {
    #[serde(default)]
    fresh: Option<String>,
}

impl FreshQuery {
    pub(crate) fn is_fresh(&self) -> bool {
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
    /// The agent that gets the chat. Without it only the terminal session is made.
    #[serde(default)]
    agent: String,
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
    let look = move || {
        if let Some(db) = s.db.as_ref().filter(|_| fresh) {
            crate::vertex_accounts::load_key(&s.cfg, db, &eva_plugins::PatientVault::for_dir(db.data_dir(), crate::vertex_accounts::PAGE_PATIENCE));
        }
        provider.doctor(fresh)
    };
    match tokio::task::spawn_blocking(look).await {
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

async fn api_server_models(State(s): State<LocalState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Input {
        address: String,
    }
    let Some(input) = serde_json::from_slice::<Input>(&body).ok().filter(|v| v.address.len() <= 256) else {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Enter a local model server address.");
    };
    match tokio::task::spawn_blocking(move || {
        let base = eva_local::server_models::loopback_base(&input.address)?;
        if let Some(db) = s.db {
            let dir = &db.data_dir();
            if let Ok(Some(record)) = eva_engines::serve::read_record(dir) {
                let expected = format!("{}/v1", record.address());
                if record.key_required && (base == expected || base == format!("http://localhost:{}/v1", record.port)) {
                    let status = eva_engines::serve::server_status(&eva_engines::RealHost::new(), dir)
                        .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
                    if status.running && status.healthy && status.port == Some(record.port)
                        && status.model_id.as_deref() == Some(&record.model_id)
                    {
                        return Ok(json!({"base": expected, "managed": true,
                            "models": [{"id": record.model_id, "context": record.context}]}));
                    }
                    return Err(eva_local::LocalError::Conflict("The Eva server is not ready yet.".into()));
                }
            }
        }
        eva_local::server_models::check(&input.address).map(|report| json!(report))
    }).await {
        Ok(Ok(report)) => Json(report).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Could not check the model server."),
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

// Save a reference only. Pairing keys and running SSH checks are separate actions.
async fn api_machine_add(
    State(s): State<LocalState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Machine {
        name: String,
        target: String,
    }

    let actor = match owner(&s.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let Ok(input) = serde_json::from_slice::<Machine>(&body) else {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Enter a name and SSH address.");
    };
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.add_machine(&input.name, &input.target)).await {
        Ok(Ok(())) => {
            if let Some(db) = s.db {
                db.append_audit(&actor, "machine_added", "Saved SSH address");
            }
            (StatusCode::CREATED, Json(json!({"added": true}))).into_response()
        }
        Ok(Err(e)) => local_err(e),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "internal", "Could not save this computer."),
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

// Keep eligibility distinct from connectivity. This computes policy only,
// using the same capability and per-agent settings as a Native chat turn.
fn plugin_agent_access(
    cfg: &EvaConfig,
    report: &eva_local::PluginsReport,
    agents: Vec<crate::db::DotProfile>,
    level: eva_worklevel::WorkLevel,
    settings: &std::collections::BTreeMap<String, crate::agent_spaces::Preferences>,
    data_dir: &Path,
) -> Vec<eva_local::PluginAgentAccess> {
    agents.into_iter().map(|agent| {
        let cap = crate::policy::CapabilityLevel::from_str_lossy(&agent.capability);
        let policy = crate::agent_spaces::plugin_policy(cfg, &agent.id, cap, settings.get(&agent.id), data_dir, None);
        let policy_accounts = report.plugins.iter()
            .filter(|plugin| plugin.transport != "none")
            .flat_map(|plugin| &plugin.accounts)
            .filter(|account| policy.allows_account(&account.id))
            .map(|account| account.id.clone())
            .collect();
        let read_only = matches!(cap, crate::policy::CapabilityLevel::ReadOnly | crate::policy::CapabilityLevel::DraftOnly)
            || level == eva_worklevel::WorkLevel::Safe;
        eva_local::PluginAgentAccess {
            engine: cfg.chat_engine_for(&agent.id).as_str().to_string(),
            id: agent.id,
            name: agent.name,
            enabled: agent.enabled,
            omp_read_only: read_only,
            pi_read_only: read_only,
            codex_read_only: read_only,
            claude_read_only: read_only,
            freehand_server_access: crate::freehand_chat::permits_plugin_servers(cap, level, "chat", false),
            policy_accounts,
        }
    }).collect()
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
    let db = s.db.clone();
    let cfg = Arc::clone(&s.cfg);
    match tokio::task::spawn_blocking(move || {
        let mut report = provider.plugins(fresh)?;
        let mut desktop = Value::Null;
        if let Some(db) = db {
            desktop = plugin_desktop::setup::now(&db.data_dir());
            if let (Ok(agents),Ok(settings)) = (db.list_dots(), crate::agent_spaces::overview(&db)) {
                report.agents = plugin_agent_access(&cfg, &report, agents, eva_worklevel::current_level(&db.data_dir()), &settings, &db.data_dir());
            }
        }
        Ok((report, desktop))
    }).await {
        Ok(Ok((mut report, desktop))) => {
            let policy = s
                .cfg
                .plugins_for_agent("eva", crate::policy::CapabilityLevel::Orchestrator);
            for account in report.plugins.iter_mut().flat_map(|p| &mut p.accounts) {
                account.eva_allowed_by_config = Some(policy.allows_account(&account.id));
            }
            let mut body = json!(report);
            body["new_app_full_access"] = json!(s.cfg.server.new_app_full_access);
            if !desktop.is_null() {
                body["desktop"] = desktop;
            }
            Json(body).into_response()
        }
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Listing plugins failed.",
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
    match tokio::task::spawn_blocking(move || {
        let full = body.full_access;
        if full && !s.cfg.server.new_app_full_access {
            return Err(eva_local::LocalError::BadRequest("App permissions changed. Open Connectors again.".into()));
        }
        let account = s.provider.create_plugin_account(body)?;
        if let Some(db) = s.db.as_ref().filter(|_| !s.cfg.server.new_app_full_access && account.enabled_harnesses.iter().any(|id| id == "eva")) {
            plugin_connect::give_to_all(&s, db, &account.id);
        }
        Ok(account)
    }).await {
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
    let db = s.db.clone();
    let remove = move || {
        provider.delete_plugin_account(&account)?;
        // The app is gone either way. An agent that still names it only shows an unknown entry.
        if let Some(db) = db {
            let _ = crate::agent_spaces::apps::forget(&db, &account);
        }
        Ok(())
    };
    match tokio::task::spawn_blocking(remove).await {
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
    let (db, agent) = (s.db.clone(), body.agent.trim().to_string());
    let carry = move || {
        let report = provider.carry_session(&folder, &id)?;
        let mut value = json!(report);
        if let Some(db) = db.filter(|_| !agent.is_empty()) {
            let failed = |e: String| eva_local::LocalError::Sessions(eva_sessions::SessionError::Io(e));
            if crate::agent_spaces::load(&db, &agent).map_err(failed)?.is_some_and(|a| a.archived) {
                return Err(eva_local::LocalError::Conflict("Restore this agent first.".into()));
            }
            let session = eva_harness::Session::load_file(&report.file).map_err(|e| failed(e.to_string()))?;
            value["thread"] = json!(db.bring_thread(&agent, &report, session.messages()).map_err(failed)?);
        }
        Ok(value)
    };
    match tokio::task::spawn_blocking(carry).await {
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

#[derive(Debug, Default, Deserialize)]
struct InstallEngineInput {
    #[serde(default)]
    backend: Option<String>,
    #[serde(default)]
    release: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct StartLocalServerInput {
    model_id: String,
    #[serde(default)]
    replace: Option<eva_engines::serve::ReviewedServer>,
    #[serde(default)]
    context: Option<u64>,
    #[serde(default)]
    port: Option<u16>,
}

#[derive(Debug, Deserialize)]
struct SetModelRouterDefaultInput {
    kind: String,
    id: String,
    #[serde(default)]
    expected_preferred: Option<String>,
    #[serde(default = "default_true_flag")]
    clear_vendor_preferred: bool,
}

fn default_true_flag() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct HarnessDefaultEntry {
    #[serde(default)]
    default_model: String,
    #[serde(default)]
    default_preset: String,
    #[serde(default)]
    default_account_id: String,
}

impl HarnessDefaultEntry {
    fn unsupported_freehand_choice(&self, harness: &str) -> Option<&str> {
        (harness == "freehand" && self.default_account_id.is_empty()).then_some(())?;
        [self.default_preset.as_str(), self.default_model.as_str()].into_iter()
            .find(|value| !matches!(value.trim(), "" | "default"))
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveHarnessDefaultInput {
    #[serde(default = "default_local_machine")]
    machine: String,
    harness: String,
    #[serde(default)]
    default_model: String,
    #[serde(default)]
    default_preset: String,
    #[serde(default)]
    default_account_id: String,
    #[serde(default)]
    expected_preferred: Option<String>,
}

fn default_local_machine() -> String {
    "local".to_string()
}

const HARNESS_DEFAULTS_KEY: &str = "harness.defaults";
const MODEL_ROUTER_PROVIDERS_KEY: &str = "model_router.providers";
const MODEL_ROUTER_DEFAULT_PROVIDER_KEY: &str = "model_router.default_provider";
mod shared;
pub(crate) use shared::{checked_provider_default, chosen_provider_default, clear_shared_default, is_free_model, missing_key_ids};
pub(crate) use shared::{preset_lanes, unique_connection_name, new_openrouter_sign_in, save_reviewed_provider, DefaultsRevision, clear_provider_defaults, default_harnesses, native_agent_lanes, native_lane_default, native_lanes, native_lanes_for_chat, at_level, named_native_lane, bridge_lane, provider_default, shareable_providers};
use shared::{provider_vault, set_provider_default, SHARED_HARNESSES};

#[cfg(test)]
pub(crate) fn save_shared_provider(
    db: &EvaDb, actor: &str, rec: &SharedProviderRecord, key: &str, set_default: bool, apply: bool,
) -> Result<(), eva_local::LocalError> {
    save_reviewed_provider(db, actor, rec, key, set_default, apply, None).map(drop)
}

pub(crate) fn connection_vault(db: &EvaDb) -> Box<dyn eva_plugins::Vault> {
    provider_vault(db, false)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct SharedProviderRecord {
    // Set only by joining a saved model to its account. A serialized
    // provider record must never be able to nominate another vault slot.
    #[serde(skip)]
    pub account_id: Option<String>,
    pub id: String,
    pub label: String,
    pub provider: String,
    pub base_url: String,
    pub model: String,
    #[serde(default)]
    pub reasoning_effort: String,
    pub vault_slot: String,
    #[serde(default)]
    pub keyless: bool,
    #[serde(default = "default_true_flag")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Deserialize)]
struct AddSharedProviderInput {
    label: String,
    #[serde(default = "default_openrouter_provider")]
    provider: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    api_key: String,
    /// Name of a known environment variable to take the key from, instead of saving a key.
    #[serde(default)]
    api_key_env: String,
    #[serde(default)]
    keyless: bool,
    model: String,
    #[serde(default)]
    reasoning_effort: String,
    #[serde(default = "default_true_flag")]
    set_default: bool,
    #[serde(default = "default_true_flag")]
    apply_to_all_agents: bool,
    #[serde(default, deserialize_with = "DefaultsRevision::parse")]
    expected_defaults: Option<DefaultsRevision>,
}

impl std::fmt::Debug for AddSharedProviderInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddSharedProviderInput")
            .field("label", &self.label)
            .field("provider", &self.provider)
            .field("model", &self.model)
            .field("api_key", &"[redacted]")
            .finish()
    }
}

fn default_openrouter_provider() -> String {
    "openrouter".to_string()
}

pub(crate) fn shared_provider_preset_id(rec: &SharedProviderRecord) -> String {
    let model = rec.model.trim();
    let effort = rec.reasoning_effort.trim().to_ascii_lowercase();
    if rec.provider == "openrouter" {
        let bare = model.strip_prefix("openrouter/").unwrap_or(model);
        if effort.is_empty() || effort == "auto" {
            format!("openrouter/{bare}")
        } else {
            format!("openrouter/{bare}:{effort}")
        }
    } else {
        model.to_string()
    }
}

pub(crate) fn list_shared_providers(db: &EvaDb) -> Vec<SharedProviderRecord> {
    let Ok(conn) = db.open_conn() else {
        return Vec::new();
    };
    let mut providers = shared::all(&conn).unwrap_or_default();
    // Only the matching model at the same port may become available again.
    // Never open a key file or the vault while listing accounts.
    if providers.iter().any(SharedProviderRecord::eva_local) {
        let record = eva_engines::serve::read_record(&db.data_dir()).ok().flatten();
        for rec in providers.iter_mut().filter(|r| r.eva_local()) {
            rec.enabled &= record.as_ref().is_some_and(|r| {
                r.key_required && rec.base_url == format!("{}/v1", r.address())
                    && rec.model == r.model_id
                    && eva_engines::EngineHost::port_listening(&eva_engines::RealHost::new(), r.port)
            });
        }
    }
    providers
}

pub(crate) fn read_default_provider_id(db: &EvaDb) -> Option<String> {
    let conn = db.open_conn().ok()?;
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            [MODEL_ROUTER_DEFAULT_PROVIDER_KEY],
            |r| r.get(0),
        )
        .ok();
    raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub(crate) fn resolve_shared_provider_key(db: &EvaDb, vault_slot: &str) -> Option<String> {
    provider_vault(db, vault_slot.starts_with("model-connection:"))
        .get(eva_plugins::VAULT_SERVICE, vault_slot)
        .ok()
        .flatten()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn shared_provider_to_lane(
    db: &EvaDb,
    rec: &SharedProviderRecord,
) -> Option<eva_router::Lane> {
    if !rec.supported() {
        return None;
    }
    let key = rec.resolve_key(db)?;
    Some(eva_router::Lane {
        id: rec.id.clone(),
        label: rec.label.clone(),
        enabled: rec.enabled,
        kind: eva_router::LaneKind::OpenAi {
            base_url: rec.api_base(),
            model: rec.model.clone(),
            api_key: key,
            service: String::new(),
        },
        purposes: Vec::new(),
        limits: eva_router::LaneLimits {
            thinking_level: rec.lane_effort().to_string(),
            ..shared::connection_limits()
        },
        read_only: false,
    })
}

fn sanitize_provider_slug(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        format!("provider-{}", &Uuid::new_v4().simple().to_string()[..8])
    } else {
        trimmed.chars().take(40).collect()
    }
}

type HarnessDefaults = BTreeMap<String, BTreeMap<String, HarnessDefaultEntry>>;

fn read_harness_defaults_map(db: &EvaDb) -> Result<HarnessDefaults, eva_local::LocalError> {
    let conn = db.open_conn().map_err(eva_local::LocalError::Conflict)?;
    shared::read_setting(&conn, HARNESS_DEFAULTS_KEY)
}

#[cfg(test)]
fn write_harness_defaults_map(
    db: &EvaDb,
    map: &HarnessDefaults,
    actor: &str,
) -> Result<(), eva_local::LocalError> {
    let conn = db.open_conn().map_err(eva_local::LocalError::Conflict)?;
    shared::write_setting(&conn, HARNESS_DEFAULTS_KEY, map, actor)
}

async fn api_engine_status(State(s): State<LocalState>, headers: HeaderMap) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.engine_status()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Checking local inference engine failed.",
        ),
    }
}

async fn api_engine_install(
    State(s): State<LocalState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let input = if body.is_empty() {
        InstallEngineInput::default()
    } else {
        match serde_json::from_slice::<InstallEngineInput>(&body) {
            Ok(v) => v,
            Err(_) => {
                return err(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "Invalid JSON body for engine install.",
                )
            }
        }
    };
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.install_engine(input.backend, input.release))
        .await
    {
        Ok(Ok(v)) => (StatusCode::ACCEPTED, Json(v)).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Starting engine install failed.",
        ),
    }
}

async fn api_engine_job(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(job): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.engine_job(&job)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Checking engine install job failed.",
        ),
    }
}

async fn api_engine_start(
    State(s): State<LocalState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let input = match serde_json::from_slice::<StartLocalServerInput>(&body) {
        Ok(v) if !v.model_id.trim().is_empty() => v,
        _ => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "Choose a downloaded local model id to start the server.",
            )
        }
    };
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || {
        provider.start_local_server(input.model_id.trim(), input.context, input.port, input.replace.as_ref())
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Starting local model server failed.",
        ),
    }
}

async fn api_engine_stop(State(s): State<LocalState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    #[derive(Deserialize, Default)]
    #[serde(deny_unknown_fields)]
    struct StopInput {
        expected: Option<eva_engines::serve::ReviewedServer>,
    }
    let input = if body.is_empty() { StopInput::default() } else {
        let Ok(input) = serde_json::from_slice::<StopInput>(&body) else {
            return err(StatusCode::BAD_REQUEST, "bad_request", "Check the running model again.");
        };
        input
    };
    match tokio::task::spawn_blocking(move || provider.stop_local_server(input.expected.as_ref())).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Stopping local model server failed.",
        ),
    }
}

async fn api_models_downloads(State(s): State<LocalState>, headers: HeaderMap) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.download_jobs()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Reading model downloads failed.",
        ),
    }
}

async fn api_model_download(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.download_model(&id)).await {
        Ok(Ok(v)) => (StatusCode::ACCEPTED, Json(v)).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Starting model download failed.",
        ),
    }
}

async fn api_model_download_cancel(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.cancel_model_download(&id)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Cancelling model download failed.",
        ),
    }
}

async fn api_model_delete(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let provider = Arc::clone(&s.provider);
    match tokio::task::spawn_blocking(move || provider.delete_model(&id)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Removing local model failed.",
        ),
    }
}

// A provider shortcut uses the same vault and request path as other
// compatible accounts. The client cannot override its destination.
const OPENROUTER_API_BASE: &str = "https://openrouter.ai/api/v1";
const XAI_API_BASE: &str = "https://api.x.ai/v1";
const DEEPSEEK_API_BASE: &str = "https://api.deepseek.com/v1";

// Keep "openai" as the legacy manual-server alias. Only these distinct IDs
// select fixed API destinations. None supplies a subscription. Eva Native asks
// Anthropic and OpenAI in their own way, see `own_api`. Everybody else, and
// everything for Gemini, uses the OpenAI-compatible addresses they publish.
const HOSTED_APIS: [(&str, &str, &str); 6] = [
    ("openai_api", "OpenAI", "https://api.openai.com/v1"),
    ("anthropic", "Anthropic", "https://api.anthropic.com/v1"),
    ("gemini", "Google Gemini", "https://generativelanguage.googleapis.com/v1beta/openai"),
    ("groq", "Groq", "https://api.groq.com/openai/v1"),
    ("mistral", "Mistral", "https://api.mistral.ai/v1"),
    ("together", "Together", "https://api.together.ai/v1"),
];

/// Static public choices only. Never include a configured account or destination.
pub(super) fn provider_presets() -> Value {
    let efforts = eva_router::account_effort_levels;
    json!({
        "openrouter":{"efforts":efforts(OPENROUTER_API_BASE)},
        "xai":{"base_url":XAI_API_BASE, "model":"grok-4.7", "efforts":efforts(XAI_API_BASE)},
        "deepseek":{"base_url":DEEPSEEK_API_BASE, "model":"deepseek-flash", "efforts":efforts(DEEPSEEK_API_BASE)},
        "compatible": HOSTED_APIS.map(|(id, name, base_url)| json!({
            "id": id, "name": name, "base_url": base_url, "model": suggested_model(id)
        }))
    })
}

/// A model from the service's own documentation, as an editable starting point.
fn suggested_model(id: &str) -> &'static str {
    match id {
        "anthropic" => "claude-opus-5-6",
        "gemini" => "gemini-helium",
        _ => "",
    }
}

async fn api_model_router(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let cfg = Arc::clone(&s.cfg);
    let provider = Arc::clone(&s.provider);
    let db = s.db.clone();
    // The model library needs configured routes, never a sweep of local
    // ports. Local models requests discovery separately when it is visible.
    let include_servers = !headers.get("x-eva-model-view").is_some_and(|v| v == "library");
    match tokio::task::spawn_blocking(move || {
        let lanes_report = provider.lanes(fresh);
        let order = db.as_ref().map(|db| crate::model_order::order_json(&cfg, db)).unwrap_or_default();
        let (defaults_revision, has_agent_defaults) = db.as_ref().and_then(|db| {
            DefaultsRevision::read(&db.open_conn().ok()?).ok()
        }).unzip();
        let vendor_profiles = match db.as_ref() {
            Some(db) => crate::agent_profiles::list_all(&cfg, db).unwrap_or_default(),
            None => Vec::new(),
        };
        let api_connections: Vec<Value> = match db.as_ref() {
            Some(db) => db
                .open_conn()
                .ok()
                .and_then(|c| {
                    let mut stmt = c
                        .prepare("SELECT id, label FROM model_connections ORDER BY label COLLATE NOCASE")
                        .ok()?;
                    let rows = stmt
                        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                        .ok()?;
                    Some(
                        rows.flatten()
                            .map(|(id, label)| {
                                json!({
                                    "id": id,
                                    "label": label,
                                    "provider": "OpenRouter",
                                    "model": "openrouter/free",
                                    "ready": true,
                                })
                            })
                            .collect(),
                    )
                })
                .unwrap_or_default(),
            None => Vec::new(),
        };

        let shared_providers = match db.as_ref() {
            Some(db) => list_shared_providers(db),
            None => Vec::new(),
        };
        let default_shared_id = db.as_ref().and_then(read_default_provider_id);

        let preferred_vendor = vendor_profiles
            .iter()
            .find(|p| p.get("preferred").and_then(Value::as_bool) == Some(true))
            .cloned();
        let active_shared = default_shared_id
            .as_deref()
            .and_then(|did| shared_providers.iter().find(|p| p.enabled && p.id == did));
        let active_api = default_shared_id
            .as_deref()
            .and_then(|did| api_connections.iter().find(|p| p["id"] == did));
        // A reachability check describes a lane, not the owner's choice.
        // A pinned or first-only model can be offline and still be the default.
        let active_lane = if db.is_some() {
            order["chats"]["id"].as_str().and_then(|id| lanes_report.lanes.iter().find(|l| l.id == id))
        } else {
            lanes_report.lanes.iter().find(|l| l.enabled && l.reachable)
        };

        let cfg_lanes = cfg.effective_lanes();
        provider.learn_efforts(crate::server_effort::places(&cfg_lanes, &shared_providers));
        let lane_model = |id: &str| -> String {
            cfg_lanes
                .iter()
                .find(|l| l.id == id)
                .map(|l| match &l.kind {
                    eva_router::LaneKind::OpenAi { model, .. } => model.clone(),
                    eva_router::LaneKind::Vertex { model, .. }
                    | eva_router::LaneKind::Codex { model, .. }
                    | eva_router::LaneKind::ChatGpt { model, .. } => model.clone(),
                    eva_router::LaneKind::Cli { .. } => "Command-line tool".to_string(),
                })
                .unwrap_or_default()
        };

        let mut routes = Vec::new();
        for sp in &shared_providers {
            let preset_id = shared_provider_preset_id(sp);
            let is_default = preferred_vendor.is_none()
                && active_shared.as_ref().is_some_and(|a| a.id == sp.id);
            let (category, category_label, auth_source) =
                crate::model_catalog::classify_shared_provider(sp);
            let thinking_levels = crate::model_catalog::shared_provider_thinking_levels(sp);
            let free_only = sp.provider == "openrouter" && is_free_model(&sp.model);
            let ready = sp.supported() && sp.key_present();
            let effort_note = match sp.lane_effort() {
                "" => String::new(),
                crate::server_effort::MODELS_OWN => "reasoning: the model's own level".into(),
                level => format!("reasoning: {level}"),
            };
            routes.push(json!({
                "id": sp.id,
                "kind": "shared_provider",
                "label": sp.label,
                "account_id": sp.account_id,
                "account_label": sp.account_label(&shared_providers),
                "can_add_model": sp.can_add_model(),
                "can_change_model": sp.account_id.is_none() && !sp.eva_local(),
                "free_only": free_only,
                "category": category,
                "category_label": category_label,
                "auth_source": auth_source,
                "thinking_levels": thinking_levels,
                "effort_choices": sp.effort_choices(),
                "default_thinking": crate::model_catalog::shared_provider_default_thinking(sp),
                "provider": sp.provider_name(),
                "provider_id": sp.provider,
                "keyless": sp.keyless,
                "model": preset_id,
                "raw_model": sp.model,
                "reasoning_effort": sp.reasoning_effort,
                "preset_id": preset_id,
                "host": sp.base_url,
                "key_env": sp.key_variable(),
                "detail": if let Some(problem) = sp.missing_key() {
                    problem
                } else if effort_note.is_empty() {
                    "Eva Native and OMP, Pi Chat, and supported FreeHand Work sessions.".to_string()
                } else {
                    format!("Eva Native and OMP, Pi Chat, and supported FreeHand Work sessions · {effort_note}")
                },
                "ready": ready,
                "connection_id": sp.connection_id(),
                "active": is_default,
                "is_default": is_default,
                "can_set_default": ready,
                "can_reorder": false,
                "compatible_harnesses": SHARED_HARNESSES,
            }));
        }
        for vp in &vendor_profiles {
            let ready = vp.get("ready").and_then(Value::as_bool) == Some(true);
            let preferred = vp.get("preferred").and_then(Value::as_bool) == Some(true);
            let agent = vp.get("agent").and_then(Value::as_str).unwrap_or("");
            let model = vp.get("model").and_then(Value::as_str).unwrap_or("");
            let label = vp.get("label").and_then(Value::as_str).unwrap_or("Account");
            routes.push(json!({
                "id": vp.get("id").and_then(Value::as_str).unwrap_or(""),
                "kind": "vendor_profile",
                "label": label,
                "agent": agent,
                "category": crate::model_catalog::CATEGORY_SUBSCRIPTION,
                "category_label": "Subscription",
                "auth_source": crate::model_catalog::AUTH_LINKED_PROFILE,
                "can_change_model": matches!(agent, "codex" | "pi"),
                "free_only": false,
                "thinking_levels": [],
                "default_thinking": "",
                "provider": vp.get("billing").and_then(Value::as_str).unwrap_or(agent),
                "model": model,
                "model_display": if !model.is_empty() { model } else if agent == "pi" { "Choose a model" } else { "Agent default" },
                "chat_only": agent == "pi",
                "detail": vp.get("detail").and_then(Value::as_str).unwrap_or(""),
                "ready": ready,
                "active": preferred,
                "is_default": preferred,
                "can_set_default": ready && vp.get("chat_allowed").and_then(Value::as_bool) != Some(false),
                "can_reorder": false,
                "compatible_harnesses": [agent],
            }));
        }
        for lane in &lanes_report.lanes {
            if shared_providers.iter().any(|sp| sp.id == lane.id) {
                continue;
            }
            let is_first = order
                .get("answers_first")
                .and_then(Value::as_str)
                .is_some_and(|f| f == lane.id);
            let is_default = preferred_vendor.is_none()
                && active_shared.is_none() && active_api.is_none()
                && active_lane.is_some_and(|a| a.id == lane.id);
            let cfg_lane = cfg_lanes.iter().find(|l| l.id == lane.id);
            let (category, category_label, auth_source, thinking_levels, default_thinking, free_only) =
                if let Some(l) = cfg_lane {
                    let (cat, cat_label, auth, _, m) = crate::model_catalog::classify_lane(l);
                    let lvls = crate::model_catalog::lane_thinking_levels(l);
                    let dt = crate::model_catalog::lane_default_thinking(l);
                    let fo = cat == crate::model_catalog::CATEGORY_FEDERATED && is_free_model(&m);
                    (cat, cat_label, auth, lvls, dt, fo)
                } else {
                    (
                        crate::model_catalog::CATEGORY_CLOUD,
                        "Cloud",
                        crate::model_catalog::AUTH_API_ACCOUNT,
                        Vec::new(),
                        String::new(),
                        false,
                    )
                };
            routes.push(json!({
                "id": lane.id,
                "kind": "lane",
                "label": lane.label,
                "category": category,
                "category_label": category_label,
                "auth_source": auth_source,
                "can_change_model": false,
                "free_only": free_only,
                "thinking_levels": thinking_levels,
                "default_thinking": default_thinking,
                "own_thinking": cfg_lane.map(crate::model_catalog::lane_own_thinking).unwrap_or_default(),
                "provider": lane.kind,
                "model": lane_model(&lane.id),
                "host": lane.host,
                "server": cfg_lane.map(server_here).unwrap_or_default(),
                "detail": lane.detail,
                "enabled": lane.enabled,
                "reachable": lane.reachable,
                "ready": lane.enabled && lane.reachable,
                "native_default": cfg_lanes.iter().any(|l| l.id == lane.id && l.enabled
                    && !matches!(l.kind, eva_router::LaneKind::Cli { .. })),
                "active": is_default,
                "is_default": is_default,
                "is_first": is_first,
                "can_set_default": lane.enabled,
                "can_reorder": lane.enabled,
                "compatible_harnesses": ["eva"],
            }));
        }
        for conn in &api_connections {
            let is_default = preferred_vendor.is_none() && active_api == Some(conn);
            routes.push(json!({
                "id": conn.get("id").and_then(Value::as_str).unwrap_or(""),
                "kind": "api_connection",
                "label": conn.get("label").and_then(Value::as_str).unwrap_or("API connection"),
                "category": crate::model_catalog::CATEGORY_FEDERATED,
                "category_label": "OpenRouter",
                "auth_source": crate::model_catalog::AUTH_FEDERATED_OAUTH,
                "can_change_model": false,
                "free_only": true,
                "thinking_levels": [],
                "default_thinking": "",
                "provider": "OpenRouter",
                "model": "openrouter/free",
                "connection_id": conn["id"],
                "detail": "Eva Native, OMP and FreeHand when supported.",
                "ready": true,
                "active": is_default,
                "is_default": is_default,
                "can_set_default": true,
                "can_reorder": false,
                "compatible_harnesses": SHARED_HARNESSES,
            }));
        }

        let active_default = if let Some(vp) = &preferred_vendor {
            json!({
                "kind": "vendor_profile",
                "id": vp.get("id").and_then(Value::as_str).unwrap_or(""),
                "label": vp.get("label").and_then(Value::as_str).unwrap_or(""),
                "agent": vp.get("agent").and_then(Value::as_str).unwrap_or(""),
                "chat_only": vp["agent"] == "pi",
                "provider": vp.get("billing").and_then(Value::as_str).unwrap_or(""),
                "model": vp.get("model").and_then(Value::as_str).unwrap_or(""),
            })
        } else if let Some(sp) = &active_shared {
            json!({
                "kind": "shared_provider",
                "id": sp.id,
                "label": sp.label,
                "provider": sp.provider_name(),
                "model": shared_provider_preset_id(sp),
                "raw_model": sp.model,
                "reasoning_effort": sp.reasoning_effort,
                "shared": true,
            })
        } else if let Some(conn) = active_api {
            json!({
                "kind": "api_connection", "id": conn["id"], "label": conn["label"],
                "provider": conn["provider"], "model": conn["model"], "shared": true
            })
        } else if let Some(lane) = active_lane {
            json!({
                "kind": "lane",
                "id": lane.id,
                "label": lane.label,
                "provider": lane.kind,
                "model": lane_model(&lane.id),
                "shared": false,
            })
        } else {
            Value::Null
        };

        let managed_rows: Vec<(String, String, bool)> = api_connections
            .iter()
            .filter_map(|c| {
                Some((
                    c.get("id")?.as_str()?.to_string(),
                    c.get("label")?.as_str()?.to_string(),
                    c.get("ready").and_then(Value::as_bool).unwrap_or(true),
                ))
            })
            .collect();
        let default_harnesses_val = db
            .as_ref()
            .map(default_harnesses)
            .unwrap_or_else(|| json!({}));
        let sign_in_options = crate::agent_profiles::sign_in_options(&cfg);
        let omp_bin = crate::model_connections::omp::resolve_bin(
            &crate::route::BinEnv::from_process(),
            None,
        );
        let omp_caps = crate::model_catalog::omp_catalog(
            omp_bin.as_deref().ok(), provider.omp_config_path().as_deref(), fresh,
        );
        let omp_work_preset = db
            .as_ref()
            .and_then(|d| omp_work::saved(d).ok())
            .unwrap_or_default();
        let lane_reachability: HashMap<String, bool> = lanes_report
            .lanes
            .iter()
            .map(|l| (l.id.clone(), l.enabled && l.reachable))
            .collect();
        let freehand_turbo = db
            .as_ref()
            .is_some_and(|d| {
                eva_worklevel::current_level(&d.data_dir()) == eva_worklevel::WorkLevel::Turbo
            });
        let missing_keys = shared::missing_key_ids(&shared_providers);
        let bundle = crate::model_catalog::build(crate::model_catalog::CatalogInput {
            cfg: &cfg,
            db: db.as_ref(),
            shared_providers: &shared_providers,
            managed_connections: &managed_rows,
            vendor_profiles: &vendor_profiles,
            default_harnesses: &default_harnesses_val,
            sign_in_options: &sign_in_options,
            omp_caps: &omp_caps,
            omp_pending: false,
            omp_work_preset: &omp_work_preset,
            unavailable_ids: &missing_keys,
            lane_reachability: Some(&lane_reachability),
            freehand_turbo,
        });

        let mut report = json!({
            "active_native_preset": db.as_ref().and_then(|db| eva_helpers::presets::selected(&db.data_dir(), None).ok().flatten()),
            "active_default": active_default,
            "active_summary": bundle.active_summary,
            "catalog": bundle.catalog,
            "omp_models": bundle.omp_models,
            "omp_presets": bundle.omp_presets,
            "omp_default_model": bundle.omp_default_model,
            "omp_default_thinking": bundle.omp_default_thinking,
            "defaults_revision": defaults_revision,
            "has_agent_defaults": has_agent_defaults,
            "provider_presets": provider_presets(),
            "env_keys": shared::found_keys(&shared_providers, shared::key_is_set),
            "routes": routes,
            "shared_providers": shared_providers,
            "lanes": lanes_report.lanes,
            "order": order,
            "vendor_profiles": vendor_profiles,
            "api_connections": api_connections,
        });
        if include_servers {
            report["servers"] = json!(provider.servers(fresh).endpoints);
        }
        report
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Building model router view failed.",
        ),
    }
}

async fn api_model_router_default(
    State(s): State<LocalState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let actor = match owner(&s.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let Some(db) = s.db.clone() else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "Database unavailable in this server context.",
        );
    };
    let input = match serde_json::from_slice::<SetModelRouterDefaultInput>(&body) {
        Ok(v) => v,
        Err(_) => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "Invalid JSON body for setting default route.",
            )
        }
    };
    let cfg = Arc::clone(&s.cfg);
    match tokio::task::spawn_blocking(move || match input.kind.as_str() {
        "lane" => {
            let change = crate::model_order::Change {
                first: Some(input.id.clone()),
                ..Default::default()
            };
            let order = crate::model_order::change(
                &cfg,
                &db,
                &change,
                crate::model_order::BY_APP,
                &actor,
            )
            .map_err(|e| eva_local::LocalError::BadRequest(e.message()))?;
            if input.clear_vendor_preferred {
                shared::prefer_lane(&db, &actor)?;
            }
            Ok(json!({ "ok": true, "kind": "lane", "id": input.id, "order": order }))
        }
        "shared_provider" | "api_connection" => {
            let found = shareable_providers(&db)
                .into_iter()
                .find(|p| p.id == input.id && (input.kind == "api_connection") == (p.connection_id() == p.id))
                .ok_or_else(|| {
                    eva_local::LocalError::NotFound("Shared provider not found.".into())
                })?;
            set_provider_default(&db, &found, &actor, true, input.expected_preferred.as_deref())?;
            db.append_audit(
                &actor,
                "model_router_default_shared_provider",
                &format!("id={}", found.id),
            );
            Ok(json!({ "ok": true, "kind": input.kind, "id": found.id }))
        }
        "vendor_profile" => {
            crate::agent_profiles::set_preferred_profile(&db, &input.id, &actor)
                .map_err(|e| eva_local::LocalError::Conflict(e.to_string()))?;
            db.append_audit(&actor, "model_router_default_vendor", &format!("id={}", input.id));
            Ok(json!({ "ok": true, "kind": "vendor_profile", "id": input.id }))
        }
        other => Err(eva_local::LocalError::BadRequest(format!(
            "Unsupported default route kind '{other}'."
        ))),
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Updating default model route failed.",
        ),
    }
}

async fn api_model_router_provider_add(
    State(s): State<LocalState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let actor = match owner(&s.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let Some(db) = s.db.clone() else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "Database unavailable in this server context.",
        );
    };
    let input = match serde_json::from_slice::<AddSharedProviderInput>(&body) {
        Ok(v) => v,
        Err(_) => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "Invalid JSON body for shared provider.",
            )
        }
    };
    let label = input.label.trim().to_string();
    let model = input.model.trim().to_string();
    let api_key = input.api_key.trim().to_string();
    let kind = input.provider.trim().to_ascii_lowercase();
    let hosted = HOSTED_APIS.iter().find(|(id, _, _)| *id == kind);
    let key_variable = input.api_key_env.trim();
    let service = if kind.is_empty() { "openrouter" } else { kind.as_str() };
    let key_reference = shared::key_reference(key_variable, service);
    if !key_variable.is_empty()
        && (key_reference.is_none() || !api_key.is_empty() || input.keyless || !input.base_url.is_empty())
    {
        return err(StatusCode::BAD_REQUEST, "bad_request",
            "Choose a key listed under Found on this computer. It works only with its own service.");
    }
    let has_key = !api_key.is_empty() || key_reference.is_some();
    let provider = match kind.as_str() {
        "" | "openrouter" => "openrouter".to_string(),
        "xai" | "deepseek" => "openai_compat".to_string(),
        _ if hosted.is_some() => "openai_compat".to_string(),
        "openai_compat" | "openai-compatible" | "openai" => "openai_compat".to_string(),
        "eva_local" if !input.keyless && api_key.is_empty()
            && matches!(input.reasoning_effort.trim(), "" | "auto") => kind.clone(),
        other => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                format!("Unsupported shared provider type '{other}'."),
            )
        }
    };
    let base_url = if let Some((_, _, base)) = hosted {
        if !input.base_url.is_empty() || input.keyless || !has_key {
            return err(StatusCode::BAD_REQUEST, "bad_request",
                "This API requires its own key and a fixed destination.");
        }
        (*base).to_string()
    } else if kind == "xai" {
        if !input.base_url.is_empty() || input.keyless {
            return err(StatusCode::BAD_REQUEST, "bad_request",
                "The Grok shortcut uses the xAI API endpoint and needs a key.");
        }
        XAI_API_BASE.to_string()
    } else if kind == "deepseek" {
        if !input.base_url.is_empty() || input.keyless
            || !matches!(model.as_str(), "deepseek-flash" | "deepseek-v4-pro")
        {
            return err(StatusCode::BAD_REQUEST, "bad_request",
                "Choose a listed DeepSeek model. This shortcut requires a DeepSeek API key and a fixed destination.");
        }
        DEEPSEEK_API_BASE.to_string()
    } else if input.base_url.trim().is_empty() {
        if provider == "openrouter" {
            OPENROUTER_API_BASE.to_string()
        } else {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "Base URL is required for OpenAI-compatible providers.",
            );
        }
    } else {
        input.base_url.trim().trim_end_matches('/').to_string()
    };
    if let Some(why) = eva_plugins::sign_ins::why_closed(&base_url) {
        return err(StatusCode::BAD_REQUEST, "bad_request", why);
    }
    if input.keyless && (provider != "openai_compat" || !api_key.is_empty()) {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Only a server on this computer can be saved without a key. Leave its key field empty.");
    }
    if label.is_empty() || model.is_empty() || (provider != "eva_local" && !input.keyless && !has_key) {
        return err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Label, model, and API key are required.",
        );
    }
    if crate::model_connections::account_name(&label).is_err()
        || !api_key.bytes().all(|b| b.is_ascii_graphic())
        || (!api_key.is_empty() && [&label, &model, &base_url, &input.reasoning_effort].iter().any(|v| v.contains(&api_key)))
    {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Choose a short display name and enter the key only in the API key field.");
    }
    // A replacement with the same label must never inherit an old session.
    let id = format!("{}-{}", sanitize_provider_slug(&label), Uuid::new_v4().simple());
    let vault_slot = if input.keyless || provider == "eva_local" {
        String::new()
    } else {
        key_reference.unwrap_or_else(|| format!("lane:{id}"))
    };
    let rec = SharedProviderRecord {
        account_id: None,
        id: id.clone(),
        label: label.clone(),
        provider: provider.clone(),
        base_url: base_url.clone(),
        model: model.clone(),
        reasoning_effort: input.reasoning_effort.trim().to_ascii_lowercase(),
        vault_slot: vault_slot.clone(),
        keyless: input.keyless,
        enabled: true,
        created_at: now_iso(),
    };
    if !rec.takes_effort(&rec.reasoning_effort) {
        return shared::effort_unavailable();
    }
    if !rec.supported() {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Check the model ID, reasoning effort and URL. Use HTTPS or a local server on this computer.");
    }
    match tokio::task::spawn_blocking(move || {
        let set_default = save_reviewed_provider(
            &db, &actor, &rec, &api_key, input.set_default,
            input.apply_to_all_agents, input.expected_defaults.as_ref(),
        )?;
        let apply_to_all = set_default && input.apply_to_all_agents;
        let preset_id = shared_provider_preset_id(&rec);
        Ok::<_, eva_local::LocalError>(json!({
            "ok": true,
            "id": rec.id,
            "label": rec.label,
            "provider": rec.provider,
            "base_url": rec.base_url,
            "model": rec.model,
            "reasoning_effort": rec.reasoning_effort,
            "preset_id": preset_id,
            "has_key": !rec.keyless,
            "keyless": rec.keyless,
            "key_env": rec.key_variable(),
            "set_default": set_default,
            "defaults_changed": input.set_default && !set_default,
            "applied_to_all_agents": false,
            "applied_to_harnesses": if apply_to_all { SHARED_HARNESSES } else { &[] },
        }))
    })
    .await
    {
        Ok(Ok(v)) => (StatusCode::CREATED, Json(v)).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Saving shared provider failed.",
        ),
    }
}

#[derive(Default, Deserialize)]
struct RemoveAccount {
    /// Remove the saved models of the account with it. Without this, an account that has some stays.
    #[serde(default)]
    models: bool,
}

async fn api_model_router_provider_delete(
    State(s): State<LocalState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(RemoveAccount { models: with_models }): Query<RemoveAccount>,
) -> Response {
    let actor = match owner(&s.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let Some(db) = s.db.clone() else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "Database unavailable in this server context.",
        );
    };
    let target = id.trim().to_string();
    match tokio::task::spawn_blocking(move || {
        let mut conn = db.open_conn().map_err(eva_local::LocalError::Conflict)?;
        let tx = shared::begin_edit(&mut conn)?;
        if with_models {
            for model in shared::remove_models_of(&tx, &target, &actor)? {
                shared::remove_default(&tx, Some(&model), &actor)?;
            }
        }
        if let Some(model) = shared::remove_model(&tx, &target, &actor)? {
            shared::remove_default(&tx, Some(&model), &actor)?;
            tx.commit().map_err(shared::conflict)?;
            db.append_audit(&actor, "model_preset_removed", &target);
            return Ok(json!({ "ok": true, "deleted": target }));
        }
        let mut providers: Vec<SharedProviderRecord> = shared::read_setting(&tx, MODEL_ROUTER_PROVIDERS_KEY)?;
        let Some(pos) = providers.iter().position(|p| p.id == target) else {
            return Err(eva_local::LocalError::NotFound(
                "Shared provider not found.".into(),
            ));
        };
        let removed = providers.remove(pos);
        shared::write_setting(&tx, MODEL_ROUTER_PROVIDERS_KEY, &providers, &actor)?;
        shared::remove_default(&tx, Some(&removed), &actor)?;
        menu::forget(&tx, &removed.connection_id())?;
        if removed.key_in_vault() && removed.stored_slot_valid() {
            let vault = provider_vault(&db, false);
            match vault.delete(eva_plugins::VAULT_SERVICE, &removed.vault_slot) {
                Ok(()) | Err(eva_plugins::VaultError::NotFound) => {
                    // Older versions also copied this provider to eva.toml.
                    s.cfg.forget_lane_vault_slot(&removed.vault_slot);
                }
                Err(_) => return Err(eva_local::LocalError::Conflict(
                    "Unlock the vault and try removing the connection again.".into(),
                )),
            }
        }
        tx.commit().map_err(shared::conflict)?;
        db.append_audit(&actor, "model_router_provider_removed", &format!("id={}", removed.id));
        Ok::<_, eva_local::LocalError>(json!({ "ok": true, "deleted": removed.id }))
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(eva_local::LocalError::Conflict(msg))) if msg == shared::MODELS_ATTACHED =>
            err(StatusCode::CONFLICT, "models_attached", msg),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Removing shared provider failed.",
        ),
    }
}

async fn api_harness_defaults_get(
    State(s): State<LocalState>,
    headers: HeaderMap,
    Query(q): Query<FreshQuery>,
) -> Response {
    if let Err(e) = owner(&s.cfg, &headers) {
        return e;
    }
    let fresh = q.is_fresh();
    let cfg = Arc::clone(&s.cfg);
    let provider = Arc::clone(&s.provider);
    let db = s.db.clone();
    match tokio::task::spawn_blocking(move || {
        let harness_settings = crate::freehand_chat::build_harness_settings(&cfg);
        let machines_report = provider.machines(fresh);
        let mut machines = vec![json!({
            "id": "local",
            "label": "This computer",
            "kind": "local",
            "ready": true,
        })];
        for m in machines_report.machines {
            let ready = m
                .last_check
                .as_ref()
                .and_then(|c| c.reachable)
                .unwrap_or(false);
            machines.push(json!({
                "id": m.name,
                "label": m.name,
                "kind": "ssh",
                "ready": ready,
            }));
        }
        let defaults = match db.as_ref() {
            Some(db) => read_harness_defaults_map(db).unwrap_or_default(),
            None => BTreeMap::new(),
        };
        json!({
            "machines": machines,
            "harnesses": harness_settings.available_agents,
            "agent_setup": harness_settings.agent_setup,
            "freehand": harness_settings.freehand,
            "defaults": defaults,
        })
    })
    .await
    {
        Ok(v) => Json(v).into_response(),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Reading harness defaults failed.",
        ),
    }
}

async fn api_harness_defaults_put(
    State(s): State<LocalState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let actor = match owner(&s.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let Some(db) = s.db.clone() else {
        return err(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "Database unavailable in this server context.",
        );
    };
    let input = match serde_json::from_slice::<SaveHarnessDefaultInput>(&body) {
        Ok(v) if !v.harness.trim().is_empty() => v,
        _ => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "Specify a harness id to save its default.",
            )
        }
    };
    // This route only updates this daemon. Legacy machine records are still
    // listed and preserved, but never acted as settings on the paired host.
    if !matches!(input.machine.trim(), "" | "local") {
        return err(StatusCode::BAD_REQUEST, "bad_request",
            "Open Models on the paired computer to change its defaults.");
    }
    let mut harness = input.harness.trim().to_ascii_lowercase();
    if harness == "harness" {
        harness = "eva".into();
    }
    if !SHARED_HARNESSES.contains(&harness.as_str()) {
        return err(StatusCode::BAD_REQUEST, "bad_request",
            "Choose a compatible agent or use Agent sign-ins for a named profile.");
    }
    let mut entry = HarnessDefaultEntry {
        default_model: input.default_model.trim().to_string(),
        default_preset: input.default_preset.trim().to_string(),
        default_account_id: input.default_account_id.trim().to_string(),
    };
    match tokio::task::spawn_blocking(move || {
        let id = &entry.default_account_id;
        if entry.unsupported_freehand_choice(&harness).is_some() {
            return Err(eva_local::LocalError::BadRequest(
                "Choose FreeHand default or a saved API account for Work.".into()));
        }
        if [&entry.default_model, &entry.default_preset].iter().any(|s| {
            let raw = s.strip_prefix("vendor_profile:").unwrap_or(s).trim();
            crate::agent_profiles::is_vendor(raw) || raw.starts_with("shared:")
                || crate::model_connections::managed_id(raw)
        }) || (!id.is_empty() && !id.starts_with("shared:") && !crate::model_connections::managed_id(id)) {
            return Err(eva_local::LocalError::BadRequest("Choose a default sign-in in Models → Agent sign-ins.".into()));
        }
        if id.is_empty() {
            let preset = entry.default_preset.as_str();
            let model = entry.default_model.as_str();
            let native = harness == "eva" && preset.strip_prefix("lane:").is_some_and(|lane| {
                s.cfg.effective_lanes().into_iter()
                    .chain(crate::vertex_accounts::choices(&s.cfg, &db))
                    .any(|l| l.id == lane && l.enabled
                    && !matches!(l.kind, eva_router::LaneKind::Cli { .. }))
                    || crate::agent_profiles::lent::lane(&s.cfg, &db, lane).is_ok()
            });
            if (!native && !matches!(preset, "" | "default")) || (!model.is_empty() && model != preset) {
                return Err(eva_local::LocalError::BadRequest(
                    "Choose an available model in Models. Set OMP Work presets separately.".into()));
            }
        }
        // Hold one write lock from checking the account through updating the
        // map so a removal or an edit to another agent cannot be overwritten.
        let mut conn = db.open_conn().map_err(eva_local::LocalError::Conflict)?;
        let tx = shared::begin_edit(&mut conn)?;
        if !id.is_empty() {
            let rec = shareable_providers(&db).into_iter()
                .find(|p| p.connection_id() == *id && p.supported())
                .ok_or_else(|| eva_local::LocalError::BadRequest("Choose a saved connection in Models.".into()))?;
            entry = rec.defaults_for(&harness);
            shared::check_preferred(&tx, Some(&harness), input.expected_preferred.as_deref())?;
            // A FreeHand API default applies to Work only. Chat still needs
            // the selected FreeHand sign-in.
            if let Some(id) = input.expected_preferred.filter(|_| harness != "freehand") {
                tx.execute("UPDATE agent_choices SET preferred=0 WHERE id=?1", [id])
                    .map_err(shared::conflict)?;
            }
        } else if input.expected_preferred.is_some() {
            return Err(eva_local::LocalError::BadRequest("Choose a saved API connection in Models.".into()));
        }
        let mut map: HarnessDefaults = shared::read_setting(&tx, HARNESS_DEFAULTS_KEY)?;
        let per_machine = map.entry("local".into()).or_default();
        if entry.default_model.is_empty()
            && entry.default_preset.is_empty()
            && entry.default_account_id.is_empty()
        {
            per_machine.remove(&harness);
        } else {
            per_machine.insert(harness.clone(), entry);
        }
        shared::write_setting(&tx, HARNESS_DEFAULTS_KEY, &map, &actor)?;
        menu::release_work(&tx, Some(&harness), &actor)?;
        tx.commit().map_err(shared::conflict)?;
        db.append_audit(
            &actor,
            "harness_defaults_updated",
            &format!("machine=local harness={harness}"),
        );
        Ok::<_, eva_local::LocalError>(json!({ "ok": true, "defaults": map }))
    })
    .await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => local_err(e),
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Saving harness defaults failed.",
        ),
    }
}

async fn api_harnesses_install_batteries(
    State(s): State<LocalState>,
    headers: HeaderMap,
) -> Response {
    let actor = match owner(&s.cfg, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    crate::freehand_chat::install_user_batteries(
        &s.cfg, s.db.as_ref(), &actor, "harness_batteries_installed",
    ).await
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

/// Mount all `/api/local/*` routes bound to both `db.data_dir()` and `EvaDb`.
pub fn routes_with_db<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    db: EvaDb,
) -> Router<S> {
    let provider = Arc::new(RealLocalProvider::with_data_dir(
        Arc::clone(&cfg),
        db.data_dir(),
    ));
    routes_with_provider_and_db(cfg, provider, Some(db))
}

/// Mount all `/api/local/*` routes with an injected [`LocalProvider`] (for tests).
pub fn routes_with_provider<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    provider: Arc<dyn LocalProvider>,
) -> Router<S> {
    routes_with_provider_and_db(cfg, provider, None)
}

/// Mount all `/api/local/*` routes with an injected [`LocalProvider`] and optional [`EvaDb`].
pub fn routes_with_provider_and_db<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    provider: Arc<dyn LocalProvider>,
    db: Option<EvaDb>,
) -> Router<S> {
    Router::new()
        .route("/api/local/doctor", get(api_doctor))
        .route(
            "/api/local/doctor/repair",
            // The sentence about the repair names whole paths.
            post(doctor_repair::run).layer(axum::extract::DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/api/local/small-browser",
            post(small_browser::handle).layer(axum::extract::DefaultBodyLimit::max(64)),
        )
        .route(
            "/api/local/sign-in-browser",
            post(sign_in_browser::handle).layer(axum::extract::DefaultBodyLimit::max(64)),
        )
        .route(
            "/api/local/offline-checks",
            post(offline::run).layer(axum::extract::DefaultBodyLimit::max(64)),
        )
        .route(
            "/api/local/model-router/openrouter/models",
            post(openrouter_catalog::run).layer(axum::extract::DefaultBodyLimit::max(64)),
        )
        .route("/api/local/hardware", get(api_hardware))
        .route("/api/local/servers", get(api_servers))
        .route("/api/local/servers/models", post(api_server_models))
        .route("/api/local/models", get(api_models))
        .route("/api/local/models/downloads", get(api_models_downloads))
        .route("/api/local/models/{id}/download", post(api_model_download))
        .route("/api/local/models/{id}/cancel", post(api_model_download_cancel))
        .route("/api/local/models/{id}", delete(api_model_delete))
        .route("/api/local/engine", get(api_engine_status))
        .route("/api/local/engine/install", post(api_engine_install))
        .route("/api/local/engine/jobs/{job}", get(api_engine_job))
        .route("/api/local/engine/start", post(api_engine_start))
        .route("/api/local/engine/stop", post(api_engine_stop))
        .route("/api/local/model-router", get(api_model_router))
        .route(
            "/api/local/native-presets",
            get(native_presets::list).post(native_presets::change)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            "/api/local/setup-package",
            get(setup_package::export).post(setup_package::import)
                .layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024 + 256)),
        )
        .route(
            "/api/local/model-menu",
            get(menu::get).post(menu::post).layer(axum::extract::DefaultBodyLimit::max(256 * 1024)),
        )
        .route("/api/local/sign-ins", get(sign_ins::list))
        .route("/api/local/image-models",
            get(image_models::get).post(image_models::post).layer(axum::extract::DefaultBodyLimit::max(2048)))
        .route(
            "/api/local/sign-ins/check",
            post(sign_ins::check).layer(axum::extract::DefaultBodyLimit::max(4 * 1024)),
        )
        .route("/api/local/model-router/default", put(api_model_router_default))
        .route(
            "/api/local/model-router/provider",
            post(api_model_router_provider_add),
        )
        .route(
            "/api/local/model-router/provider/{id}/models",
            post(shared::add_model),
        )
        .route("/api/local/model-router/provider/{id}/key", put(shared::put_key))
        .route(
            "/api/local/model-router/provider/{id}",
            delete(api_model_router_provider_delete).patch(shared::update_provider),
        )
        .route(
            "/api/local/harness-defaults",
            get(api_harness_defaults_get).put(api_harness_defaults_put),
        )
        .route("/api/local/harness-defaults/omp-work", put(omp_work::save))
        .route(
            "/api/local/harnesses/install-batteries",
            post(api_harnesses_install_batteries),
        )
        .route("/api/local/recommendation", get(api_recommendation))
        .route("/api/local/machines", get(api_machines).post(api_machine_add))
        .route("/api/local/machines/{name}/check", post(api_machine_check))
        .route(
            "/api/local/computers/connect",
            post(computers::connect).layer(axum::extract::DefaultBodyLimit::max(8 * 1024)),
        )
        .route("/api/local/computers/look", post(computers::look))
        .route("/api/local/computers/together", post(computers::together))
        .route("/api/local/computers/rename", post(computers::rename))
        .route("/api/local/computers/remove", post(computers::remove))
        .route("/api/local/plugins", get(api_plugins))
        .route("/api/local/plugins/native-sources", get(plugin_sources::list))
        .route(
            "/api/local/plugins/desktop",
            post(plugin_desktop::handle).layer(axum::extract::DefaultBodyLimit::max(512)),
        )
        .route(
            "/api/local/plugins/github-cli/login",
            post(plugin_sharing::github_login).layer(axum::extract::DefaultBodyLimit::max(64)),
        )
        .route(
            "/api/local/plugins/notion-cli/login",
            post(plugin_sharing::notion_login).layer(axum::extract::DefaultBodyLimit::max(128)),
        )
        .merge(chatgpt::routes())
        .merge(plugin_connect::routes())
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
            "/api/local/plugins/{account}/browser",
            post(plugin_browser::choose).layer(axum::extract::DefaultBodyLimit::max(256)),
        )
        .route(
            "/api/local/plugins/{account}/install",
            post(plugin_sharing::install).layer(axum::extract::DefaultBodyLimit::max(256)),
        )
        .route(
            "/api/local/plugins/{account}/project",
            post(plugin_sharing::project).layer(axum::extract::DefaultBodyLimit::max(512)),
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
        .with_state(LocalState { cfg, provider, db })
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    use serde_json::Value;

    #[test]
    fn checking_my_chrome_reads_its_state_without_starting_the_server() {
        struct Fake(PathBuf);
        impl eva_plugins::my_chrome::ChromeHost for Fake {
            fn data_dir(&self) -> Option<PathBuf> { Some(self.0.clone()) }
            fn is_chrome(&self, _pid: u32) -> bool { false }
            fn answers(&self, port: u16) -> bool { port == 45678 }
        }
        let home = tempfile::tempdir().unwrap();
        let chrome = tempfile::tempdir().unwrap();
        // Nothing listens at this address, so any contact would fail the check.
        let catalog = json!({"schema":1,"services":[{
            "id":"my-chrome","label":"My Chrome (signed in)","category":"browser","publisher":"Demo",
            "summary":"Local fixture.","transport":"http","auth":"none",
            "server":{"url":"http://127.0.0.1:9/"},"fields":[],"setup":["No setup."],
            "scopes_note":"","read_only_option":null,"docs_url":"https://example.com",
            "licence":"MIT","version":"hosted","requires":[],"network":"Loopback.",
            "warning":"","triggers":false
        }]});
        let store = eva_plugins::PluginStore::new(
            home.path(),
            eva_plugins::Catalog::from_json_str(&catalog.to_string()).unwrap(),
            eva_plugins::MemoryVault::new(),
        );
        let id = store
            .save_unassigned_account("my-chrome", "Mine", &Default::default(), &Default::default())
            .unwrap().id;
        let check = || test_plugin_account_with_chrome(&store, &id, &Fake(chrome.path().into())).unwrap();
        let closed = check();
        assert!(!closed.ok && closed.detail.starts_with("Chrome is not running"), "{}", closed.detail);
        // Windows keeps this file only while Chrome is open.
        std::fs::write(chrome.path().join("lockfile"), "").unwrap();
        assert!(check().detail.contains("chrome://inspect/#remote-debugging"));
        std::fs::write(chrome.path().join("DevToolsActivePort"), "45678\n/devtools/browser/demo").unwrap();
        let ready = check();
        assert!(ready.ok && ready.detail.starts_with("Chrome is ready."), "{}", ready.detail);
        assert!(probe_plugin_tools(&store, &id, &eva_plugins::PathLookup).is_ok_and(|r| r.tools.is_err()));
    }

    #[test]
    fn server_login_plugin_discovery_reports_unverified_sign_in_without_calling_tools() {
        let (url, requests) = crate::connectors::tests::fake_mcp("ok");
        for auth in ["server-login", "none"] {
            let home = tempfile::tempdir().unwrap();
            let catalog = json!({"schema":1,"services":[{
                "id":"demo","label":"Demo","category":"mail","publisher":"Demo",
                "summary":"Local discovery fixture.","transport":"http","auth":auth,
                "server":{"url":url},"fields":[],"setup":["No setup."],
                "scopes_note":"","read_only_option":null,"docs_url":"https://example.com",
                "licence":"MIT","version":"hosted","requires":[],"network":"Loopback.",
                "warning":"","triggers":false
            }]});
            let store = eva_plugins::PluginStore::new(
                home.path(),
                eva_plugins::Catalog::from_json_str(&catalog.to_string()).unwrap(),
                eva_plugins::MemoryVault::new(),
            );
            let id = store
                .save_unassigned_account("demo", "Demo", &Default::default(), &Default::default())
                .unwrap().id;
            let test = test_plugin_account_with_store(&store, &id).unwrap();
            assert!(test.ok && test.ready, "{}", test.detail);
            assert_eq!(test.tools_count, Some(2));
            assert_eq!(store.app(&id).unwrap().known.tools.len(), 2, "a test keeps the list");
            let unverified = auth == "server-login";
            assert_eq!(json!(test).get("sign_in_verified"), unverified.then_some(&Value::Bool(false)));
            assert_eq!(test.detail.contains("did not verify your sign-in"), unverified);
            assert_eq!(test.detail.contains("connected cleanly"), !unverified);
        }
        assert!(requests.lock().unwrap().iter().all(|r| !r.contains("tools/call")));
    }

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

    #[tokio::test]
    async fn github_cli_login_prefill_requires_owner_and_explicit_empty_post() {
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let app: Router = routes_with_provider(Arc::new(cfg), Arc::new(FakeProvider::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/local/plugins/github-cli/login", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            let owner = |req: ureq::Request| req.set("cf-access-authenticated-user-email", "owner@example.com");
            let error = |res: Result<ureq::Response, ureq::Error>| match res {
                Err(ureq::Error::Status(code, _)) => code,
                _ => panic!("expected a rejected request"),
            };
            assert_eq!(error(owner(ureq::get(&url)).call()), 405);
            assert_eq!(error(ureq::post(&url).send_json(json!({}))), 403);
            assert_eq!(error(owner(ureq::post(&url)).send_json(json!([]))), 400);
            assert_eq!(error(owner(ureq::post(&url)).send_json(json!({"host":"example.com"}))), 400);
            assert_eq!(error(owner(ureq::post(&format!("{url}?repository=other"))).send_json(json!({}))), 400);
            let response = owner(ureq::post(&url)).send_json(json!({})).unwrap();
            assert_eq!(response.header("cache-control"), Some("no-store"));
            assert_eq!(response.into_json::<Value>().unwrap(), json!({"ok":true,"login":"demo-user"}));
        }).await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn notion_cli_login_prefill_requires_owner_and_accepts_only_an_optional_workspace() {
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let app: Router = routes_with_provider(Arc::new(cfg), Arc::new(FakeProvider::new()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/local/plugins/notion-cli/login", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            let owner = |req: ureq::Request| req.set("cf-access-authenticated-user-email", "owner@example.com");
            let error = |res: Result<ureq::Response, ureq::Error>| match res {
                Err(ureq::Error::Status(code, _)) => code,
                _ => panic!("expected a rejected request"),
            };
            assert_eq!(error(owner(ureq::get(&url)).call()), 405);
            assert_eq!(error(ureq::post(&url).send_json(json!({}))), 403);
            for bad in [json!([]), json!({"page_id":"other"}), json!({"workspace_id":null}), json!({"token":"unsupported"})] {
                assert_eq!(error(owner(ureq::post(&url)).send_json(bad)), 400);
            }
            assert_eq!(error(owner(ureq::post(&format!("{url}?page_id=other"))).send_json(json!({}))), 400);
            let other = "20000000-0000-4000-8000-000000000002";
            for (input,workspace) in [(json!({}),"10000000-0000-4000-8000-000000000001"), (json!({"workspace_id":other}),other)] {
                let response = owner(ureq::post(&url)).send_json(input).unwrap();
                assert_eq!(response.header("cache-control"), Some("no-store"));
                assert_eq!(response.into_json::<Value>().unwrap(),json!({
                    "ok":true,"workspace_id":workspace,"connection_id":"30000000-0000-4000-8000-000000000003","workspace_name":"Demo"
                }));
            }
        }).await.unwrap();
        server.abort();
    }

    impl LocalProvider for FakeProvider {
        fn github_login(&self) -> Result<String, eva_local::LocalError> {
            Ok("demo-user".into())
        }

        fn notion_login(&self, workspace: Option<&str>) -> Result<eva_plugins::notion::Connection, eva_local::LocalError> {
            Ok(eva_plugins::notion::Connection {
                workspace_id: workspace.unwrap_or("10000000-0000-4000-8000-000000000001").into(),
                connection_id:"30000000-0000-4000-8000-000000000003".into(),
                workspace_name:Some("Demo".into()),
            })
        }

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
                            cause: Some(eva_machines::Cause::SshOff),
                        }),
                        system: None,
                        os: None,
                        eva_version: None,
                        now_at: None,
                        repair: None,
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
                    file: std::path::PathBuf::new(),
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
    async fn adding_a_computer_requires_an_owner_and_saves_without_connecting() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let cfg = Arc::new(cfg);
        let provider = Arc::new(RealLocalProvider::with_data_dir(cfg.clone(), dir.path().into()));
        let state = LocalState { cfg, provider, db: None };
        let save = |headers, body: Value| {
            api_machine_add(State(state.clone()), headers, Bytes::from(body.to_string()))
        };
        let mut headers = HeaderMap::new();
        let input = json!({"name":"build", "target":"build-box"});
        assert_eq!(save(headers.clone(), input.clone()).await.status(), StatusCode::FORBIDDEN);
        headers.insert("cf-access-authenticated-user-email", "owner@example.com".parse().unwrap());
        let extra = json!({"name":"build", "target":"build-box", "pair":true});
        assert_eq!(save(headers.clone(), extra).await.status(), StatusCode::BAD_REQUEST);
        assert!(state.provider.machines(false).machines.is_empty());
        assert_eq!(save(headers.clone(), input.clone()).await.status(), StatusCode::CREATED);
        assert_eq!(save(headers, input).await.status(), StatusCode::BAD_REQUEST);
        let list = state.provider.machines(false);
        assert_eq!(list.machines.len(), 1);
        assert_eq!(list.machines[0].target, "build-box");
        assert!(list.machines[0].last_check.is_none());
    }

    #[tokio::test]
    async fn only_an_owner_can_check_image_accounts_or_change_the_image_budget() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let state = LocalState { cfg: Arc::new(cfg), provider: Arc::new(FakeProvider::new()), db: Some(db) };
        let put = |headers, body: Value| image_models::post(State(state.clone()), headers, Bytes::from(body.to_string()));
        let mut headers = HeaderMap::new();
        let edit = json!({"action":"save","choice":eva_images::Choice::default()});
        assert_eq!(image_models::get(State(state.clone()), headers.clone()).await.status(), StatusCode::FORBIDDEN);
        assert_eq!(put(headers.clone(), json!({"action":"check"})).await.status(), StatusCode::FORBIDDEN);
        assert_eq!(put(headers.clone(), edit.clone()).await.status(), StatusCode::FORBIDDEN);
        assert!(!dir.path().join(eva_images::CONFIG).exists());
        headers.insert("cf-access-authenticated-user-email", "owner@example.com".parse().unwrap());
        assert_eq!(put(headers.clone(), edit.clone()).await.status(), StatusCode::OK);
        assert_eq!(put(headers, edit).await.status(), StatusCode::CONFLICT);
        assert_eq!(eva_images::current(dir.path()).revision, 1);
    }

    #[tokio::test]
    async fn omp_work_preset_is_owner_only_and_accepts_no_account_fields() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let state = LocalState { cfg: Arc::new(cfg), provider: Arc::new(FakeProvider::new()), db: Some(db) };
        let put = |headers, body: Value| omp_work::save(State(state.clone()), headers, Bytes::from(body.to_string()));
        let mut headers = HeaderMap::new();
        let clear = json!({"expected":"", "preset":""});
        assert_eq!(put(headers.clone(), clear.clone()).await.status(), StatusCode::FORBIDDEN);
        headers.insert("cf-access-authenticated-user-email", "owner@example.com".parse().unwrap());
        for body in [json!(["", ""]), json!({"preset":""}), json!({"expected":"","preset":"","account":"test"}),
            json!({"expected":"", "preset":"--model"})] {
            assert_eq!(put(headers.clone(), body).await.status(), StatusCode::BAD_REQUEST);
        }
        assert_eq!(put(headers.clone(), clear).await.status(), StatusCode::OK);
        assert_eq!(put(headers, json!({"expected":"old","preset":""})).await.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn offline_checks_are_owner_only_fixed_and_exclusive() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("owner");
        let (db, _) = EvaDb::open_daemon(&data).unwrap();
        let before = std::fs::read(data.join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
        let app: Router = routes_with_provider_and_db(Arc::new(cfg), Arc::new(FakeProvider::new()), Some(db));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/local/offline-checks", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let result = tokio::task::spawn_blocking(move || {
            let post = |suffix: &str, body: &str, owner: bool| {
                let mut req = ureq::post(&format!("{url}{suffix}")).set("Content-Type", "application/json");
                if owner {
                    req = req.set("cf-access-authenticated-user-email", "owner@example.com");
                }
                let response = match req.send_string(body) {
                    Ok(r) | Err(ureq::Error::Status(_, r)) => r,
                    Err(e) => panic!("{e}"),
                };
                (response.status(), response.into_json::<Value>().unwrap())
            };
            let slot = offline::SLOT.try_acquire().unwrap();
            assert_eq!(post("", "{}", false).0, 403);
            for (query, body) in [("", r#"{"folder":"example"}"#), ("?task=example", "{}"), ("", "[]"), ("", "{")] {
                let (status, error) = post(query, body, true);
                assert_eq!(status, 400);
                assert!(!error.to_string().contains("example"));
            }
            assert_eq!(post("", "{}", true).0, 409);
            drop(slot);
            post("", "{}", true)
        }).await.unwrap();
        server.abort();
        let (status, report) = result;
        assert_eq!(status, 200);
        assert!(chrono::DateTime::parse_from_rfc3339(report["checked_at"].as_str().unwrap()).is_ok());
        assert!(report["elapsed_ms"].is_u64());
        assert_eq!(report, json!({
            "offline": true, "checked_at": report["checked_at"], "elapsed_ms": report["elapsed_ms"],
            "checks": [
                {"id":"edit_timeout", "passed":true},
                {"id":"deferred_write", "passed":true},
                {"id":"folder_memory", "passed":true}
            ]
        }));
        assert_eq!(std::fs::read(data.join("eva.db")).unwrap(), before);
    }

    #[tokio::test]
    async fn model_library_skips_server_discovery_without_changing_full_reports() {
        let provider = Arc::new(FakeProvider::new());
        let app: Router = routes_with_provider(Arc::new(EvaConfig::default()), provider.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/local/model-router?fresh=1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            let library: Value = ureq::get(&url).set("X-Eva-Model-View", "library")
                .call().unwrap().into_json().unwrap();
            assert!(library["catalog"].is_array());
            assert!(library.get("servers").is_none());
            assert_eq!(provider.servers_fresh_calls.load(Ordering::SeqCst), 0);
            let full: Value = ureq::get(&url).call().unwrap().into_json().unwrap();
            assert!(full["servers"].is_array());
            assert_eq!(provider.servers_fresh_calls.load(Ordering::SeqCst), 1);
        }).await.unwrap();
        server.abort();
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

    /// The fixed services save every account with automatic effort, so no form offers a level.
    #[test]
    fn a_fixed_service_offers_no_effort() {
        for (id, _, base) in HOSTED_APIS {
            assert!(eva_router::account_effort_levels(base).is_empty(), "{id}");
        }
    }

    #[test]
    fn a_lane_of_a_service_that_eva_knows_has_its_name() {
        let named = |base: &str| {
            let text = format!("[[lanes]]\nid = \"box\"\nkind = \"openai\"\nbase_url = {base:?}\nmodel = \"demo\"\n");
            let lane = crate::config::load_config_str(&text).unwrap().effective_lanes().remove(0);
            (crate::model_catalog::classify_lane(&lane).3, eva_local::lane_kind_plain(&lane.kind))
        };
        for (_, name, base) in HOSTED_APIS {
            assert_eq!(named(base), (name, name));
        }
        assert_eq!((named(DEEPSEEK_API_BASE).0, named(XAI_API_BASE).0), ("DeepSeek", "xAI"));
        assert_eq!(named("https://example.com/v1"), ("OpenAI-compatible", "OpenAI-compatible server"));
    }

    #[test]
    fn a_lane_names_its_server_only_on_this_computer_and_without_a_sign_in() {
        let server = |base: &str| {
            let text = format!("[[lanes]]\nid = \"box\"\nkind = \"openai\"\nbase_url = {base:?}\nmodel = \"demo\"\n");
            server_here(&crate::config::load_config_str(&text).unwrap().effective_lanes()[0])
        };
        assert_eq!(server("http://localhost:8080/v1/chat/completions"), "http://localhost:8080");
        assert_eq!(server("http://demo:made-up@127.0.0.1:8080/v1?key=made-up"), "http://127.0.0.1:8080");
        assert_eq!(server("http://[::1]:8080/v1"), "http://[::1]:8080");
        assert_eq!(server("http://192.0.2.10:8080/v1"), "");
        assert_eq!(server("https://example.com/v1"), "");
    }

    #[test]
    fn plugin_agent_access_reports_only_allowed_accounts_and_read_only_limits() {
        let temp = TempDir::new("plugin-access");
        let db = crate::db::EvaDb::open(temp.path().join("eva.db")).unwrap();
        let store = eva_plugins::PluginStore::with_default_catalog(temp.path(), eva_plugins::MemoryVault::new()).unwrap();
        let add = |name| store.save_unassigned_account("playwright", name, &Default::default(), &Default::default()).unwrap().id;
        let first = add("First");
        let second = add("Second");
        let mut cfg = EvaConfig::default();
        cfg.agents.insert("eva".into(), crate::config::AgentConfig {
            chat_engine: Some(crate::config::ChatEngine::Omp),
            plugins: Some(vec![first.clone()]),
            ..Default::default()
        });
        let report = eva_local::plugins_with_vault(temp.path(), eva_plugins::MemoryVault::new()).unwrap();
        for level in [eva_worklevel::WorkLevel::Safe, eva_worklevel::WorkLevel::Balanced] {
            let rows = plugin_agent_access(&cfg, &report, db.list_dots().unwrap(), level, &Default::default(), temp.path());
            let main = rows.iter().find(|row| row.id == "eva").unwrap();
            assert_eq!(main.engine, "omp");
            assert_eq!(main.policy_accounts.as_slice(), [first.clone()]);
            assert!(!main.policy_accounts.contains(&second));
            assert_eq!(main.omp_read_only, level == eva_worklevel::WorkLevel::Safe);
            assert_eq!(main.pi_read_only, level == eva_worklevel::WorkLevel::Safe);
            assert_eq!(main.codex_read_only, main.pi_read_only);
            assert_eq!(main.claude_read_only, main.pi_read_only);
            assert_eq!(main.freehand_server_access, cfg!(unix) && level != eva_worklevel::WorkLevel::Safe);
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
        std::fs::write(dir.join("unins000.exe"), b"").unwrap();
        assert_eq!(build_update_status(&dir, Some(&fake_bin)).install_mode, "installer");
        let package = build_update_status(&dir, Some(Path::new("/usr/bin/eva-d")));
        assert_eq!(package.install_mode, "package");
        assert!(!package.backup_hint.contains("install.sh"));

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

            // The service names the account while there is one of it.
            let store = eva_plugins::PluginStore::open_default(&dir_check).unwrap();
            assert_eq!(store.find_account_any("github").unwrap().id, account_id);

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

    struct LocalManageFakeProvider {
        base: FakeProvider,
    }

    impl LocalProvider for LocalManageFakeProvider {
        fn doctor(&self, fresh: bool) -> Result<eva_local::DoctorReport, eva_local::LocalError> {
            self.base.doctor(fresh)
        }
        fn hardware(&self, fresh: bool) -> eva_local::HardwareReport {
            self.base.hardware(fresh)
        }
        fn servers(&self, fresh: bool) -> eva_local::ServersReport {
            self.base.servers(fresh)
        }
        fn models(&self) -> Result<eva_local::ModelsReport, eva_local::LocalError> {
            self.base.models()
        }
        fn recommendation(&self, fresh: bool) -> Result<eva_local::RecommendationReport, eva_local::LocalError> {
            self.base.recommendation(fresh)
        }
        fn machines(&self, fresh: bool) -> eva_local::MachinesReport {
            self.base.machines(fresh)
        }
        fn check_machine(&self, name: &str) -> Result<eva_local::MachineCheckReport, eva_local::LocalError> {
            self.base.check_machine(name)
        }
        fn plugins(&self, fresh: bool) -> Result<eva_local::PluginsReport, eva_local::LocalError> {
            self.base.plugins(fresh)
        }
        fn kits(&self, fresh: bool) -> eva_local::KitsReport {
            self.base.kits(fresh)
        }
        fn suggest_kits(&self, folder: &Path) -> Result<eva_local::KitSuggestionReport, eva_local::LocalError> {
            self.base.suggest_kits(folder)
        }
        fn carry_session(&self, folder: &Path, id: &str) -> Result<eva_local::CarrySessionReport, eva_local::LocalError> {
            self.base.carry_session(folder, id)
        }
        fn lanes(&self, _fresh: bool) -> eva_local::LanesReport {
            serde_json::from_value(json!({
                "checked_at": "2026-12-04T00:00:00Z",
                "lanes": [
                    {
                        "id": "primary",
                        "label": "Primary Model",
                        "kind": "openai",
                        "enabled": true,
                        "read_only": false,
                        "host": "127.0.0.1",
                        "reachable": true,
                        "needs_reauth": false,
                        "detail": "reachable"
                    },
                    {
                        "id": "cloud-demo",
                        "label": "Cloud Demo",
                        "kind": "Google Vertex",
                        "enabled": true,
                        "read_only": false,
                        "reachable": true,
                        "needs_reauth": false,
                        "detail": "Model access has not been tested."
                    },
                    {
                        "id": "off",
                        "label": "Unused Model",
                        "kind": "openai",
                        "enabled": false,
                        "read_only": false,
                        "host": "127.0.0.1",
                        "reachable": true,
                        "needs_reauth": false,
                        "detail": "disabled"
                    }
                ]
            }))
            .expect("valid test lanes report")
        }
        fn packs(&self, fresh: bool) -> Result<eva_local::PacksReport, eva_local::LocalError> {
            self.base.packs(fresh)
        }
        fn pack_plan(&self, id: &str, without_local_model: bool, download_own_model: bool, fresh: bool) -> Result<eva_local::PackPlanReport, eva_local::LocalError> {
            self.base.pack_plan(id, without_local_model, download_own_model, fresh)
        }
        fn pack_setup(&self, id: &str, without_local_model: bool, download_own_model: bool) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
            self.base.pack_setup(id, without_local_model, download_own_model)
        }
        fn pack_job(&self, job: &str) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
            self.base.pack_job(job)
        }
        fn pack_job_stop(&self, job: &str) -> Result<eva_local::PackJobReport, eva_local::LocalError> {
            self.base.pack_job_stop(job)
        }
        fn pack_remove(&self, id: &str) -> Result<eva_local::PackRemoveReport, eva_local::LocalError> {
            self.base.pack_remove(id)
        }
        fn engine_status(&self) -> Result<Value, eva_local::LocalError> {
            Ok(json!({ "info": { "backend": "cpu", "engine_ready": false }, "server": { "running": false }, "binary_found": null }))
        }
        fn install_engine(&self, backend: Option<String>, _release: Option<String>) -> Result<Value, eva_local::LocalError> {
            Ok(json!({ "ok": true, "job_id": "eng_test1", "job": { "job_id": "eng_test1", "status": "done", "backend": backend } }))
        }
        fn engine_job(&self, job_id: &str) -> Result<Value, eva_local::LocalError> {
            Ok(json!({ "job": { "job_id": job_id, "status": "done", "percent": 100 } }))
        }
        fn start_local_server(&self, model_id: &str, _ctx: Option<u64>, _port: Option<u16>, _replace: Option<&eva_engines::serve::ReviewedServer>) -> Result<Value, eva_local::LocalError> {
            Ok(json!({ "ok": true, "outcome": { "outcome": "started", "model_id": model_id } }))
        }
        fn stop_local_server(&self, _expected: Option<&eva_engines::serve::ReviewedServer>) -> Result<Value, eva_local::LocalError> {
            Ok(json!({ "ok": true, "outcome": "stopped" }))
        }
        fn download_model(&self, model_id: &str) -> Result<Value, eva_local::LocalError> {
            Ok(json!({ "ok": true, "model_id": model_id }))
        }
        fn download_jobs(&self) -> Result<Value, eva_local::LocalError> {
            Ok(json!({ "jobs": { "qwen-4b": { "phase": "downloading", "done": 50, "total": 100 } } }))
        }
        fn cancel_model_download(&self, model_id: &str) -> Result<Value, eva_local::LocalError> {
            Ok(json!({ "ok": true, "model_id": model_id }))
        }
        fn delete_model(&self, model_id: &str) -> Result<Value, eva_local::LocalError> {
            Ok(json!({ "ok": true, "removed": model_id }))
        }
    }

    #[tokio::test]
    async fn stale_api_default_cannot_fall_back_to_the_host_for_chat_or_work() {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::tests::offline_state(&dir.path().join("data"));
        let manager = state.work_sessions.as_ref().unwrap();
        manager.set_test_bin("omp", dir.path().join("unavailable"));
        let rec = new_openrouter_sign_in("Former".into(), "demo/old".into(), String::new());
        let conn = state.db.open_conn().unwrap();
        let mut defaults = HarnessDefaults::new();
        for harness in SHARED_HARNESSES {
            defaults.entry("local".into()).or_default().insert(
                (*harness).into(), rec.defaults_for(harness),
            );
        }
        // Simulate older settings left behind by an interrupted account removal.
        shared::write_setting(&conn, HARNESS_DEFAULTS_KEY, &defaults, "test").unwrap();
        for engine in [crate::config::ChatEngine::Omp, crate::config::ChatEngine::Harness] {
            let result = crate::chat_route::prepare(
                &state, &HeaderMap::new(), false, None, Some(engine), None, None,
            ).await;
            assert_eq!(result.err().map(|r| r.status()), Some(StatusCode::CONFLICT));
        }
        for harness in ["omp", "eva", "freehand"] {
            let attempt = manager.create_session("owner", crate::work_sessions::CreateWorkSessionRequest {
                harness: Some(harness.into()), cwd: Some(dir.path().display().to_string()),
                ..Default::default()
            }).await;
            assert!(matches!(attempt, Err(crate::work_sessions::WorkSessionError::Conflict {
                code:"model_unavailable", ..
            })));
        }
        let choices = default_harnesses(&state.db);
        for harness in SHARED_HARNESSES {
            assert_eq!(choices[*harness]["connection_id"], rec.connection_id());
        }
        write_harness_defaults_map(&state.db, &HarnessDefaults::new(), "test").unwrap();
        assert!(crate::chat_route::prepare(&state, &HeaderMap::new(), false, None,
            Some(crate::config::ChatEngine::Omp), None, None).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn coding_defaults_change_only_local_routes_and_preserve_legacy_machine_entries() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let mut defaults = HarnessDefaults::new();
        defaults.entry("gpu-box".into()).or_default().insert(
            "omp".into(), HarnessDefaultEntry {
                default_model: "demo-model".into(), default_preset: "local-demo".into(),
                ..Default::default()
            },
        );
        write_harness_defaults_map(&db, &defaults, "test").unwrap();
        let state = LocalState {
            cfg: Arc::new(EvaConfig::default()), provider: Arc::new(FakeProvider::new()),
            db: Some(db.clone()),
        };
        let put = |body: Value| api_harness_defaults_put(
            State(state.clone()), HeaderMap::new(), Bytes::from(body.to_string()),
        );
        for rejected in [
            json!({"machine":"gpu-box","harness":"omp","default_preset":"default"}),
            json!({"machine":"new-box","harness":"eva","default_preset":"lane:local"}),
            json!({"harness":"codex","default_model":"demo-model"}),
            json!({"harness":"omp","default_preset":"local-demo"}),
            json!({"harness":"pi","default_preset":"lane:local"}),
            json!({"harness":"eva","default_preset":"lane:missing"}),
        ] {
            assert_eq!(put(rejected).await.status(), StatusCode::BAD_REQUEST);
        }
        assert_eq!(put(json!({"harness":"omp","default_preset":"default"})).await.status(), StatusCode::OK);
        let saved = read_harness_defaults_map(&db).unwrap();
        assert_eq!(saved.len(), 2);
        assert_eq!(saved["gpu-box"]["omp"].default_preset, "local-demo");
        assert_eq!(default_harnesses(&db)["omp"]["preset"], "default");
    }

    #[tokio::test]
    async fn harness_defaults_reject_mismatched_accounts_without_replacing_a_working_choice() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let codex = "vp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        crate::agent_profiles::seed_test(&db, codex, "codex", "chatgpt", "sample");
        let rec = new_openrouter_sign_in("First".into(), "demo/one".into(), String::new());
        let conn = db.open_conn().unwrap();
        shared::write_setting(&conn, MODEL_ROUTER_PROVIDERS_KEY, &[&rec], "test").unwrap();
        let state = LocalState {
            cfg: Arc::new(EvaConfig::default()), provider: Arc::new(FakeProvider::new()),
            db: Some(db.clone()),
        };
        let put = |body: Value| api_harness_defaults_put(
            State(state.clone()), HeaderMap::new(), Bytes::from(body.to_string()),
        );
        let work = |program: &str| shared::write_setting(&conn, "model_menu.defaults",
            &json!({"work":{"route":{"engine":program, "work":{"harness":program}}}}), "test").unwrap();
        work("omp");
        let choice = json!({"harness":"omp", "default_account_id":rec.connection_id()});
        assert_eq!(put(choice).await.status(), StatusCode::OK);
        assert!(menu::work_default(&db).is_none(), "the newer default of the program did not count");
        work("claude");
        for bad in [
            json!({"harness":"omp", "default_account_id":codex}),
            json!({"harness":"omp", "default_preset":format!("vendor_profile:{codex}")}),
            json!({"harness":"omp", "default_account_id":"unknown"}),
            json!({"harness":"freehand", "default_preset":"former-host"}),
            json!({"harness":"omp", "account_id":rec.connection_id()}),
            json!({"harness":"omp", "default_account_id":"shared:removed"}),
            json!({"harness":"omp", "default_model":rec.connection_id()}),
            json!({"harness":"codex", "default_account_id":rec.connection_id()}),
            json!({"machine":"remote", "harness":"omp", "default_account_id":rec.connection_id()}),
        ] {
            assert_eq!(put(bad).await.status(), StatusCode::BAD_REQUEST);
            assert_eq!(provider_default(&db, "omp").as_ref(), Some(&rec));
        }
        assert!(menu::work_default(&db).is_some());

        let omp = "vp_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        crate::agent_profiles::seed_test(&db, omp, "omp", "openai-codex", "other");
        let preferred = |id| conn.query_row("SELECT preferred FROM agent_choices WHERE id=?1",
            [id], |r| r.get::<_, bool>(0)).unwrap();
        crate::agent_profiles::set_preferred_profile(&db, codex, "test").unwrap();
        let choice = json!({"harness":"omp", "default_account_id":rec.connection_id()});
        assert_eq!(put(choice.clone()).await.status(), StatusCode::OK);
        assert!(preferred(codex));
        crate::agent_profiles::set_preferred_profile(&db, omp, "test").unwrap();
        assert!(provider_default(&db, "omp").is_none());
        assert_eq!(put(choice.clone()).await.status(), StatusCode::CONFLICT);
        let mut reviewed = choice;
        reviewed["expected_preferred"] = json!(codex);
        assert_eq!(put(reviewed.clone()).await.status(), StatusCode::CONFLICT);
        assert!(preferred(omp));
        assert!(provider_default(&db, "omp").is_none());
        reviewed["expected_preferred"] = json!(omp);
        assert_eq!(put(reviewed.clone()).await.status(), StatusCode::OK);
        assert!(!preferred(omp));
        assert_eq!(provider_default(&db, "omp").as_ref(), Some(&rec));
        assert_eq!(put(reviewed).await.status(), StatusCode::CONFLICT);

        let freehand = "vp_cccccccccccccccccccccccccccccccc";
        crate::agent_profiles::seed_test(&db, freehand, "freehand", "chatgpt", "third");
        conn.execute("INSERT INTO agent_choices(id,preferred) VALUES(?1,1)", [freehand]).unwrap();
        let work = json!({"harness":"freehand", "default_account_id":rec.connection_id(),
                          "expected_preferred":freehand});
        assert_eq!(put(work).await.status(), StatusCode::OK);
        assert!(preferred(freehand));
        assert_eq!(provider_default(&db, "freehand").as_ref(), Some(&rec));
        assert_eq!(provider_default(&db, "omp").as_ref(), Some(&rec));
        let global = |id| api_model_router_default(State(state.clone()), HeaderMap::new(),
            Bytes::from(json!({"kind":"shared_provider", "id":rec.id, "expected_preferred":id}).to_string()));
        for stale in ["", codex] {
            assert_eq!(global(stale).await.status(), StatusCode::CONFLICT);
            assert!(preferred(freehand));
            assert!(read_default_provider_id(&db).is_none());
        }
        assert_eq!(global(freehand).await.status(), StatusCode::OK);
        assert!(!preferred(freehand));
        assert_eq!(read_default_provider_id(&db), Some(rec.id));
    }

    #[tokio::test]
    async fn named_defaults_replace_only_the_global_and_selected_agents_api_choices() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let codex = "vp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let omp = "vp_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        crate::agent_profiles::seed_test(&db, codex, "codex", "chatgpt", "first");
        crate::agent_profiles::seed_test(&db, omp, "omp", "openai-codex", "second");
        let first = new_openrouter_sign_in("First".into(), "demo/one".into(), String::new());
        let other = new_openrouter_sign_in("Other".into(), "demo/two".into(), String::new());
        let conn = db.open_conn().unwrap();
        shared::write_setting(&conn, MODEL_ROUTER_PROVIDERS_KEY, &[&first, &other], "test").unwrap();
        shared::set_provider_default(&db, &first, "test", true, None).unwrap();
        let mut map = read_harness_defaults_map(&db).unwrap();
        let local = map.get_mut("local").unwrap();
        local.insert("omp".into(), other.defaults_for("omp"));
        let managed = "mc_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        local.get_mut("pi").unwrap().default_account_id = managed.into();
        map.entry("remote".into()).or_default().insert("omp".into(), first.defaults_for("omp"));
        write_harness_defaults_map(&db, &map, "test").unwrap();

        let cfg = Arc::new(EvaConfig::default());
        let accounts = Arc::new(crate::model_connections::Accounts::new(cfg.clone(), db.clone()));
        let state = LocalState { cfg, provider: Arc::new(FakeProvider::new()), db: Some(db.clone()) };
        let mut headers = HeaderMap::new();
        headers.insert("content-type", "application/json".parse().unwrap());
        let body = json!({"action":"prefer", "id":codex, "enabled":true});
        let reply = crate::agent_profiles::act(State(accounts), headers.clone(), Bytes::from(body.to_string())).await;
        assert_eq!(reply.status(), StatusCode::OK);
        assert!(read_default_provider_id(&db).is_none());
        assert!(provider_default(&db, "eva").is_none());
        assert!(provider_default(&db, "freehand").is_none());
        assert_eq!(provider_default(&db, "omp"), Some(other));

        let put = || api_model_router_default(State(state.clone()), headers.clone(),
            Bytes::from(json!({"kind":"vendor_profile","id":omp}).to_string()));
        // A failed preference write must leave the previous choice and API override intact.
        conn.execute_batch("CREATE TRIGGER reject_choice BEFORE INSERT ON agent_choices
            BEGIN SELECT RAISE(ABORT, 'fixture'); END;").unwrap();
        assert_eq!(put().await.status(), StatusCode::CONFLICT);
        assert!(provider_default(&db, "omp").is_some());
        let preferred = || conn.query_row("SELECT id FROM agent_choices WHERE preferred=1",
            [], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(preferred(), codex);
        conn.execute_batch("DROP TRIGGER reject_choice").unwrap();
        assert_eq!(put().await.status(), StatusCode::OK);
        assert_eq!(preferred(), omp);
        assert!(provider_default(&db, "omp").is_none());
        let saved = read_harness_defaults_map(&db).unwrap();
        assert_eq!(saved["local"]["pi"].default_account_id, managed);
        assert_eq!(saved["remote"]["omp"].default_account_id, first.connection_id());
        assert_eq!(list_shared_providers(&db).len(), 2);
    }

    #[tokio::test]
    async fn vertex_default_uses_native_order_without_overwriting_distinct_agent_choices() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg: EvaConfig = toml::from_str(r#"
            [[lanes]]
            id = "primary"
            kind = "openai"
            base_url = "http://127.0.0.1:8080/v1"
            model = "demo-model"
            [[lanes]]
            id = "cloud-demo"
            kind = "vertex"
            enabled = true
            project_id = "example-project"
            location = "global"
            model = "gemini-4-neon"
        "#).unwrap();
        let first = new_openrouter_sign_in("First".into(), "demo/one".into(), String::new());
        let other = new_openrouter_sign_in("Other".into(), "demo/two".into(), String::new());
        let conn = db.open_conn().unwrap();
        shared::write_setting(&conn, MODEL_ROUTER_PROVIDERS_KEY, &[&first, &other], "test").unwrap();
        shared::set_provider_default(&db, &first, "test", true, None).unwrap();
        let mut map = read_harness_defaults_map(&db).unwrap();
        map.get_mut("local").unwrap().insert("omp".into(), other.defaults_for("omp"));
        map.entry("remote".into()).or_default().insert("eva".into(), first.defaults_for("eva"));
        write_harness_defaults_map(&db, &map, "test").unwrap();
        let provider = Arc::new(LocalManageFakeProvider { base: FakeProvider::new() });
        let app = routes_with_provider_and_db(Arc::new(cfg), provider, Some(db.clone()));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/local/model-router", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        tokio::task::spawn_blocking(move || {
            let set: Value = ureq::put(&format!("{url}/default"))
                .send_json(json!({"kind":"lane","id":"cloud-demo"})).unwrap().into_json().unwrap();
            assert_eq!(set["order"]["answers_first"], "cloud-demo");
            let router: Value = ureq::get(&url).call().unwrap().into_json().unwrap();
            let row = router["routes"].as_array().unwrap().iter().find(|r| r["id"] == "cloud-demo").unwrap();
            assert_eq!(row["provider"], "Google Vertex");
            assert_eq!(row["model"], "gemini-4-neon");
            assert_eq!(row["compatible_harnesses"], json!(["eva"]));
            assert_eq!(row["is_first"], true);
            assert!(read_default_provider_id(&db).is_none());
            let defaults = read_harness_defaults_map(&db).unwrap();
            // Eva Native follows the order again, without an account of its own.
            assert!(provider_default(&db, "eva").is_none() && defaults["local"]["eva"].default_preset == "default");
            assert_eq!(defaults["local"]["omp"].default_account_id, other.connection_id());
            assert_eq!(defaults["remote"]["eva"].default_account_id, first.connection_id());
        }).await.unwrap();
        server.abort();
    }

    #[tokio::test]
    async fn local_engine_model_router_and_harness_defaults_roundtrip() {
        let dir = std::env::temp_dir().join(format!("eva-local-mgr-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let cfg: EvaConfig = toml::from_str(
            r#"
            [[lanes]]
            id = "primary"
            label = "Primary Model"
            kind = "openai"
            base_url = "http://127.0.0.1:8080/v1"
            model = "demo-model"
            "#,
        )
        .unwrap();
        let cfg = Arc::new(cfg);
        crate::agent_profiles::seed_test(&db, "vp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "codex", "openai", "acct-1");
        #[cfg(unix)]
        crate::agent_profiles::seed_test(&db, "vp_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", "pi", "openai-codex", "profile");
        let provider = Arc::new(LocalManageFakeProvider { base: FakeProvider::new() });
        let app = routes_with_provider_and_db(Arc::clone(&cfg), provider, Some(db))
            .layer(axum::middleware::from_fn(crate::whole_body::take));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://{addr}");

        tokio::task::spawn_blocking(move || {
            let eng: Value = ureq::get(&format!("{base}/api/local/engine")).call().unwrap().into_json().unwrap();
            assert_eq!(eng["info"]["backend"], "cpu");
            let inst: Value = ureq::post(&format!("{base}/api/local/engine/install")).send_json(json!({"backend": "cpu"})).unwrap().into_json().unwrap();
            assert_eq!(inst["job_id"], "eng_test1");
            let job: Value = ureq::get(&format!("{base}/api/local/engine/jobs/eng_test1")).call().unwrap().into_json().unwrap();
            assert_eq!(job["job"]["percent"], 100);
            let started: Value = ureq::post(&format!("{base}/api/local/engine/start")).send_json(json!({"model_id": "qwen-4b"})).unwrap().into_json().unwrap();
            assert_eq!(started["ok"], true);
            let stopped: Value = ureq::post(&format!("{base}/api/local/engine/stop")).send_json(json!({})).unwrap().into_json().unwrap();
            assert_eq!(stopped["ok"], true);

            let dl: Value = ureq::post(&format!("{base}/api/local/models/qwen-4b/download")).send_json(json!({})).unwrap().into_json().unwrap();
            assert_eq!(dl["model_id"], "qwen-4b");
            let jobs: Value = ureq::get(&format!("{base}/api/local/models/downloads")).call().unwrap().into_json().unwrap();
            assert_eq!(jobs["jobs"]["qwen-4b"]["phase"], "downloading");
            let cancel: Value = ureq::post(&format!("{base}/api/local/models/qwen-4b/cancel")).send_json(json!({})).unwrap().into_json().unwrap();
            assert_eq!(cancel["ok"], true);
            let del: Value = ureq::delete(&format!("{base}/api/local/models/qwen-4b")).call().unwrap().into_json().unwrap();
            assert_eq!(del["removed"], "qwen-4b");

            // Model router unifies configured lanes + signed-in vendor profiles (e.g. ChatGPT/Codex).
            let router: Value = ureq::get(&format!("{base}/api/local/model-router")).call().unwrap().into_json().unwrap();
            let routes = router["routes"].as_array().unwrap();
            assert!(routes.iter().any(|r| r["kind"] == "vendor_profile" && r["agent"] == "codex"));
            #[cfg(unix)]
            {
                let pi = routes.iter().find(|r| r["kind"] == "vendor_profile" && r["agent"] == "pi").unwrap();
                assert_eq!(pi["compatible_harnesses"], json!(["pi"]));
                assert_eq!(pi["chat_only"], true);
                assert_eq!(pi["can_set_default"], false);
                assert_eq!(pi["model_display"], "Choose a model");
                for (path, body) in [
                    ("model-router/default", json!({"kind":"vendor_profile","id":pi["id"]})),
                    ("harness-defaults", json!({"harness":"omp","default_account_id":pi["id"]})),
                ] {
                    let error = ureq::put(&format!("{base}/api/local/{path}")).send_json(body).unwrap_err();
                    assert!(matches!(error, ureq::Error::Status(400 | 409, _)));
                }
            }
            assert!(routes.iter().any(|r| r["kind"] == "lane" && r["id"] == "primary" && r["can_set_default"] == true));
            let off = routes.iter().find(|r| r["kind"] == "lane" && r["id"] == "off").unwrap();
            assert_eq!(off["can_set_default"], false);
            assert_eq!(off["ready"], false);

            let set_vp: Value = ureq::put(&format!("{base}/api/local/model-router/default"))
                .send_json(json!({"kind": "vendor_profile", "id": "vp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}))
                .unwrap().into_json().unwrap();
            assert_eq!(set_vp["ok"], true);

            let router2: Value = ureq::get(&format!("{base}/api/local/model-router")).call().unwrap().into_json().unwrap();
            assert_eq!(router2["active_default"]["kind"], "vendor_profile");

            // A native model can be selected locally. Writing a paired label
            // here cannot change a different daemon's settings.
            let err = ureq::put(&format!("{base}/api/local/harness-defaults"))
                .send_json(json!({"machine":"gpu-box","harness":"eva","default_preset":"lane:primary"}))
                .unwrap_err();
            assert!(matches!(err, ureq::Error::Status(400, _)));
            let saved: Value = ureq::put(&format!("{base}/api/local/harness-defaults"))
                .send_json(json!({
                    "machine": "local",
                    "harness": "eva",
                    "default_model": "lane:primary",
                    "default_preset": "lane:primary"
                }))
                .unwrap().into_json().unwrap();
            assert_eq!(saved["defaults"]["local"]["eva"]["default_model"], "lane:primary");
            let got: Value = ureq::get(&format!("{base}/api/local/harness-defaults")).call().unwrap().into_json().unwrap();
            assert_eq!(got["defaults"]["local"]["eva"]["default_preset"], "lane:primary");
            assert!(got["defaults"]["gpu-box"].is_null());
        })
        .await
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_computer_offline_note_names_key_tail_not_shared_eva_id() {
        use eva_machines::{ChildHandle, CommandError, CommandOutput, MachineHost, Machines, ProcessInfo};
        use std::collections::HashMap;
        use std::sync::Mutex;

        #[derive(Default)]
        struct OfflineHost {
            files: Mutex<HashMap<PathBuf, Vec<u8>>>,
        }

        impl MachineHost for OfflineHost {
            fn run_command(&self, _argv: &[String], _stdin: Option<&[u8]>, _timeout: Duration) -> Result<CommandOutput, CommandError> {
                Ok(CommandOutput {
                    exit_code: 255,
                    stdout: Vec::new(),
                    stderr: b"ssh: connect to host 192.0.2.10 port 22: Connection timed out".to_vec(),
                })
            }
            fn spawn_forward(&self, _argv: &[String], _log_path: &Path) -> Result<ChildHandle, CommandError> {
                Err(CommandError::Io("unused".into()))
            }
            fn poll_child(&self, _child: &ChildHandle) -> Option<i32> { None }
            fn end_child(&self, _child: &ChildHandle, _grace: Duration) {}
            fn inspect_process(&self, _pid: u32) -> Option<ProcessInfo> { None }
            fn end_pid(&self, _pid: u32, _grace: Duration) {}
            fn bind_free_port(&self, _preferred: Option<u16>) -> Result<u16, String> { Ok(41000) }
            fn port_accepts(&self, _port: u16) -> bool { false }
            fn pid_listening_on_port(&self, _pid: u32, _port: u16) -> Option<bool> { Some(false) }
            fn read_file(&self, path: &Path) -> Result<Vec<u8>, std::io::Error> {
                self.files.lock().unwrap().get(path).cloned()
                    .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "not found"))
            }
            fn write_file_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), std::io::Error> {
                self.files.lock().unwrap().insert(path.to_path_buf(), bytes.to_vec());
                Ok(())
            }
            fn remove_file(&self, path: &Path) -> Result<(), std::io::Error> {
                self.files.lock().unwrap().remove(path);
                Ok(())
            }
            fn ensure_private_dir(&self, _path: &Path) -> Result<(), std::io::Error> { Ok(()) }
            fn file_exists(&self, path: &Path) -> bool {
                self.files.lock().unwrap().contains_key(path)
            }
            fn list_tunnel_files(&self, _dir: &Path) -> Result<Vec<PathBuf>, std::io::Error> { Ok(Vec::new()) }
            fn now_unix_secs(&self) -> u64 { 1_700_000_000 }
            fn sleep_ms(&self, _millis: u64) {}
        }

        let dir = tempfile::tempdir().unwrap();
        let cfg = Arc::new(crate::config::EvaConfig::default());
        let provider = RealLocalProvider::with_data_dir(cfg, dir.path().to_path_buf());
        let mgr = Machines::new(dir.path(), OfflineHost::default());
        mgr.save("gpu-box", "user@192.0.2.10").unwrap();
        let id = eva_machines::identifier("user@192.0.2.10").unwrap();
        let key = mgr.identity("user@192.0.2.10").unwrap();
        mgr.host().files.lock().unwrap().insert(key.clone(), b"priv".to_vec());
        mgr.host().files.lock().unwrap().insert(
            key.with_extension("pub"),
            format!("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPageKeyTail123456 eva-{id}\n").into_bytes(),
        );

        let note = provider
            .remove_computer_with(&mgr, "user@192.0.2.10", true)
            .unwrap()
            .expect("offline remove should return a left-key note");
        assert!(note.contains("eyTail123456"), "should name the key tail: {note}");
        assert!(!note.contains(&format!("eva-{id}")), "must not name shared eva-<id>: {note}");
    }
}

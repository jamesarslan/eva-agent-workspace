//! Start, inspect, read logs for, and safely stop a local model server (`eva serve`).

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use chrono::DateTime;
use clap::{Args, Subcommand};
use eva_catalog::{CatalogEntry, EngineArgsPolicy};
use eva_endpoints::AuthState;
use eva_engines::{
    read_log_tail, read_record, server_status_with_keys, start_server_with_keys, stop_server,
    RealHost, ServeError, ServeKeyStore, ServeRecord, ServeStartOutcome, ServeStartRequest,
    StaleReason, StopOutcome, DEFAULT_LOG_TAIL_LINES, DEFAULT_READY_TIMEOUT_SECS,
    DEFAULT_SERVE_PORT, SERVE_VAULT_KEY,
};
use eva_hardware::{Backend as HardwareBackend, GpuVendor as HardwareGpuVendor};
use eva_plugins::{Vault, VaultError, VAULT_SERVICE};
use eva_recommend::{Backend, Hardware, MemoryModel, GIB};
use eva_setup::{
    RealHost as SetupRealHost, SetupHost, CONFIG_FILE_NAME, DEFAULT_BIND_PORT, TOKEN_ENV_KEY,
    TOKEN_FILE_NAME,
};
use serde::Serialize;

use crate::setup_cmd::{ClipboardTool, SystemClipboard};
use crate::{
    default_models_dir, emit_error, eva_data_dir, format_bytes, out_line, print_json, Style,
};

pub(crate) use crate::base::{CliVault, SERVER_KEY_REQUIRED_MSG};

const SERVE_KEY_USAGE_NOTE: &str =
    "Use this key in another program on this computer that needs to talk to Eva's model server.";

const NO_KEY_WARNING: &str =
    "Starting without a key: any program on this computer can use this model.";

const NO_VAULT_SERVE_MSG: &str =
    "This computer has no usable credential vault for the model server key. Run `eva serve --no-key` to start without a key.";

struct VaultKeyStore<'a>(&'a dyn Vault);

impl ServeKeyStore for VaultKeyStore<'_> {
    fn get_key(&self, name: &str) -> Result<Option<String>, String> {
        match self.0.get(VAULT_SERVICE, name) {
            Ok(v) => Ok(v),
            Err(VaultError::NotFound) => Ok(None),
            Err(VaultError::Unavailable) => Err(NO_VAULT_SERVE_MSG.to_string()),
            Err(VaultError::Backend(e)) => Err(format!("Could not read credential vault: {e}")),
        }
    }

    fn set_key(&self, name: &str, value: &str) -> Result<(), String> {
        match self.0.put(VAULT_SERVICE, name, value) {
            Ok(()) => Ok(()),
            Err(VaultError::Unavailable) => Err(NO_VAULT_SERVE_MSG.to_string()),
            Err(VaultError::Backend(e)) => Err(format!(
                "Could not save key in credential vault: {e}. Unlock the vault, or run `eva serve --no-key` to start without a key."
            )),
            Err(VaultError::NotFound) => Err(
                "Could not save key in credential vault. Run `eva serve --no-key` to start without a key."
                    .to_string(),
            ),
        }
    }
}

impl ServeKeyStore for CliVault {
    fn get_key(&self, name: &str) -> Result<Option<String>, String> {
        VaultKeyStore(self).get_key(name)
    }

    fn set_key(&self, name: &str, value: &str) -> Result<(), String> {
        VaultKeyStore(self).set_key(name, value)
    }
}

const DEFAULT_RAM_GIB: f64 = 16.0;

#[derive(Args)]
#[command(subcommand_precedence_over_arg = true)]
pub(crate) struct ServeArgs {
    /// Catalog model id to serve (defaults to the best downloaded model).
    pub(crate) model: Option<String>,

    /// Loopback port to listen on (127.0.0.1 only).
    #[arg(long, default_value_t = DEFAULT_SERVE_PORT)]
    pub(crate) port: u16,

    /// Context window in tokens (defaults to catalog entry, capped to fit this computer).
    #[arg(long)]
    pub(crate) context: Option<u64>,

    /// Print the full llama-server command line without starting anything.
    #[arg(long)]
    pub(crate) dry_run: bool,

    /// Start the model server open with no API key (not recommended on shared computers).
    #[arg(long = "no-key")]
    pub(crate) no_key: bool,

    #[command(subcommand)]
    pub(crate) action: Option<ServeAction>,
}

#[derive(Subcommand)]
pub(crate) enum ServeAction {
    /// Show whether the managed local model server is running.
    Status,

    /// Print the end of the managed local model server log.
    Logs {
        /// Number of trailing lines to show.
        #[arg(long, default_value_t = DEFAULT_LOG_TAIL_LINES)]
        lines: usize,
    },

    /// Stop the managed local model server started by `eva serve`.
    Stop,

    /// Show or copy the API key for the managed local model server.
    Key {
        /// Copy the key to the clipboard instead of printing it.
        #[arg(long)]
        copy: bool,
    },

    /// Prepare or enable home-network (LAN) access for Eva with a bearer sign-in token.
    Lan {
        /// Port to listen on (defaults to the port in eva.toml or 4310).
        #[arg(long)]
        port: Option<u16>,

        /// Write `[server].bind = "0.0.0.0:<port>"` to eva.toml (default is dry-run preview).
        #[arg(long)]
        apply: bool,

        /// Generate a bearer token in `<EVA_HOME>/secrets.env` (0600) when none is configured.
        #[arg(long)]
        generate_token: bool,

        /// Print the bearer token in the output (omitted by default).
        #[arg(long)]
        show_token: bool,
    },
}

#[derive(Serialize)]
struct ServeStartJson {
    #[serde(flatten)]
    outcome: ServeStartOutcome,
    next_steps: Vec<String>,
}

#[derive(Serialize)]
struct ServeErrorJson {
    error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    log_path: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    log_tail: Vec<String>,
}

#[derive(Serialize)]
struct ServeKeyJson {
    key: String,
    note: &'static str,
}

#[derive(Serialize)]
struct ServeKeyCopiedJson {
    copied: bool,
    tool: String,
    note: &'static str,
}

#[derive(Serialize)]
struct ServeLanJson {
    applied: bool,
    config_path: String,
    current_bind: String,
    proposed_bind: String,
    lan_ip: Option<String>,
    phone_url: String,
    token_configured: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    token_source: Option<String>,
    token_generated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    apply_command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart_hint: Option<String>,
}

pub(crate) fn run_serve(args: ServeArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let data_dir = eva_data_dir();
    let host = RealHost::new();

    match args.action {
        Some(ServeAction::Status) => run_status(&host, &data_dir, json, style),
        Some(ServeAction::Logs { lines }) => run_logs(&data_dir, lines, json),
        Some(ServeAction::Stop) => run_stop(&host, &data_dir, json, style),
        Some(ServeAction::Key { copy }) => {
            let clipboard = SystemClipboard::new(eva_setup::Platform::current());
            run_key(&data_dir, copy, &clipboard, json)
        }
        Some(ServeAction::Lan {
            port,
            apply,
            generate_token,
            show_token,
        }) => run_lan(&data_dir, port, apply, generate_token, show_token, json, style),
        None => run_start(&host, &data_dir, args, json, style),
    }
}

fn run_start(
    host: &RealHost,
    data_dir: &Path,
    args: ServeArgs,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    if args.port == 0 {
        return emit_error("Port must be between 1 and 65535.", json, 2);
    }
    if let Some(0) = args.context {
        return emit_error("Context must be greater than zero.", json, 2);
    }

    let catalog = match eva_catalog::load_catalog(None, EngineArgsPolicy::AcceptAll) {
        Ok(c) => c,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    let library = default_models_dir();
    let hardware = detect_hardware();

    let (cat_entry, model_path) = match args.model.as_deref() {
        Some(id) => match resolve_explicit_model(&catalog, id, &library) {
            Ok(pair) => pair,
            Err(msg) => return emit_error(&msg, json, 1),
        },
        None => match resolve_recommended_downloaded_model(&catalog, &library, &hardware) {
            Ok(pair) => pair,
            Err(msg) => return emit_error(&msg, json, 1),
        },
    };

    let context = args
        .context
        .unwrap_or_else(|| capped_context(&cat_entry, &hardware));
    let extra_args = match eva_catalog::llama_args(&cat_entry, &library) {
        Ok(args) => args,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let req = ServeStartRequest {
        model_id: cat_entry.id.clone(),
        model_path,
        context,
        port: args.port,
        extra_args,
        dry_run: args.dry_run,
        ready_timeout_secs: DEFAULT_READY_TIMEOUT_SECS,
        no_key: args.no_key,
    };

    if args.no_key && !json {
        out_line(NO_KEY_WARNING)?;
    }

    let vault = CliVault::open(data_dir);
    let mut progress = |elapsed: u64, timeout: u64| {
        if !json {
            let mut err = io::stderr().lock();
            let _ = writeln!(
                err,
                "Waiting for model server on http://127.0.0.1:{}... ({elapsed}s / {timeout}s)",
                req.port
            );
        }
    };

    match start_server_with_keys(host, data_dir, &req, Some(&vault), &mut progress) {
        Ok(outcome) => {
            let next_steps = serve_next_steps(data_dir, req.port, &req.model_id);
            if json {
                return print_json(&ServeStartJson {
                    outcome,
                    next_steps,
                });
            }
            match outcome {
                ServeStartOutcome::DryRun {
                    address,
                    model_id,
                    context,
                    command,
                    log_path,
                    ..
                } => {
                    out_line(&format!("Dry run (nothing started) for {model_id}:"))?;
                    out_line(&format!("  Address: {address}"))?;
                    out_line(&format!("  Context: {context} tokens"))?;
                    out_line(&format!("  Log:     {log_path}"))?;
                    out_line(&format!("  Command: {}", format_command(&command)))?;
                }
                ServeStartOutcome::Started { address, record } => {
                    out_line(&format!(
                        "{} Local model server is ready at {address}",
                        style.green("OK")
                    ))?;
                    out_line(&format!("  Model:   {}", record.model_id))?;
                    out_line(&format!("  Context: {} tokens", record.context))?;
                    out_line(&format!("  PID:     {}", record.pid))?;
                    out_line(&format!("  Log:     {}", record.log_path))?;
                    out_line("")?;
                    out_line("Next steps:")?;
                    out_line(&format!(
                        "  1. Chat (or `eva run` with the same flags): {}",
                        next_steps[0]
                    ))?;
                    out_line(&format!("  2. Add as a daemon lane: {}", next_steps[1]))?;
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(ServeError::PortInUse { port }) => {
            let detail = describe_port_occupant(data_dir, port);
            let msg = format!(
                "Port {port} on 127.0.0.1 is already in use by {detail}. Stop that program or pass --port <PORT>."
            );
            emit_error(&msg, json, 1)
        }
        Err(ServeError::ExitedEarly { log_path, log_tail }) => {
            let msg = format!(
                "The model server exited before becoming ready (log: {}).",
                log_path.display()
            );
            emit_log_error(&msg, &log_path, &log_tail, json)
        }
        Err(ServeError::TimedOut {
            timeout_secs,
            log_path,
            log_tail,
        }) => {
            let msg = format!(
                "The model server did not answer /health within {timeout_secs} seconds (log: {}).",
                log_path.display()
            );
            emit_log_error(&msg, &log_path, &log_tail, json)
        }
        Err(err) => emit_error(&err.to_string(), json, 1),
    }
}

fn run_status(
    host: &RealHost,
    data_dir: &Path,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let vault = CliVault::open(data_dir);
    let status = match server_status_with_keys(host, data_dir, Some(&vault)) {
        Ok(s) => s,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    if json {
        return print_json(&status);
    }

    if status.running {
        let state = if status.healthy {
            style.green("running (healthy)")
        } else {
            style.yellow("running (starting or unhealthy)")
        };
        out_line(&format!("Status:  {state}"))?;
        if let Some(addr) = &status.address {
            out_line(&format!("Address: {addr}"))?;
        }
        if let Some(model) = &status.model_id {
            out_line(&format!("Model:   {model}"))?;
        }
        if let Some(ctx) = status.context {
            out_line(&format!("Context: {ctx} tokens"))?;
        }
        if let Some(pid) = status.pid {
            out_line(&format!("PID:     {pid}"))?;
        }
        if let Some(started) = status.started_at {
            out_line(&format!("Since:   {}", format_unix_utc(started)))?;
        }
        if let Some(rss) = status.rss_bytes {
            out_line(&format!("Memory:  {}", format_bytes(rss)))?;
        }
        if let Some(log) = &status.log_path {
            out_line(&format!("Log:     {log}"))?;
        }
        out_line(&format!(
            "key required: {}",
            if status.key_required { "yes" } else { "no" }
        ))?;
        if let Some(port) = status.port {
            match any_lane_points_to_port(data_dir, port) {
                Ok(false) => {
                    let model = status.model_id.as_deref().unwrap_or("local-model");
                    out_line(&serve_status_hint(data_dir, port, model))?;
                }
                Ok(true) => {}
                Err(msg) => return emit_error(&msg, json, 1),
            }
        }
    } else if status.stale {
        out_line(&format!("Status:  {}", style.yellow("not running (stale record)")))?;
        if let Some(note) = &status.note {
            out_line(&format!("Note:    {note}"))?;
        }
    } else {
        out_line("Status:  not running")?;
    }

    Ok(ExitCode::SUCCESS)
}

fn run_logs(data_dir: &Path, lines: usize, json: bool) -> io::Result<ExitCode> {
    let tail = match read_log_tail(data_dir, lines) {
        Ok(t) => t,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&tail);
    }

    if !tail.exists {
        out_line(&format!("No server log found at {}.", tail.log_path))?;
        return Ok(ExitCode::SUCCESS);
    }

    if tail.lines.is_empty() {
        out_line(&format!("Server log {} is empty.", tail.log_path))?;
        return Ok(ExitCode::SUCCESS);
    }

    for line in &tail.lines {
        out_line(line)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn run_stop(
    host: &RealHost,
    data_dir: &Path,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let outcome = match stop_server(host, data_dir) {
        Ok(o) => o,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&outcome);
    }

    match outcome {
        StopOutcome::NotRunning => {
            out_line("No managed local model server is running.")?;
        }
        StopOutcome::Stopped { record } => {
            out_line(&format!(
                "{} Stopped local model server (PID {}, model {}).",
                style.green("OK"),
                record.pid,
                record.model_id
            ))?;
        }
        StopOutcome::StaleRemoved { record, reason } => {
            let why = match reason {
                StaleReason::ProcessGone => {
                    format!("process {} is no longer running", record.pid)
                }
                StaleReason::DifferentProcess => {
                    format!("process {} now belongs to another program", record.pid)
                }
            };
            out_line(&format!(
                "{} Removed stale server record without stopping any process ({why}).",
                style.yellow("NOTE")
            ))?;
        }
    }

    Ok(ExitCode::SUCCESS)
}

fn run_key(
    data_dir: &Path,
    copy: bool,
    clipboard: &dyn ClipboardTool,
    json: bool,
) -> io::Result<ExitCode> {
    let record = match read_record(data_dir) {
        Ok(r) => r,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    if let Some(rec) = &record {
        if !rec.key_required {
            return emit_error(
                "The managed local model server is running without a key.",
                json,
                1,
            );
        }
    }

    let vault_name = record
        .as_ref()
        .and_then(|r| r.vault_key.as_deref())
        .unwrap_or(SERVE_VAULT_KEY);
    let vault = CliVault::open(data_dir);
    let mut key = match vault.get_key(vault_name) {
        Ok(v) => v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        Err(_) => None,
    };
    if key.is_none() {
        if let Some(path) = record.as_ref().and_then(|r| r.key_file.as_deref()) {
            if let Ok(raw) = fs::read_to_string(path) {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    key = Some(trimmed.to_string());
                }
            }
        }
    }

    let Some(secret) = key else {
        return emit_error(
            "No key is stored for the local model server. Start it with `eva serve` first.",
            json,
            1,
        );
    };

    if copy {
        let tool = match clipboard.copy(&secret) {
            Ok(t) => t,
            Err(msg) => return emit_error(&msg, json, 1),
        };
        if json {
            return print_json(&ServeKeyCopiedJson {
                copied: true,
                tool,
                note: SERVE_KEY_USAGE_NOTE,
            });
        }
        out_line(&format!(
            "Copied the model server key to the clipboard (via {tool})."
        ))?;
        out_line(SERVE_KEY_USAGE_NOTE)?;
        return Ok(ExitCode::SUCCESS);
    }

    if json {
        return print_json(&ServeKeyJson {
            key: secret,
            note: SERVE_KEY_USAGE_NOTE,
        });
    }

    out_line(&secret)?;
    out_line(SERVE_KEY_USAGE_NOTE)?;
    Ok(ExitCode::SUCCESS)
}

/// What changing Eva's own listening address to the network would do, worked out without changing
/// anything. `eva serve lan` and `eva setup --server` share it, and share the one writer below.
pub(crate) struct LanBindPlan {
    pub(crate) config_path: PathBuf,
    /// What eva.toml says now (`127.0.0.1:<default port>` when it says nothing).
    pub(crate) current_bind: String,
    /// `0.0.0.0:<port>`.
    pub(crate) proposed_bind: String,
    pub(crate) port: u16,
    doc: toml_edit::DocumentMut,
}

/// What [`write_lan_bind`] did.
pub(crate) struct LanBindApplied {
    pub(crate) config_path: PathBuf,
    pub(crate) current_bind: String,
    pub(crate) proposed_bind: String,
    /// Where the sign-in token comes from: the environment, `secrets.env` or the vault.
    pub(crate) token_source: String,
    pub(crate) token_generated: bool,
    token: String,
}

/// Read `eva.toml` and work out the network bind: the port asked for, else the port already
/// there, else the default one. Changes nothing.
pub(crate) fn plan_lan_bind(
    data_dir: &Path,
    port_override: Option<u16>,
) -> Result<LanBindPlan, String> {
    let config_path = data_dir.join(CONFIG_FILE_NAME);
    crate::doctor_repair::refuse_unusable_settings(&config_path)?;
    let doc = if config_path.exists() {
        let raw = fs::read_to_string(&config_path).map_err(|err| {
            format!(
                "Could not read settings file '{}': {err}",
                config_path.display()
            )
        })?;
        raw.parse::<toml_edit::DocumentMut>().map_err(|err| {
            crate::settings_cmd::format_toml_edit_parse_error(&config_path, &raw, &err)
        })?
    } else {
        toml_edit::DocumentMut::new()
    };

    let current_bind = doc
        .get("server")
        .and_then(|s| s.get("bind"))
        .and_then(|b| b.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("127.0.0.1:{DEFAULT_BIND_PORT}"));

    let port = port_override
        .or_else(|| parse_bind_port(&current_bind))
        .unwrap_or(DEFAULT_BIND_PORT);
    Ok(LanBindPlan {
        config_path,
        current_bind,
        proposed_bind: format!("0.0.0.0:{port}"),
        port,
        doc,
    })
}

/// The one place that makes Eva listen on the network: write `[server].bind = "0.0.0.0:<port>"`
/// to `eva.toml`, keeping everything else in the file and, on Unix, the file's permissions (a
/// file that was private to its owner stays private). Refuses without a sign-in token unless
/// `generate_token` is set, and changes nothing then.
pub(crate) fn write_lan_bind(
    data_dir: &Path,
    plan: LanBindPlan,
    generate_token: bool,
) -> Result<LanBindApplied, String> {
    let LanBindPlan {
        config_path,
        current_bind,
        proposed_bind,
        port: _,
        mut doc,
    } = plan;

    let (token, token_source, token_generated) = match find_bearer_token(data_dir) {
        Some((value, source)) => (value, source.to_string(), false),
        None if generate_token => (
            generate_bearer_token_in_secrets_env(data_dir)?,
            TOKEN_FILE_NAME.to_string(),
            true,
        ),
        None => {
            return Err(
                "Refusing to bind to the home network without a bearer sign-in token. Re-run with `--apply --generate-token` or set EVA_API_BEARER_TOKEN first."
                    .to_string(),
            );
        }
    };

    if !doc.get("server").map(|i| i.is_table()).unwrap_or(false) {
        doc["server"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    doc["server"]["bind"] = toml_edit::value(&proposed_bind);

    // The new file is made beside the old one and moved over it, so it would get the default
    // permissions. Put back the ones the file had.
    let previous_permissions = fs::metadata(&config_path).ok().map(|m| m.permissions());
    crate::lanes_cmd::write_file_atomic(&config_path, &doc.to_string())?;
    #[cfg(unix)]
    if let Some(permissions) = previous_permissions {
        fs::set_permissions(&config_path, permissions).map_err(|err| {
            format!(
                "Wrote '{}' but could not put back its permissions: {err}",
                config_path.display()
            )
        })?;
    }
    #[cfg(not(unix))]
    let _ = previous_permissions;

    Ok(LanBindApplied {
        config_path,
        current_bind,
        proposed_bind,
        token_source,
        token_generated,
        token,
    })
}

/// Make Eva listen on the network: [`plan_lan_bind`], then [`write_lan_bind`].
pub(crate) fn apply_lan_bind(
    data_dir: &Path,
    port_override: Option<u16>,
    generate_token: bool,
) -> Result<LanBindApplied, String> {
    write_lan_bind(
        data_dir,
        plan_lan_bind(data_dir, port_override)?,
        generate_token,
    )
}

fn run_lan(
    data_dir: &Path,
    port_override: Option<u16>,
    apply: bool,
    generate_token: bool,
    show_token: bool,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let plan = match plan_lan_bind(data_dir, port_override) {
        Ok(plan) => plan,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let port = plan.port;

    let lan_ip = match detect_lan_ipv4() {
        Ok(ip) => ip,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let phone_url = match &lan_ip {
        Some(ip) => format!("http://{ip}:{port}"),
        None => format!("http://<this-computer-ip>:{port}"),
    };

    if !apply {
        let existing_token = find_bearer_token(data_dir);
        let token_value = existing_token.as_ref().map(|(v, _)| v.clone());
        let token_source = existing_token.as_ref().map(|(_, s)| (*s).to_string());
        let LanBindPlan {
            config_path,
            current_bind,
            proposed_bind,
            ..
        } = plan;
        let apply_cmd = if token_value.is_some() {
            format!("eva serve lan --port {port} --apply")
        } else {
            format!("eva serve lan --port {port} --apply --generate-token")
        };
        let shown_token = if show_token {
            token_value.clone()
        } else {
            None
        };
        if json {
            return print_json(&ServeLanJson {
                applied: false,
                config_path: config_path.display().to_string(),
                current_bind,
                proposed_bind,
                lan_ip,
                phone_url,
                token_configured: token_value.is_some(),
                token_source,
                token_generated: false,
                token: shown_token,
                apply_command: Some(apply_cmd),
                restart_hint: None,
            });
        }

        out_line("Dry run: no files were changed.")?;
        out_line(&format!("Current bind:  {current_bind}"))?;
        out_line(&format!("Proposed bind: {proposed_bind}"))?;
        out_line(&format!("Phone URL:     {phone_url}"))?;
        match &token_source {
            Some(src) => out_line(&format!("Sign-in token: configured ({src})"))?,
            None => out_line("Sign-in token: not configured (required before LAN bind)")?,
        }
        if let Some(secret) = shown_token {
            out_line(&format!("Bearer token:  {secret}"))?;
        }
        out_line(&format!("To apply:      {apply_cmd}"))?;
        return Ok(ExitCode::SUCCESS);
    }

    let LanBindApplied {
        config_path,
        current_bind,
        proposed_bind,
        token_source,
        token_generated,
        token,
    } = match write_lan_bind(data_dir, plan, generate_token) {
        Ok(applied) => applied,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let restart_hint =
        "Restart Eva for the new home-network bind to take effect (for example, restart `eva-d`)."
            .to_string();
    let shown_token = if show_token { Some(token) } else { None };

    if json {
        return print_json(&ServeLanJson {
            applied: true,
            config_path: config_path.display().to_string(),
            current_bind,
            proposed_bind,
            lan_ip,
            phone_url,
            token_configured: true,
            token_source: Some(token_source),
            token_generated,
            token: shown_token,
            apply_command: None,
            restart_hint: Some(restart_hint),
        });
    }

    out_line(&style.green(&format!(
        "Updated [server].bind to {proposed_bind} in {}.",
        config_path.display()
    )))?;
    if token_generated {
        out_line(&format!(
            "Generated a new bearer sign-in token in {} (mode 0600).",
            data_dir.join(TOKEN_FILE_NAME).display()
        ))?;
    } else {
        out_line(&format!("Sign-in token: configured ({token_source})"))?;
    }
    out_line(&format!("Phone URL:     {phone_url}"))?;
    if let Some(secret) = shown_token {
        out_line(&format!("Bearer token:  {secret}"))?;
    } else {
        out_line("Bearer token:  hidden (pass --show-token to display it)")?;
    }
    out_line(&restart_hint)?;
    Ok(ExitCode::SUCCESS)
}

fn parse_bind_port(bind: &str) -> Option<u16> {
    let (_, port_str) = bind.rsplit_once(':')?;
    port_str.trim().parse::<u16>().ok()
}

/// This computer's home-network address (shared with `eva phone` and the daemon; honours
/// `EVA_TEST_LAN_IP`).
fn detect_lan_ipv4() -> Result<Option<String>, String> {
    eva_pair::detect_lan_ipv4()
}

fn find_bearer_token(data_dir: &Path) -> Option<(String, &'static str)> {
    if let Ok(val) = env::var(TOKEN_ENV_KEY) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some((trimmed.to_string(), "environment"));
        }
    }

    let secrets_path = data_dir.join(TOKEN_FILE_NAME);
    if let Ok(content) = fs::read_to_string(&secrets_path) {
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                if k.trim() == TOKEN_ENV_KEY {
                    let val = v.trim().trim_matches('"').trim_matches('\'');
                    if !val.is_empty() {
                        return Some((val.to_string(), TOKEN_FILE_NAME));
                    }
                }
            }
        }
    }

    let vault = CliVault::open(data_dir);
    for key_name in [TOKEN_ENV_KEY, "eva-api-bearer-token"] {
        if let Ok(Some(val)) = vault.get(VAULT_SERVICE, key_name) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some((trimmed.to_string(), "vault"));
            }
        }
    }

    None
}

fn generate_bearer_token_in_secrets_env(data_dir: &Path) -> Result<String, String> {
    let host = SetupRealHost;
    let mut bytes = [0u8; 32];
    host.random_bytes(&mut bytes)?;
    let mut token = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut token, "{b:02x}");
    }

    let secrets_path = data_dir.join(TOKEN_FILE_NAME);
    let mut kept_lines: Vec<String> = Vec::new();
    if let Ok(existing) = fs::read_to_string(&secrets_path) {
        for line in existing.lines() {
            let is_token_line = line
                .trim()
                .split_once('=')
                .map(|(k, _)| k.trim() == TOKEN_ENV_KEY)
                .unwrap_or(false);
            if !is_token_line {
                kept_lines.push(line.to_string());
            }
        }
    }
    kept_lines.push(format!("{TOKEN_ENV_KEY}={token}"));
    let body = format!("{}\n", kept_lines.join("\n"));

    host.write_file(&secrets_path, &body, true).map_err(|err| {
        format!(
            "Could not write bearer token to '{}': {err}",
            secrets_path.display()
        )
    })?;

    Ok(token)
}

/// Return the recorded managed server and its API key when Eva started it with a key.
pub(crate) fn managed_server_record_and_key(data_dir: &Path) -> Option<(ServeRecord, String)> {
    let record = read_record(data_dir).ok()??;
    if !record.key_required {
        return None;
    }
    let vault_name = record.vault_key.as_deref().unwrap_or(SERVE_VAULT_KEY);
    let vault = CliVault::open(data_dir);
    if let Ok(Some(val)) = vault.get_key(vault_name) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Some((record, trimmed.to_string()));
        }
    }
    if let Some(path) = record.key_file.as_deref() {
        if let Ok(raw) = fs::read_to_string(path) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some((record, trimmed.to_string()));
            }
        }
    }
    None
}

/// Return the API key for Eva's own managed server when `url` points at its port.
pub(crate) fn managed_server_key_for_url(data_dir: &Path, url: &str) -> Option<String> {
    let (record, key) = managed_server_record_and_key(data_dir)?;
    if url_points_to_local_port(url, record.port) {
        Some(key)
    } else {
        None
    }
}

/// Return the vault account name (`serve:local`) for Eva's own managed server when `url` points
/// at its port and the server requires a key.
pub(crate) fn managed_server_vault_account_for_url(data_dir: &Path, url: &str) -> Option<String> {
    let record = read_record(data_dir).ok()??;
    if !record.key_required || !url_points_to_local_port(url, record.port) {
        return None;
    }
    Some(
        record
            .vault_key
            .unwrap_or_else(|| SERVE_VAULT_KEY.to_string()),
    )
}

/// Re-probe Eva's own managed server in a `ScanResult` using its stored key so `eva endpoints`,
/// `eva setup`, `eva chat`, and `eva run` see its models without the user typing a key.
/// Endpoints Eva did not start are left untouched.
pub(crate) fn enrich_scan_with_managed_server(
    data_dir: &Path,
    result: &mut eva_endpoints::ScanResult,
) {
    let Some((record, key)) = managed_server_record_and_key(data_dir) else {
        return;
    };
    for ep in &mut result.endpoints {
        let matches_port = ep.port == Some(record.port)
            || url_points_to_local_port(&ep.base, record.port);
        if matches_port && (ep.auth == AuthState::Required || ep.models.is_empty()) {
            let addr = format!("http://127.0.0.1:{}", record.port);
            if let Ok(mut probed) = eva_endpoints::probe(&addr, &key) {
                probed.port = Some(record.port);
                *ep = probed;
            }
        }
    }
}

fn emit_log_error(
    message: &str,
    log_path: &Path,
    log_tail: &[String],
    json: bool,
) -> io::Result<ExitCode> {
    if json {
        let payload = ServeErrorJson {
            error: message.to_string(),
            log_path: Some(log_path.display().to_string()),
            log_tail: log_tail.to_vec(),
        };
        let _ = print_json(&payload)?;
        return Ok(ExitCode::from(1));
    }
    let mut err = io::stderr().lock();
    let _ = writeln!(err, "Error: {message}");
    if !log_tail.is_empty() {
        let _ = writeln!(err, "Last lines of {}:", log_path.display());
        for line in log_tail {
            let _ = writeln!(err, "  {line}");
        }
    }
    Ok(ExitCode::from(1))
}

fn describe_port_occupant(data_dir: &Path, port: u16) -> String {
    let addr = format!("http://127.0.0.1:{port}");
    let key = managed_server_key_for_url(data_dir, &addr).unwrap_or_default();
    match eva_endpoints::probe(&addr, &key) {
        Ok(ep) => {
            if ep.models.is_empty() {
                format!("{} (seen by `eva endpoints`)", ep.label)
            } else {
                let names: Vec<&str> = ep
                    .models
                    .iter()
                    .take(3)
                    .map(|m| m.id.as_str())
                    .collect();
                format!(
                    "{} serving {} (seen by `eva endpoints`)",
                    ep.label,
                    names.join(", ")
                )
            }
        }
        Err(_) => "another program (not recognized by `eva endpoints`)".to_string(),
    }
}

fn resolve_explicit_model(
    catalog: &eva_catalog::Catalog,
    id: &str,
    library: &Path,
) -> Result<(CatalogEntry, PathBuf), String> {
    let entry = eva_catalog::entry(catalog, id).map_err(|_| {
        format!("Unknown model `{id}`. Run `eva models` to list available catalog IDs.")
    })?;
    let status = eva_catalog::installed(&entry, library).map_err(|e| e.to_string())?;
    if !status.installed {
        return Err(format!(
            "Model `{id}` is not downloaded yet. Run `eva models get {id}` first."
        ));
    }
    Ok((entry, PathBuf::from(status.model)))
}

fn resolve_recommended_downloaded_model(
    catalog: &eva_catalog::Catalog,
    library: &Path,
    hardware: &Hardware,
) -> Result<(CatalogEntry, PathBuf), String> {
    let mut downloaded: Vec<(CatalogEntry, PathBuf)> = Vec::new();
    for entry in &catalog.entries {
        if !entry.engine.eq_ignore_ascii_case("llama.cpp") { continue; }
        if let Ok(status) = eva_catalog::installed(entry, library) {
            if status.installed {
                downloaded.push((entry.clone(), PathBuf::from(status.model)));
            }
        }
    }

    if downloaded.is_empty() {
        let all_rec: Vec<eva_recommend::CatalogEntry> = catalog
            .entries
            .iter()
            .map(CatalogEntry::to_recommend_entry)
            .collect();
        let rec = eva_recommend::recommend(hardware, &all_rec, Some(&["llama.cpp"]));
        if let Some(pick) = rec.pick {
            return Err(format!(
                "No models are downloaded yet. Run `eva models get {}` (or `eva models` to list options).",
                pick.entry.id
            ));
        }
        return Err(
            "No models are downloaded yet. Run `eva models` to list options and `eva models get <id>` to download one."
                .to_string(),
        );
    }
    if downloaded.len() == 1 {
        return Ok(downloaded.into_iter().next().expect("checked len == 1"));
    }

    let rec_entries: Vec<eva_recommend::CatalogEntry> = downloaded
        .iter()
        .map(|(e, _)| e.to_recommend_entry())
        .collect();
    let rec = eva_recommend::recommend(hardware, &rec_entries, None);
    if let Some(pick) = rec.pick {
        if let Some(pos) = downloaded.iter().position(|(e, _)| e.id == pick.entry.id) {
            return Ok(downloaded.swap_remove(pos));
        }
    }
    // Fallback if nothing cleanly fits the hardware budget: serve the first downloaded entry.
    Ok(downloaded
        .into_iter()
        .next()
        .expect("non-empty downloaded list"))
}

fn detect_hardware() -> Hardware {
    let detected = eva_hardware::hardware_info(true);
    let backend = match detected.backend {
        HardwareBackend::Cuda => Backend::Cuda,
        HardwareBackend::Vulkan => Backend::Vulkan,
        HardwareBackend::Metal => Backend::Metal,
        HardwareBackend::Cpu => Backend::Cpu,
    };
    let ram_gib = if detected.ram_gib > 0.0 {
        detected.ram_gib
    } else {
        DEFAULT_RAM_GIB
    };
    let memory_gib = if backend == Backend::Cpu {
        None
    } else {
        detected.memory_gib
    };
    let free_gib = if backend == Backend::Cpu {
        None
    } else {
        detected.free_gib
    };
    let working_set_gib = if backend == Backend::Metal {
        detected.working_set_gib
    } else {
        None
    };
    let gpu_vendor = if detected.gpu_vendor == HardwareGpuVendor::None {
        None
    } else {
        Some(detected.gpu_vendor.as_str().to_string())
    };
    Hardware {
        backend,
        ram_gib,
        memory_gib,
        free_gib,
        working_set_gib,
        gpu_vendor,
        unknown: detected.unknown,
        notes: detected.notes,
    }
}

/// Cap the catalog entry's default context window to what fits the computer's recommended
/// memory budget, preserving the catalog default when it already fits.
pub(crate) fn capped_context(cat_entry: &CatalogEntry, hardware: &Hardware) -> u64 {
    let default_ctx = cat_entry.settings.context;
    let rec_entry = cat_entry.to_recommend_entry();
    let room = eva_recommend::budget(hardware);
    let sizing_be = eva_recommend::sizing_backend(hardware);

    match rec_entry.memory_model {
        MemoryModel::Formula {
            kv_kib_per_token,
            kv_fixed_gib,
            compute_gib,
            compute_gib_metal,
            token_overhead_bytes,
        } => {
            let weights_gib = rec_entry.resident_bytes as f64 / GIB;
            let base_compute = if sizing_be == Backend::Metal {
                compute_gib_metal
            } else {
                compute_gib
            };
            let extras_gib: f64 = rec_entry.extras.iter().map(|x| x.gib).sum::<f64>()
                + (rec_entry.lora_bytes as f64) / GIB;
            let fixed_gib = weights_gib + kv_fixed_gib + base_compute + extras_gib;
            let per_token_gib = ((kv_kib_per_token as f64) * 1024.0 * rec_entry.kv.factor()
                + (token_overhead_bytes as f64))
                / GIB;

            if per_token_gib <= 0.0 {
                return default_ctx;
            }
            if room.usable_gib <= fixed_gib {
                return default_ctx.min(4096);
            }
            let max_tokens = ((room.usable_gib - fixed_gib) / per_token_gib).floor() as u64;
            if max_tokens >= default_ctx {
                return default_ctx;
            }
            let rounded = if max_tokens >= 1024 {
                (max_tokens / 1024) * 1024
            } else {
                max_tokens.max(512)
            };
            default_ctx.min(rounded)
        }
        MemoryModel::Measured { .. } | MemoryModel::Tier => default_ctx,
    }
}

fn format_unix_utc(secs: u64) -> String {
    match DateTime::from_timestamp(secs as i64, 0) {
        Some(dt) => dt.format("%Y-%m-%d %H:%M:%S UTC").to_string(),
        None => format!("{secs}s"),
    }
}

fn format_command(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            if !arg.is_empty()
                && arg
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | ':' | '=' | '+'))
            {
                arg.clone()
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn free_local_lane_name(data_dir: &Path) -> String {
    let config_path = data_dir.join(CONFIG_FILE_NAME);
    let existing = crate::lanes_cmd::read_lanes(&config_path).unwrap_or_default();
    let taken = |candidate: &str| existing.iter().any(|lane| lane.name == candidate);
    if !taken("local") {
        return "local".to_string();
    }
    for n in 2u32.. {
        let candidate = format!("local-{n}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

fn serve_next_steps(data_dir: &Path, port: u16, model_id: &str) -> Vec<String> {
    let address = format!("http://127.0.0.1:{port}");
    let lane = free_local_lane_name(data_dir);
    vec![
        format!("eva chat --provider local --server {address}"),
        format!("eva lanes add {lane} --url {address}/v1 --model {model_id}"),
    ]
}

fn serve_status_hint(data_dir: &Path, port: u16, model_id: &str) -> String {
    let steps = serve_next_steps(data_dir, port, model_id);
    format!(
        "Hint:    nothing points at this server yet; run `{}` or `{}`",
        steps[0], steps[1]
    )
}

fn url_points_to_local_port(raw: &str, port: u16) -> bool {
    let trimmed = raw.trim().trim_end_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    for host in ["127.0.0.1", "localhost", "[::1]"] {
        let prefix = format!("http://{host}:{port}");
        if lower == prefix || lower.starts_with(&format!("{prefix}/")) {
            return true;
        }
    }
    false
}

fn any_lane_points_to_port(data_dir: &Path, port: u16) -> Result<bool, String> {
    let config_path = data_dir.join(eva_setup::CONFIG_FILE_NAME);
    let lanes = crate::lanes_cmd::read_lanes(&config_path)?;
    Ok(lanes
        .iter()
        .any(|lane| lane.enabled && url_points_to_local_port(&lane.target, port)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "eva-serve-cmd-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn plant_fake_files(entry: &CatalogEntry, library: &Path) {
        let dest = eva_catalog::destination(entry, library).expect("destination folder");
        fs::create_dir_all(&dest).expect("create model folder");
        for file in &entry.files {
            let target = dest.join(&file.name);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).expect("create parent");
            }
            let f = fs::File::create(&target).expect("create dummy file");
            // On Windows a file is only sparse once it is marked so; without the mark,
            // setting the length reserves every byte and a small disk fills up.
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let _ = std::process::Command::new("fsutil")
                    .args(["sparse", "setflag"])
                    .arg(&target)
                    .creation_flags(CREATE_NO_WINDOW)
                    .output();
            }
            f.set_len(file.bytes).expect("set sparse file length");
        }
    }

    fn standin_mac() -> Hardware {
        Hardware {
            backend: Backend::Metal,
            ram_gib: 96.0,
            memory_gib: Some(96.0),
            free_gib: Some(72.0),
            working_set_gib: Some(72.0),
            gpu_vendor: Some("apple".to_string()),
            unknown: vec![],
            notes: vec![],
        }
    }

    fn standin_linux_cuda() -> Hardware {
        Hardware {
            backend: Backend::Cuda,
            ram_gib: 32.0,
            memory_gib: Some(16.0),
            free_gib: Some(15.0),
            working_set_gib: None,
            gpu_vendor: Some("nvidia".to_string()),
            unknown: vec![],
            notes: vec![],
        }
    }

    fn unique_entry(catalog: &eva_catalog::Catalog) -> CatalogEntry {
        // Pick an entry whose destination + file list is not shared with any other catalog entry.
        catalog
            .entries
            .iter()
            .filter(|e| {
                catalog
                    .entries
                    .iter()
                    .filter(|other| other.repo == e.repo && other.files == e.files)
                    .count()
                    == 1
            })
            .min_by_key(|e| e.download_bytes)
            .expect("catalog has an entry with unique files")
            .clone()
    }

    #[test]
    fn single_downloaded_model_is_served_on_both_standin_mac_and_linux() {
        let catalog = eva_catalog::load_catalog(None, EngineArgsPolicy::AcceptAll)
            .expect("load built-in catalog");
        let entry = unique_entry(&catalog);
        let tmp = TempDir::new("single-model");
        plant_fake_files(&entry, &tmp.0);

        let (mac_pick, _) =
            resolve_recommended_downloaded_model(&catalog, &tmp.0, &standin_mac())
                .expect("stand-in Mac resolves single model");
        let (linux_pick, _) =
            resolve_recommended_downloaded_model(&catalog, &tmp.0, &standin_linux_cuda())
                .expect("stand-in Linux resolves single model");

        assert_eq!(mac_pick.id, entry.id);
        assert_eq!(linux_pick.id, entry.id);
    }

    #[test]
    fn two_downloaded_models_let_recommendation_choose() {
        let catalog = eva_catalog::load_catalog(None, EngineArgsPolicy::AcceptAll)
            .expect("load built-in catalog");
        // Pick two unique-file entries: one targeting Metal and one targeting CUDA/Vulkan/CPU.
        let metal_only = catalog
            .entries
            .iter()
            .filter(|e| {
                e.backends == vec![Backend::Metal]
                    && catalog
                        .entries
                        .iter()
                        .filter(|o| o.repo == e.repo && o.files == e.files)
                        .count()
                        == 1
            })
            .min_by_key(|e| e.download_bytes)
            .expect("catalog has a metal-only unique-file entry");
        let cuda_entry = catalog
            .entries
            .iter()
            .filter(|e| {
                e.backends.contains(&Backend::Cuda)
                    && !e.backends.contains(&Backend::Metal)
                    && catalog
                        .entries
                        .iter()
                        .filter(|o| o.repo == e.repo && o.files == e.files)
                        .count()
                        == 1
            })
            .min_by_key(|e| e.download_bytes)
            .expect("catalog has a cuda unique-file entry");

        let tmp = TempDir::new("two-models");
        plant_fake_files(metal_only, &tmp.0);
        plant_fake_files(cuda_entry, &tmp.0);

        let (mac_pick, _) =
            resolve_recommended_downloaded_model(&catalog, &tmp.0, &standin_mac())
                .expect("stand-in Mac picks between two models");
        let (linux_pick, _) =
            resolve_recommended_downloaded_model(&catalog, &tmp.0, &standin_linux_cuda())
                .expect("stand-in Linux picks between two models");

        assert_eq!(mac_pick.id, metal_only.id);
        assert_eq!(linux_pick.id, cuda_entry.id);
    }

    #[test]
    fn next_steps_use_real_port_and_parse_with_cli() {
        let tmp = TempDir::new("next-steps");
        let default_steps = serve_next_steps(&tmp.0, DEFAULT_SERVE_PORT, "demo-model");
        assert_eq!(default_steps.len(), 2);
        assert_eq!(
            default_steps[0],
            format!("eva chat --provider local --server http://127.0.0.1:{DEFAULT_SERVE_PORT}")
        );
        assert_eq!(
            default_steps[1],
            format!(
                "eva lanes add local --url http://127.0.0.1:{DEFAULT_SERVE_PORT}/v1 --model demo-model"
            )
        );

        let custom_steps = serve_next_steps(&tmp.0, 19876, "gpu-12-qwen3.5-9b-q6");
        assert_eq!(custom_steps.len(), 2);
        assert_eq!(
            custom_steps[0],
            "eva chat --provider local --server http://127.0.0.1:19876"
        );
        assert_eq!(
            custom_steps[1],
            "eva lanes add local --url http://127.0.0.1:19876/v1 --model gpu-12-qwen3.5-9b-q6"
        );

        // When `local` already exists (for example, disabled by `eva setup`), pick a free name.
        fs::write(
            tmp.0.join(CONFIG_FILE_NAME),
            "[[lanes]]\nid = \"local\"\nkind = \"openai\"\nenabled = false\nbase_url = \"http://127.0.0.1:11434/v1\"\nmodel = \"\"\n",
        )
        .unwrap();
        let taken_steps = serve_next_steps(&tmp.0, 19876, "gpu-12-qwen3.5-9b-q6");
        assert_eq!(
            taken_steps[1],
            "eva lanes add local-2 --url http://127.0.0.1:19876/v1 --model gpu-12-qwen3.5-9b-q6"
        );
        fs::write(
            tmp.0.join(CONFIG_FILE_NAME),
            "[[lanes]]\nid = \"local\"\nkind = \"openai\"\nenabled = false\nbase_url = \"http://127.0.0.1:11434/v1\"\nmodel = \"\"\n\n[[lanes]]\nid = \"local-2\"\nkind = \"openai\"\nenabled = true\nbase_url = \"http://127.0.0.1:8080/v1\"\nmodel = \"other\"\n",
        )
        .unwrap();
        assert_eq!(free_local_lane_name(&tmp.0), "local-3");

        for cmd in default_steps.iter().chain(custom_steps.iter()).chain(taken_steps.iter()) {
            let argv: Vec<&str> = cmd.split_whitespace().collect();
            crate::Cli::try_parse_from(&argv)
                .unwrap_or_else(|e| panic!("printed command `{cmd}` failed to parse: {e}"));
        }

        let hint = serve_status_hint(&tmp.0, 19876, "gpu-12-qwen3.5-9b-q6");
        assert!(!hint.contains('\n'), "status hint must be one line: {hint}");
        assert!(hint.contains(&custom_steps[0]), "hint: {hint}");
        assert!(hint.contains("eva lanes add local-3 "), "hint: {hint}");
    }

    #[test]
    fn lane_pointer_detection_matches_local_port() {
        let tmp = TempDir::new("lane-pointer");
        assert!(!any_lane_points_to_port(&tmp.0, 10532).unwrap());

        let cfg = tmp.0.join(eva_setup::CONFIG_FILE_NAME);
        fs::write(
            &cfg,
            "[[lanes]]\nid = \"local\"\nkind = \"openai\"\nenabled = true\nbase_url = \"http://127.0.0.1:10532/v1\"\nmodel = \"demo\"\n",
        )
        .expect("write eva.toml");
        assert!(any_lane_points_to_port(&tmp.0, 10532).unwrap());
        assert!(!any_lane_points_to_port(&tmp.0, 19876).unwrap());
    }

    #[test]
    fn serve_without_credential_vault_names_no_key() {
        let tmp = TempDir::new("no-vault");
        let bin_dir = tmp.0.join("runtime").join(eva_engines::LLAMA_TARGET);
        fs::create_dir_all(&bin_dir).unwrap();
        let bin_name = if cfg!(windows) {
            eva_engines::LLAMA_SERVER_EXE
        } else {
            eva_engines::LLAMA_SERVER_EXE.strip_suffix(".exe").unwrap_or(eva_engines::LLAMA_SERVER_EXE)
        };
        let bin = bin_dir.join(bin_name);
        fs::write(&bin, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let req = ServeStartRequest {
            model_id: "demo-model".to_string(),
            model_path: tmp.0.join("demo.gguf"),
            context: 4096,
            port,
            extra_args: Vec::new(),
            dry_run: false,
            ready_timeout_secs: 5,
            no_key: false,
        };
        let host = RealHost::new();
        let err = start_server_with_keys(
            &host,
            &tmp.0,
            &req,
            Some(&VaultKeyStore(&eva_plugins::UnavailableVault)),
            &mut |_, _| {},
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("no usable credential vault") && err.contains("--no-key"),
            "expected vault error to name --no-key, got: {err}"
        );

        struct LockedVault;
        impl Vault for LockedVault {
            fn put(&self, _: &str, _: &str, _: &str) -> Result<(), VaultError> {
                Err(VaultError::Backend("locked: secret service locked".to_string()))
            }
            fn get(&self, _: &str, _: &str) -> Result<Option<String>, VaultError> {
                Err(VaultError::Backend("locked: secret service locked".to_string()))
            }
            fn delete(&self, _: &str, _: &str) -> Result<(), VaultError> {
                Err(VaultError::Backend("locked: secret service locked".to_string()))
            }
            fn has(&self, _: &str, _: &str) -> Result<bool, VaultError> {
                Err(VaultError::Backend("locked: secret service locked".to_string()))
            }
        }
        let locked_err = VaultKeyStore(&LockedVault)
            .set_key(SERVE_VAULT_KEY, "abc")
            .unwrap_err();
        assert!(
            locked_err.contains("--no-key"),
            "expected backend vault error to name --no-key, got: {locked_err}"
        );
    }

    #[test]
    fn default_serve_port_is_in_endpoint_sweep_ports() {
        assert!(
            eva_endpoints::SWEEP_PORTS.contains(&DEFAULT_SERVE_PORT),
            "DEFAULT_SERVE_PORT ({DEFAULT_SERVE_PORT}) must be in eva_endpoints::SWEEP_PORTS"
        );
    }

    #[test]
    fn lan_bind_writer_changes_one_line_keeps_the_file_private_and_needs_a_token() {
        let dir = TempDir::new("lan-bind");
        let data_dir = dir.0.clone();
        let config_path = data_dir.join(CONFIG_FILE_NAME);
        let before = "# my settings\n[server]\nbind = \"127.0.0.1:4310\"\n\n[notes]\n# a note of my own\nkeep_me = \"unchanged\"\n";
        fs::write(&config_path, before).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&config_path, fs::Permissions::from_mode(0o600)).unwrap();
        }

        // Working it out changes nothing: the port already in the file, or the one asked for.
        let plan = plan_lan_bind(&data_dir, None).unwrap();
        assert_eq!(
            (
                plan.current_bind.as_str(),
                plan.proposed_bind.as_str(),
                plan.port
            ),
            ("127.0.0.1:4310", "0.0.0.0:4310", 4310)
        );
        assert_eq!(
            plan_lan_bind(&data_dir, Some(4555)).unwrap().proposed_bind,
            "0.0.0.0:4555"
        );
        assert_eq!(fs::read_to_string(&config_path).unwrap(), before);

        // A sign-in token in the environment of the test run would stand in for the file's.
        if env::var_os(TOKEN_ENV_KEY).is_none() {
            // No sign-in token: refused, and the file is as it was.
            let refused = apply_lan_bind(&data_dir, Some(4555), false).err().unwrap();
            assert!(
                refused.contains("without a bearer sign-in token"),
                "{refused}"
            );
            assert_eq!(fs::read_to_string(&config_path).unwrap(), before);
            assert!(!data_dir.join(TOKEN_FILE_NAME).exists());
        }

        let token = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        fs::write(
            data_dir.join(TOKEN_FILE_NAME),
            format!("{TOKEN_ENV_KEY}={token}\n"),
        )
        .unwrap();
        let applied = apply_lan_bind(&data_dir, Some(4555), false).unwrap();
        assert_eq!(applied.current_bind, "127.0.0.1:4310");
        assert_eq!(applied.proposed_bind, "0.0.0.0:4555");
        assert!(!applied.token_generated);
        assert_eq!(applied.config_path, config_path);
        // Only the address changes; the other lines, comments included, stay.
        assert_eq!(
            fs::read_to_string(&config_path).unwrap(),
            before.replace("127.0.0.1:4310", "0.0.0.0:4555")
        );
        // The file was private to its owner and still is, though it was written anew.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&config_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "eva.toml must keep mode 600, got {mode:o}");
        }

        // Writing the same address again is harmless and says what was there.
        let again = apply_lan_bind(&data_dir, None, false).unwrap();
        assert_eq!(again.current_bind, "0.0.0.0:4555");
        assert_eq!(again.proposed_bind, "0.0.0.0:4555");

        // A file that cannot be read as settings is refused in one sentence and left alone.
        fs::write(&config_path, "[server\nbind = \"127.0.0.1:4310\"\n").unwrap();
        let broken = apply_lan_bind(&data_dir, None, false).err().unwrap();
        assert!(
            broken.contains("Settings file") && broken.contains("line 1"),
            "{broken}"
        );
        assert_eq!(
            fs::read_to_string(&config_path).unwrap(),
            "[server\nbind = \"127.0.0.1:4310\"\n"
        );
    }
}

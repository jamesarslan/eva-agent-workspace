//! Manage Eva use-case packs (`eva packs [show|plan|setup|remove]`).

use std::collections::BTreeSet;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use eva_hardware::HardwareInfo;
use eva_packs::{
    apply_pack, get_pack, list_packs, load_registry, plan_pack, registry_path, remove_pack,
    ApplyReport, CancelToken, ExistingLocalModel, LocalModelOutcome, Pack, PackError, PackHost,
    PackOptions, PackPlan, PackProgress, PackState, PackStatus, RealPackHost, RemoveReport,
    StepOutcome,
};
use eva_setup::{pick_local_model, LocalModelChoice, RealHost, SetupHost, CONFIG_FILE_NAME};
use serde::Serialize;

use crate::settings_cmd::{
    format_toml_parse_error, load_settings_from_path, Provider, SettingsOverrides,
    SETTINGS_FILE_NAME,
};
use crate::setup_cmd::daemon_data_dir;
use crate::{confirm_yes_no, emit_error, format_bytes, out_line, print_json, Style};

#[derive(Subcommand)]
pub(crate) enum PacksAction {
    /// List available use-case packs.
    List,

    /// Show a pack's description and what it needs.
    Show {
        /// Pack identifier (for example: paid-chat, coding-helper).
        id: String,
    },

    /// Print the setup plan for a pack on this computer without changing anything.
    Plan {
        /// Pack identifier.
        id: String,

        /// Plan without downloading a local model or model runner.
        #[arg(long)]
        without_local_model: bool,

        /// Download this pack's own local model even when a local model server already answers.
        #[arg(long)]
        download_own_model: bool,
    },

    /// Show the plan, ask once, and set up a pack on this computer.
    Setup {
        /// Pack identifier.
        id: String,

        /// Apply the plan without asking for confirmation.
        #[arg(long)]
        yes: bool,

        /// Set up without downloading a local model or model runner.
        #[arg(long)]
        without_local_model: bool,

        /// Download this pack's own local model even when a local model server already answers.
        #[arg(long)]
        download_own_model: bool,
    },

    /// Remove a pack's unshared files after saying what will be removed and what stays.
    Remove {
        /// Pack identifier.
        id: String,

        /// Remove without asking for confirmation.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Serialize)]
struct PacksListOutput {
    packs: Vec<PackState>,
    #[serde(skip_serializing_if = "Option::is_none")]
    existing_local_model: Option<LocalModelChoice>,
}

#[derive(Serialize)]
struct PackShowOutput {
    pack: Pack,
    status: PackStatus,
    download_bytes: u64,
    disk_bytes: u64,
    local_model: LocalModelOutcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    refusal: Option<String>,
}

#[derive(Serialize)]
struct PackSetupOutput {
    applied: bool,
    cancelled: bool,
    ok: bool,
    plan: PackPlan,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<ApplyReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Serialize)]
struct PackRemovePreview {
    pack_id: String,
    installed: bool,
    will_remove: Vec<PathBuf>,
    will_keep_shared: Vec<PathBuf>,
}

#[derive(Serialize)]
struct PackRemoveOutput {
    removed: bool,
    preview: PackRemovePreview,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<RemoveReport>,
}

pub(crate) fn to_existing_local_model(choice: &LocalModelChoice) -> ExistingLocalModel {
    ExistingLocalModel {
        label: choice.label.clone(),
        address: choice.base_url.clone(),
        model: choice.model.clone(),
    }
}

fn is_loopback_url(url: &str) -> bool {
    let trimmed = url.trim().to_ascii_lowercase();
    let without_scheme = trimmed
        .strip_prefix("http://")
        .or_else(|| trimmed.strip_prefix("https://"))
        .unwrap_or(&trimmed);
    let authority = without_scheme.split('/').next().unwrap_or("");
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(host, "" | "localhost" | "127.0.0.1" | "::1" | "0.0.0.0")
}

/// Returns `true` when at least one paid model lane or cloud model account is configured.
pub(crate) fn has_paid_lane_configured(data_dir: &Path) -> Result<bool, String> {
    let config_path = data_dir.join(CONFIG_FILE_NAME);
    if config_path.is_file() {
        let raw = std::fs::read_to_string(&config_path)
            .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?;
        let doc = toml::from_str::<toml::Value>(&raw)
            .map_err(|e| format_toml_parse_error(&config_path, &raw, &e))?;
        if let Some(lanes) = doc.get("lanes").and_then(toml::Value::as_array) {
            if !lanes.is_empty() {
                    for lane in lanes {
                        let enabled = lane
                            .get("enabled")
                            .and_then(toml::Value::as_bool)
                            .unwrap_or(true);
                        if !enabled {
                            continue;
                        }
                        let kind = lane
                            .get("kind")
                            .and_then(toml::Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_ascii_lowercase();
                        match kind.as_str() {
                            "vertex" => {
                                let project_id = lane
                                    .get("project_id")
                                    .and_then(toml::Value::as_str)
                                    .unwrap_or("")
                                    .trim();
                                if !project_id.is_empty() {
                                    return Ok(true);
                                }
                            }
                            "codex" | "cli" => return Ok(true),
                            "openai" => {
                                let api_key = lane
                                    .get("api_key")
                                    .and_then(toml::Value::as_str)
                                    .unwrap_or("")
                                    .trim();
                                let base_url = lane
                                    .get("base_url")
                                    .and_then(toml::Value::as_str)
                                    .unwrap_or("")
                                    .trim();
                                if !api_key.is_empty()
                                    || (!base_url.is_empty() && !is_loopback_url(base_url))
                                {
                                    return Ok(true);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            } else if let Some(models) = doc.get("models").and_then(toml::Value::as_table) {
                if let Some(vertex) = models
                    .get("tier1_vertex_adc")
                    .and_then(toml::Value::as_table)
                {
                    let enabled = vertex
                        .get("enabled")
                        .and_then(toml::Value::as_bool)
                        .unwrap_or(false);
                    let project_id = vertex
                        .get("project_id")
                        .and_then(toml::Value::as_str)
                        .unwrap_or("")
                        .trim();
                    if enabled && !project_id.is_empty() {
                        return Ok(true);
                    }
                }
                for key in ["tier3_codex_wrapper", "tier4_amazon_ergo"] {
                    if let Some(cli) = models.get(key).and_then(toml::Value::as_table) {
                        if cli
                            .get("enabled")
                            .and_then(toml::Value::as_bool)
                            .unwrap_or(false)
                        {
                            return Ok(true);
                        }
                    }
                }
            }
    }

    let settings = load_settings_from_path(
        &data_dir.join(SETTINGS_FILE_NAME),
        &SettingsOverrides::default(),
    )?;
    if settings.provider.value == Provider::Vertex && settings.vertex_project.value.is_some() {
        return Ok(true);
    }

    Ok(false)
}

pub(crate) fn build_pack_options(
    data_dir: &Path,
    existing_local_model: Option<&LocalModelChoice>,
    has_paid_lane: bool,
) -> PackOptions {
    let mut opts = PackOptions::new(data_dir).with_paid_lane(has_paid_lane);
    if let Some(choice) = existing_local_model {
        opts = opts.with_existing_local_model(to_existing_local_model(choice));
    }
    opts
}

pub(crate) fn run_packs(
    action: Option<PacksAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let setup_host = RealHost::new();
    let data_dir = daemon_data_dir(&setup_host.home_dir());
    let hw = eva_hardware::hardware_info(false);
    let host = RealPackHost::new();
    let existing_local_model = match action {
        Some(PacksAction::Remove { .. }) => None,
        _ => pick_local_model(&setup_host.scan_endpoints()),
    };
    let has_paid_lane = match has_paid_lane_configured(&data_dir) {
        Ok(v) => v,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let opts = build_pack_options(&data_dir, existing_local_model.as_ref(), has_paid_lane);
    let stdin = io::stdin();
    let is_tty = stdin.is_terminal();
    let mut reader = stdin.lock();
    run_packs_with(
        &host,
        &hw,
        &opts,
        action,
        existing_local_model.as_ref(),
        is_tty,
        &mut reader,
        json,
        style,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_packs_with<R: BufRead>(
    host: &dyn PackHost,
    hw: &HardwareInfo,
    opts: &PackOptions,
    action: Option<PacksAction>,
    existing_local_model: Option<&LocalModelChoice>,
    is_tty: bool,
    reader: &mut R,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let mut base_opts = opts.clone();
    if base_opts.existing_local_model.is_none() {
        if let Some(choice) = existing_local_model {
            base_opts = base_opts.with_existing_local_model(to_existing_local_model(choice));
        }
    }

    match action {
        None | Some(PacksAction::List) => {
            run_list(host, hw, &base_opts, existing_local_model, json, style)
        }
        Some(PacksAction::Show { id }) => run_show(host, hw, &base_opts, &id, json, style),
        Some(PacksAction::Plan {
            id,
            without_local_model,
            download_own_model,
        }) => {
            let mut plan_opts = base_opts;
            plan_opts.without_local_model = without_local_model;
            plan_opts.force_own_model = download_own_model;
            run_plan(host, hw, &plan_opts, &id, json, style)
        }
        Some(PacksAction::Setup {
            id,
            yes,
            without_local_model,
            download_own_model,
        }) => {
            let mut plan_opts = base_opts;
            plan_opts.without_local_model = without_local_model;
            plan_opts.force_own_model = download_own_model;
            let cancel = install_ctrlc_token();
            run_setup_pack(
                host, hw, &plan_opts, &id, yes, is_tty, reader, cancel, json, style,
            )
        }
        Some(PacksAction::Remove { id, yes }) => {
            run_remove_pack(&base_opts.data_dir, &id, yes, is_tty, reader, json, style)
        }
    }
}

fn install_ctrlc_token() -> CancelToken {
    let token = CancelToken::new();
    let handler_token = token.clone();
    let _ = ctrlc::set_handler(move || {
        handler_token.cancel();
    });
    token
}

fn status_label(status: &PackStatus) -> String {
    match status {
        PackStatus::Ready => "ready".to_string(),
        PackStatus::NotSetUp => "not set up".to_string(),
        PackStatus::PartlySetUp { missing } => {
            if missing.is_empty() {
                "partly set up".to_string()
            } else {
                format!("partly set up ({} left)", missing.len())
            }
        }
    }
}

fn size_label_parts(
    download_bytes: u64,
    disk_bytes: u64,
    status: &PackStatus,
    local_model: &LocalModelOutcome,
) -> String {
    if download_bytes > 0 {
        return format!("{} download", format_bytes(download_bytes));
    }
    if matches!(status, PackStatus::Ready) && disk_bytes > 0 {
        return format!("{} on disk", format_bytes(disk_bytes));
    }
    if matches!(local_model, LocalModelOutcome::ExistingServer { .. }) {
        return "uses the model here".to_string();
    }
    "nothing to download".to_string()
}

fn size_label(state: &PackState) -> String {
    size_label_parts(
        state.download_bytes,
        state.disk_bytes,
        &state.status,
        &state.local_model,
    )
}

fn run_list(
    host: &dyn PackHost,
    hw: &HardwareInfo,
    opts: &PackOptions,
    existing_local_model: Option<&LocalModelChoice>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let states = match list_packs(host, hw, opts) {
        Ok(s) => s,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&PacksListOutput {
            packs: states,
            existing_local_model: existing_local_model.cloned(),
        });
    }

    out_line("Packs:")?;
    for state in &states {
        let status = status_label(&state.status);
        let size = size_label(state);
        let status_styled = match state.status {
            PackStatus::Ready => style.green(&status),
            PackStatus::PartlySetUp { .. } => style.yellow(&status),
            PackStatus::NotSetUp => status,
        };
        out_line(&format!(
            "  {:<18} {:<16} {:<22} {}",
            state.pack.id, status_styled, size, state.pack.name
        ))?;
        if let PackStatus::PartlySetUp { ref missing } = state.status {
            if !missing.is_empty() {
                out_line(&format!("    Next: {}", missing.join("; ")))?;
            }
        }
    }
    out_line("")?;
    out_line("Run `eva packs show <id>` for details or `eva packs setup <id>` to set one up.")?;
    Ok(ExitCode::SUCCESS)
}

fn run_show(
    host: &dyn PackHost,
    hw: &HardwareInfo,
    opts: &PackOptions,
    id: &str,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let Some(pack) = get_pack(id) else {
        return emit_error(&PackError::UnknownPack(id.to_string()).to_string(), json, 1);
    };

    let states = match list_packs(host, hw, opts) {
        Ok(s) => s,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    let state = states.into_iter().find(|s| s.pack.id == pack.id);
    let (status, download_bytes, disk_bytes, local_model, refusal) = match state {
        Some(s) => (
            s.status,
            s.download_bytes,
            s.disk_bytes,
            s.local_model,
            s.refusal,
        ),
        None => (
            PackStatus::NotSetUp,
            0,
            0,
            LocalModelOutcome::NotNeeded,
            None,
        ),
    };

    if json {
        return print_json(&PackShowOutput {
            pack,
            status,
            download_bytes,
            disk_bytes,
            local_model,
            refusal,
        });
    }

    out_line(&format!("{} ({})", pack.name, pack.id))?;
    out_line(&pack.summary)?;
    out_line("")?;
    out_line(&format!("State:          {}", status_label(&status)))?;
    if let PackStatus::PartlySetUp { ref missing } = status {
        if !missing.is_empty() {
            out_line(&format!("What to do:     {}", missing.join("; ")))?;
        }
    }
    out_line(&format!(
        "Size:           {}",
        size_label_parts(download_bytes, disk_bytes, &status, &local_model)
    ))?;
    match &local_model {
        LocalModelOutcome::ExistingServer {
            label, model, note, ..
        } => {
            if model.is_empty() {
                out_line(&format!("Local model:    using {label} ({note})"))?;
            } else {
                out_line(&format!(
                    "Local model:    using {label} ({model}) — {note}"
                ))?;
            }
        }
        LocalModelOutcome::Selected { label, .. } => {
            out_line(&format!("Local model:    {label}"))?;
        }
        LocalModelOutcome::SkippedByChoice => {
            out_line("Local model:    skipped")?;
        }
        LocalModelOutcome::NotNeeded => {
            out_line("Local model:    not needed")?;
        }
        LocalModelOutcome::NoFit { .. } => match pack.model_kind {
            Some(kind) => out_line(&format!("Local model:    {kind}"))?,
            None => out_line("Local model:    not needed")?,
        },
    }
    if !pack.kits.is_empty() {
        out_line(&format!("Starter kits:   {}", pack.kits.join(", ")))?;
    }
    if !pack.suggested_plugins.is_empty() {
        out_line(&format!(
            "Suggested plugins: {}",
            pack.suggested_plugins.join(", ")
        ))?;
    }
    if !pack.optional_services.is_empty() {
        out_line(&format!(
            "Optional services: {}",
            pack.optional_services.join(", ")
        ))?;
    }
    if let Some(ref reason) = refusal {
        out_line("")?;
        out_line(&style.yellow(&format!("Note: {reason}")))?;
    }
    out_line("")?;
    out_line(&format!(
        "Run `eva packs plan {}` to see the exact plan, or `eva packs setup {}` to set it up.",
        pack.id, pack.id
    ))?;
    Ok(ExitCode::SUCCESS)
}

fn run_plan(
    host: &dyn PackHost,
    hw: &HardwareInfo,
    opts: &PackOptions,
    id: &str,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let Some(pack) = get_pack(id) else {
        return emit_error(&PackError::UnknownPack(id.to_string()).to_string(), json, 1);
    };
    let plan = match plan_pack(host, &pack, hw, opts) {
        Ok(p) => p,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&plan);
    }

    print_pack_plan(&plan, style)?;
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn print_pack_plan(plan: &PackPlan, style: &Style) -> io::Result<()> {
    out_line(&format!(
        "Pack plan for {} ({}):",
        plan.pack_name, plan.pack_id
    ))?;
    for (i, step) in plan.steps.iter().enumerate() {
        let mark = if step.done {
            style.green("[done]")
        } else {
            style.yellow("[todo]")
        };
        let size = if step.download_bytes > 0 {
            format!(" ({})", format_bytes(step.download_bytes))
        } else {
            String::new()
        };
        out_line(&format!("  {}. {mark} {}{size}", i + 1, step.description))?;
    }
    if plan.total_download_bytes > 0 {
        out_line(&format!(
            "Total download: {} (disk needed: {})",
            format_bytes(plan.total_download_bytes),
            format_bytes(plan.total_disk_bytes)
        ))?;
    }
    if let Some(ref reason) = plan.refusal {
        out_line(&style.yellow(&format!("Cannot apply as requested: {reason}")))?;
    }
    if !plan.suggested_plugins.is_empty() {
        out_line(&format!(
            "Suggested plugins (not installed automatically): {}",
            plan.suggested_plugins.join(", ")
        ))?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_setup_pack<R: BufRead>(
    host: &dyn PackHost,
    hw: &HardwareInfo,
    opts: &PackOptions,
    id: &str,
    yes: bool,
    is_tty: bool,
    reader: &mut R,
    cancel: CancelToken,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let Some(pack) = get_pack(id) else {
        return emit_error(&PackError::UnknownPack(id.to_string()).to_string(), json, 1);
    };
    let plan = match plan_pack(host, &pack, hw, opts) {
        Ok(p) => p,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if let Some(ref reason) = plan.refusal {
        if json {
            return print_json(&PackSetupOutput {
                applied: false,
                cancelled: false,
                ok: false,
                plan: plan.clone(),
                report: None,
                message: Some(reason.clone()),
            });
        }
        print_pack_plan(&plan, style)?;
        return Ok(ExitCode::from(1));
    }

    if !json {
        print_pack_plan(&plan, style)?;
    }

    if !yes {
        match confirm_yes_no(
            &format!("Set up pack '{}'? [y/N] ", plan.pack_id),
            "set it up",
            is_tty,
            json,
            reader,
        ) {
            Ok(true) => {}
            Ok(false) => {
                if json {
                    return print_json(&PackSetupOutput {
                        applied: false,
                        cancelled: false,
                        ok: true,
                        plan,
                        report: None,
                        message: Some("Cancelled. No changes were made.".to_string()),
                    });
                }
                out_line("Cancelled. No changes were made.")?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(err) => return emit_error(err.message(), json, err.exit_code()),
        }
    }

    let stdout_is_tty = io::stdout().is_terminal();
    let mut last_step_id = String::new();
    let mut had_inline_download = false;

    let result = apply_pack(host, &plan, Some(cancel), |ev: PackProgress| {
        if json {
            return;
        }
        let is_download = ev.phase == "downloading"
            || (ev.done_bytes.unwrap_or(0) > 0 && ev.total_bytes.unwrap_or(0) > 0);
        if is_download {
            if let (Some(done), Some(total)) = (ev.done_bytes, ev.total_bytes) {
                if stdout_is_tty {
                    let _ = write!(
                        io::stdout(),
                        "\r[{}/{}] {}: {} / {}",
                        ev.step_index,
                        ev.step_count,
                        ev.message,
                        format_bytes(done),
                        format_bytes(total)
                    );
                    let _ = io::stdout().flush();
                    had_inline_download = true;
                    last_step_id = ev.step_id;
                    return;
                }
            }
        }
        if had_inline_download {
            let _ = writeln!(io::stdout());
            had_inline_download = false;
        }
        if ev.step_id != last_step_id || ev.phase == "done" || ev.phase == "already_done" {
            let suffix = match (ev.done_bytes, ev.total_bytes) {
                (Some(done), Some(total)) if total > 0 => {
                    format!(" ({} / {})", format_bytes(done), format_bytes(total))
                }
                _ => String::new(),
            };
            let _ = out_line(&format!(
                "[{}/{}] {}{suffix}",
                ev.step_index, ev.step_count, ev.message
            ));
            last_step_id = ev.step_id;
        }
    });

    if had_inline_download && !json {
        let _ = writeln!(io::stdout());
    }

    match result {
        Ok(report) => {
            if report.cancelled {
                let msg = format!(
                    "Stopped. Run `eva packs setup {}` again to continue where it left off.",
                    plan.pack_id
                );
                if json {
                    let _ = print_json(&PackSetupOutput {
                        applied: false,
                        cancelled: true,
                        ok: false,
                        plan,
                        report: Some(report),
                        message: Some(msg),
                    })?;
                    return Ok(ExitCode::from(130));
                }
                out_line(&style.yellow(&msg))?;
                return Ok(ExitCode::from(130));
            }

            if json {
                let ok = report.completed;
                let code = print_json(&PackSetupOutput {
                    applied: true,
                    cancelled: false,
                    ok,
                    plan,
                    report: Some(report),
                    message: None,
                })?;
                if code != ExitCode::SUCCESS {
                    return Ok(code);
                }
                return Ok(if ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                });
            }

            for step in &report.steps {
                let mark = match step.outcome {
                    StepOutcome::Applied => style.green("[done]"),
                    StepOutcome::AlreadyDone => style.green("[already done]"),
                    StepOutcome::Cancelled => style.yellow("[stopped]"),
                    StepOutcome::Failed => style.red("[failed]"),
                };
                out_line(&format!("  {mark} {}", step.detail))?;
            }
            if report.completed {
                out_line(&style.green(&format!(
                    "Pack '{}' is ready.",
                    plan.pack_id
                )))?;
                Ok(ExitCode::SUCCESS)
            } else {
                Ok(ExitCode::from(1))
            }
        }
        Err(PackError::Cancelled) => {
            let msg = format!(
                "Stopped. Run `eva packs setup {}` again to continue where it left off.",
                plan.pack_id
            );
            if json {
                let _ = print_json(&PackSetupOutput {
                    applied: false,
                    cancelled: true,
                    ok: false,
                    plan,
                    report: None,
                    message: Some(msg),
                })?;
                return Ok(ExitCode::from(130));
            }
            out_line(&style.yellow(&msg))?;
            Ok(ExitCode::from(130))
        }
        Err(err) => emit_error(&err.to_string(), json, 1),
    }
}

fn preview_remove(data_dir: &Path, pack_id: &str) -> Result<PackRemovePreview, PackError> {
    let reg = load_registry(data_dir)?;
    let Some(target) = reg.packs.get(pack_id) else {
        return Ok(PackRemovePreview {
            pack_id: pack_id.to_string(),
            installed: false,
            will_remove: Vec::new(),
            will_keep_shared: Vec::new(),
        });
    };

    let still_needed: BTreeSet<PathBuf> = reg
        .packs
        .iter()
        .filter(|(k, _)| k.as_str() != pack_id)
        .flat_map(|(_, rec)| rec.files.iter().map(|p| normalize_lexical(p)))
        .collect();
    let record_file = normalize_lexical(&registry_path(data_dir));

    let mut will_remove = Vec::new();
    let mut will_keep_shared = Vec::new();
    let mut seen = BTreeSet::new();

    for file in &target.files {
        let norm = normalize_lexical(file);
        if !seen.insert(norm.clone()) || norm == record_file {
            continue;
        }
        if still_needed.contains(&norm) {
            will_keep_shared.push(file.clone());
        } else if file.is_file() {
            will_remove.push(file.clone());
        }
    }

    Ok(PackRemovePreview {
        pack_id: pack_id.to_string(),
        installed: true,
        will_remove,
        will_keep_shared,
    })
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn run_remove_pack<R: BufRead>(
    data_dir: &Path,
    id: &str,
    yes: bool,
    is_tty: bool,
    reader: &mut R,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    if get_pack(id).is_none() {
        // Still allow removing a recorded pack if present, otherwise report unknown pack.
        let reg = load_registry(data_dir);
        let in_reg = reg
            .as_ref()
            .map(|r| r.packs.contains_key(id))
            .unwrap_or(false);
        if !in_reg {
            return emit_error(&PackError::UnknownPack(id.to_string()).to_string(), json, 1);
        }
    }

    let preview = match preview_remove(data_dir, id) {
        Ok(p) => p,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if !preview.installed {
        if json {
            return print_json(&PackRemoveOutput {
                removed: false,
                preview,
                report: None,
            });
        }
        out_line(&format!("Pack '{id}' is not set up on this computer."))?;
        return Ok(ExitCode::SUCCESS);
    }

    if !json {
        out_line(&format!("Remove pack '{id}':"))?;
        if preview.will_remove.is_empty() {
            out_line("  Will remove: its record in packs.json (no pack-only files on disk).")?;
        } else {
            out_line(&format!(
                "  Will remove: {} file(s) used only by '{id}'.",
                preview.will_remove.len()
            ))?;
            for f in preview.will_remove.iter().take(5) {
                out_line(&format!("    - {}", f.display()))?;
            }
            if preview.will_remove.len() > 5 {
                out_line(&format!("    ... and {} more", preview.will_remove.len() - 5))?;
            }
        }
        if preview.will_keep_shared.is_empty() {
            out_line("  Will stay:   your settings, sessions, and any other packs.")?;
        } else {
            out_line(&format!(
                "  Will stay:   {} shared file(s) still needed by other packs, plus your settings and sessions.",
                preview.will_keep_shared.len()
            ))?;
        }
    }

    if !yes {
        match confirm_yes_no(
            &format!("Remove pack '{id}'? [y/N] "),
            "remove it",
            is_tty,
            json,
            reader,
        ) {
            Ok(true) => {}
            Ok(false) => {
                if json {
                    return print_json(&PackRemoveOutput {
                        removed: false,
                        preview,
                        report: None,
                    });
                }
                out_line("Cancelled. Nothing was removed.")?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(err) => return emit_error(err.message(), json, err.exit_code()),
        }
    }

    let report = match remove_pack(data_dir, id) {
        Ok(r) => r,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&PackRemoveOutput {
            removed: report.was_installed,
            preview,
            report: Some(report),
        });
    }

    out_line(&style.green(&format!(
        "Removed pack '{id}' ({} file(s) removed, {} shared file(s) kept).",
        report.removed_files.len(),
        report.kept_shared_files.len()
    )))?;
    Ok(ExitCode::SUCCESS)
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn cancelled_pack_setup_exits_130_and_reports_resume() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "eva-packs-cmd-cancel-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let host = RealPackHost::new();
        let hw = eva_hardware::blank_hardware_info();
        let mut opts = PackOptions::new(&dir);
        opts.without_local_model = true;
        let cancel = CancelToken::new();
        cancel.cancel();
        let mut empty = Cursor::new(b"");
        let style = Style { color: false };

        let code = run_setup_pack(
            &host,
            &hw,
            &opts,
            "coding-helper",
            true,
            false,
            &mut empty,
            cancel,
            false,
            &style,
        )
        .expect("cancelled cleanly");
        assert_eq!(code, ExitCode::from(130));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn existing_local_model_reused_unless_download_own_model_and_paid_lane_controls_paid_chat() {
        let choice = LocalModelChoice {
            label: "Ollama".to_string(),
            base_url: "http://127.0.0.1:11434/v1".to_string(),
            model: "qwen2.5:7b".to_string(),
        };

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "eva-packs-cmd-existing-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let host = RealPackHost::new();
        let mut hw = eva_hardware::blank_hardware_info();
        hw.ram_gib = 32.0;

        // 1. Existing local model is reused by default (0 download bytes for model)
        let opts = build_pack_options(&dir, Some(&choice), false);
        let pack = get_pack("private-chat").unwrap();
        let plan_reuse = plan_pack(&host, &pack, &hw, &opts).unwrap();
        assert_eq!(plan_reuse.total_download_bytes, 0);
        assert!(matches!(
            plan_reuse.local_model,
            LocalModelOutcome::ExistingServer { .. }
        ));

        // 2. `--download-own-model` (force_own_model) plans a download instead of reusing
        let mut opts_own = opts.clone();
        opts_own.force_own_model = true;
        let plan_own = plan_pack(&host, &pack, &hw, &opts_own).unwrap();
        assert!(plan_own.total_download_bytes > 0);
        assert!(!matches!(
            plan_own.local_model,
            LocalModelOutcome::ExistingServer { .. }
        ));

        // 3. `paid-chat` readiness reflects has_paid_lane_configured
        let paid_pack = get_pack("paid-chat").unwrap();
        let paid_plan = plan_pack(&host, &paid_pack, &hw, &opts).unwrap();
        apply_pack(&host, &paid_plan, None, |_| {}).unwrap();

        assert!(!has_paid_lane_configured(&dir).unwrap());
        let states_unpaid = list_packs(&host, &hw, &build_pack_options(&dir, None, false)).unwrap();
        let paid_state = states_unpaid.iter().find(|s| s.pack.id == "paid-chat").unwrap();
        assert!(matches!(paid_state.status, PackStatus::PartlySetUp { .. }));

        std::fs::write(
            dir.join(CONFIG_FILE_NAME),
            "[[lanes]]\nid = \"cloud\"\nkind = \"vertex\"\nenabled = true\nproject_id = \"demo-proj\"\n",
        )
        .unwrap();
        assert!(has_paid_lane_configured(&dir).unwrap());
        let states_paid = list_packs(&host, &hw, &build_pack_options(&dir, None, true)).unwrap();
        let paid_state2 = states_paid.iter().find(|s| s.pack.id == "paid-chat").unwrap();
        assert_eq!(paid_state2.status, PackStatus::Ready);

        // 4. Smoke-test run_packs_with for list and plan with download_own_model
        let mut empty = Cursor::new(b"");
        let style = Style { color: false };
        assert_eq!(
            run_packs_with(&host, &hw, &opts, None, Some(&choice), false, &mut empty, false, &style)
                .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_packs_with(
                &host,
                &hw,
                &opts,
                Some(PacksAction::Plan {
                    id: "coding-helper".to_string(),
                    without_local_model: false,
                    download_own_model: false,
                }),
                Some(&choice),
                false,
                &mut empty,
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_label_describes_reuse_no_download_and_download_size() {
        let pack = get_pack("private-chat").unwrap();

        let existing = PackState {
            pack: pack.clone(),
            status: PackStatus::NotSetUp,
            download_bytes: 0,
            disk_bytes: 0,
            local_model: LocalModelOutcome::ExistingServer {
                label: "Local server".into(),
                address: "http://127.0.0.1:8080".into(),
                model: "demo-model".into(),
                note: "already answering".into(),
            },
            refusal: None,
        };
        assert_eq!(size_label(&existing), "uses the model here");

        let no_dl = PackState {
            pack: pack.clone(),
            status: PackStatus::NotSetUp,
            download_bytes: 0,
            disk_bytes: 0,
            local_model: LocalModelOutcome::NotNeeded,
            refusal: None,
        };
        assert_eq!(size_label(&no_dl), "nothing to download");

        let with_dl = PackState {
            pack: pack.clone(),
            status: PackStatus::NotSetUp,
            download_bytes: 7_500_000_000,
            disk_bytes: 7_500_000_000,
            local_model: LocalModelOutcome::Selected {
                pick_id: "demo".into(),
                label: "Demo".into(),
                fit_note: "fits".into(),
            },
            refusal: None,
        };
        assert_eq!(size_label(&with_dl), "7.5 GB download");

        let ready_on_disk = PackState {
            pack,
            status: PackStatus::Ready,
            download_bytes: 0,
            disk_bytes: 7_500_000_000,
            local_model: LocalModelOutcome::Selected {
                pick_id: "demo".into(),
                label: "Demo".into(),
                fit_note: "fits".into(),
            },
            refusal: None,
        };
        assert_eq!(size_label(&ready_on_disk), "7.5 GB on disk");
    }
}

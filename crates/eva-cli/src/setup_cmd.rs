//! First-time setup, removal, and safe sign-in token handling (`eva setup`).

use std::env;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use clap::{Args, Subcommand};
use eva_doctor::Row as DoctorRow;
use eva_packs::{
    apply_pack, plan_pack, ApplyReport as PackApplyReport, PackPlan, RealPackHost,
};
use eva_setup::{
    apply, pick_local_model, plan_setup, plan_uninstall, ApplyReport, Platform, RealHost,
    SetupHost, SetupOptions, SetupPlan, StepId, StepOutcome, UninstallOptions, TOKEN_ENV_KEY,
    TOKEN_FILE_NAME,
};
use eva_worklevel::{SetFrom, WorkLevel};
use serde::Serialize;

use crate::packs_cmd::{build_pack_options, has_paid_lane_configured, print_pack_plan};
use crate::program_lookup;
use crate::{emit_error, out_line, print_json, Style};

fn shell_quote(platform: Platform, value: &str) -> String {
    match platform {
        Platform::Windows => {
            if !value.is_empty()
                && !value
                    .chars()
                    .any(|c| c.is_whitespace() || matches!(c, '\'' | '"' | ';' | '&' | '$'))
            {
                value.to_string()
            } else {
                format!("'{}'", value.replace('\'', "''"))
            }
        }
        Platform::Linux | Platform::MacOs => {
            if !value.is_empty()
                && value
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-' | ':' | '~' | '+'))
            {
                value.to_string()
            } else {
                format!("'{}'", value.replace('\'', "'\\''"))
            }
        }
    }
}

fn is_custom_data_dir(home_dir: &Path, data_dir: &Path) -> bool {
    !eva_setup::paths_match(data_dir, &home_dir.join(".eva-runtime"))
}

fn manual_start_command(
    platform: Platform,
    home_dir: &Path,
    data_dir: &Path,
    daemon_bin: &Path,
) -> String {
    let bin_str = daemon_bin.display().to_string();
    let bin_q = shell_quote(platform, &bin_str);
    let custom_home = is_custom_data_dir(home_dir, data_dir);
    match platform {
        Platform::Windows => {
            let run_bin = if bin_q.starts_with('\'') {
                format!("& {bin_q}")
            } else {
                bin_q
            };
            if custom_home {
                let home_q = shell_quote(platform, &data_dir.display().to_string());
                format!("$env:EVA_HOME={home_q}; {run_bin}")
            } else {
                run_bin
            }
        }
        Platform::Linux | Platform::MacOs => {
            if custom_home {
                let home_q = shell_quote(platform, &data_dir.display().to_string());
                format!("EVA_HOME={home_q} {bin_q}")
            } else {
                bin_q
            }
        }
    }
}

fn register_autostart_command(platform: Platform, home_dir: &Path, data_dir: &Path) -> String {
    if !is_custom_data_dir(home_dir, data_dir) {
        return "eva setup".to_string();
    }
    let home_q = shell_quote(platform, &data_dir.display().to_string());
    match platform {
        Platform::Windows => format!("$env:EVA_HOME={home_q}; eva setup"),
        Platform::Linux | Platform::MacOs => format!("EVA_HOME={home_q} eva setup"),
    }
}

fn next_commands_for(
    autostart_registered: bool,
    platform: Platform,
    home_dir: &Path,
    data_dir: &Path,
    daemon_bin: &Path,
) -> Vec<String> {
    if autostart_registered {
        vec!["eva open".to_string(), "eva doctor".to_string()]
    } else {
        vec![
            manual_start_command(platform, home_dir, data_dir, daemon_bin),
            "eva open".to_string(),
            "eva doctor".to_string(),
        ]
    }
}

fn autostart_was_registered(report: &ApplyReport) -> bool {
    report.results.iter().any(|r| {
        r.id == StepId::AutoStart
            && matches!(r.outcome, StepOutcome::Applied | StepOutcome::AlreadyDone)
    })
}

#[derive(Args)]
pub(crate) struct SetupArgs {
    /// Apply the plan without asking for confirmation.
    #[arg(long)]
    pub(crate) yes: bool,

    /// Show the plan without making any changes.
    #[arg(long)]
    pub(crate) dry_run: bool,

    /// Leave out starting Eva automatically with this computer.
    #[arg(long)]
    pub(crate) no_autostart: bool,

    /// Also plan and apply this use-case pack as the last step of setup.
    #[arg(long)]
    pub(crate) pack: Option<String>,

    /// How much Eva may do on this computer without asking: safe (the default), balanced or
    /// turbo. Turbo is never switched on with --yes; run `eva level turbo` afterwards.
    #[arg(long, value_name = "LEVEL")]
    pub(crate) level: Option<String>,

    #[command(subcommand)]
    pub(crate) action: Option<SetupAction>,
}

#[derive(Subcommand)]
pub(crate) enum SetupAction {
    /// Remove Eva's start-up unit (and optionally its data folder).
    Remove {
        /// Skip the first confirmation question.
        #[arg(long)]
        yes: bool,

        /// Show the removal plan without making any changes.
        #[arg(long)]
        dry_run: bool,

        /// Also remove Eva's data folder after a second, explicit confirmation.
        #[arg(long)]
        delete_data: bool,
    },

    /// Show where the sign-in token is stored, or copy it to the clipboard.
    Token {
        /// Put the sign-in token on the clipboard without printing it.
        #[arg(long)]
        copy: bool,
    },
}

#[derive(Serialize)]
struct SetupJsonOutput {
    dry_run: bool,
    applied: bool,
    ok: bool,
    plan: SetupPlan,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<ApplyReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pack_plan: Option<PackPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pack_report: Option<PackApplyReport>,
    attention: Vec<DoctorRow>,
    token_path: String,
    next_commands: Vec<String>,
    /// The safety level this setup sets (or would set, on a dry run).
    work_level: &'static str,
}

#[derive(Serialize)]
struct RemoveJsonOutput {
    dry_run: bool,
    applied: bool,
    ok: bool,
    plan: SetupPlan,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<ApplyReport>,
    data_dir: String,
    delete_data: bool,
}

#[derive(Serialize)]
struct TokenInfoOutput {
    token_path: String,
    exists: bool,
    copied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool: Option<String>,
}

/// Resolve the daemon's data folder (`EVA_HOME` if set, otherwise `<home>/.eva-runtime`).
pub(crate) fn daemon_data_dir(home: &Path) -> PathBuf {
    if let Some(dir) = env::var_os("EVA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    home.join(".eva-runtime")
}

/// Resolve the path to `eva-d` (preferring a sibling of the running `eva` binary).
pub(crate) fn resolve_daemon_bin(platform: Platform) -> PathBuf {
    let bin_name = match platform {
        Platform::Windows => "eva-d.exe",
        Platform::Linux | Platform::MacOs => "eva-d",
    };
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    PathBuf::from(bin_name)
}

/// Platform clipboard abstraction so tests can inject a fake without touching the OS clipboard.
pub(crate) trait ClipboardTool {
    /// Copy `secret` into the clipboard and return the name of the tool used.
    fn copy(&self, secret: &str) -> Result<String, String>;
}

pub(crate) struct SystemClipboard {
    platform: Platform,
}

impl SystemClipboard {
    pub(crate) fn new(platform: Platform) -> Self {
        Self { platform }
    }

    fn candidates(&self) -> Vec<(&'static str, &'static [&'static str])> {
        match self.platform {
            Platform::Linux => {
                if env::var_os("WAYLAND_DISPLAY").is_some() {
                    vec![
                        ("wl-copy", &[]),
                        ("xclip", &["-selection", "clipboard"]),
                        ("xsel", &["--clipboard", "--input"]),
                    ]
                } else {
                    vec![
                        ("xclip", &["-selection", "clipboard"]),
                        ("xsel", &["--clipboard", "--input"]),
                        ("wl-copy", &[]),
                    ]
                }
            }
            Platform::MacOs => vec![("pbcopy", &[])],
            Platform::Windows => vec![("clip", &[])],
        }
    }
}

impl ClipboardTool for SystemClipboard {
    fn copy(&self, secret: &str) -> Result<String, String> {
        let candidates = self.candidates();
        let mut tried: Vec<&str> = Vec::new();
        for (program, args) in &candidates {
            tried.push(program);
            let Some(executable) = program_lookup::find_clipboard_program(program) else {
                continue;
            };
            let mut child = Command::new(&executable)
                .args(*args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|e| format!("Could not start clipboard tool '{program}': {e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(secret.as_bytes())
                    .map_err(|e| format!("Could not send token to '{program}': {e}"))?;
            }
            let output = child
                .wait_with_output()
                .map_err(|e| format!("Clipboard tool '{program}' failed: {e}"))?;
            if output.status.success() {
                return Ok((*program).to_string());
            }
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(if stderr.is_empty() {
                format!(
                    "Clipboard tool '{program}' exited with status {:?}.",
                    output.status.code()
                )
            } else {
                format!("Clipboard tool '{program}' failed: {stderr}")
            });
        }
        Err(format!(
            "No clipboard tool found on this computer (looked for {}).",
            tried.join(", ")
        ))
    }
}

#[allow(dead_code)]
pub(crate) fn find_on_path(program: &str) -> Option<PathBuf> {
    program_lookup::find_program(program)
}

struct CliSetupHost {
    inner: RealHost,
    data_dir: PathBuf,
}

impl SetupHost for CliSetupHost {
    fn platform(&self) -> Platform {
        self.inner.platform()
    }
    fn home_dir(&self) -> PathBuf {
        self.inner.home_dir()
    }
    fn exists(&self, path: &Path) -> bool {
        self.inner.exists(path)
    }
    fn is_dir(&self, path: &Path) -> bool {
        self.inner.is_dir(path)
    }
    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        self.inner.read_to_string(path)
    }
    fn create_dir_all(&self, path: &Path, owner_only: bool) -> io::Result<()> {
        self.inner.create_dir_all(path, owner_only)
    }
    fn write_file(&self, path: &Path, content: &str, owner_only: bool) -> io::Result<()> {
        self.inner.write_file(path, content, owner_only)
    }
    fn remove_file(&self, path: &Path) -> io::Result<()> {
        self.inner.remove_file(path)
    }
    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        self.inner.remove_dir_all(path)
    }
    fn path_mode(&self, path: &Path) -> io::Result<Option<u32>> {
        self.inner.path_mode(path)
    }
    fn set_mode(&self, path: &Path, mode: u32) -> io::Result<()> {
        self.inner.set_mode(path, mode)
    }
    fn run_command(&self, program: &str, args: &[&str]) -> io::Result<eva_setup::CommandOutput> {
        self.inner.run_command(program, args)
    }
    fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String> {
        self.inner.random_bytes(buf)
    }
    fn is_port_free(&self, host: &str, port: u16) -> bool {
        self.inner.is_port_free(host, port)
    }
    fn scan_endpoints(&self) -> eva_endpoints::ScanResult {
        let mut result = self.inner.scan_endpoints();
        crate::serve_cmd::enrich_scan_with_managed_server(&self.data_dir, &mut result);
        result
    }
    fn run_doctor(&self) -> Result<Vec<eva_doctor::Row>, eva_doctor::DoctorError> {
        self.inner.run_doctor()
    }
}

fn attach_managed_server_vault_key(data_dir: &Path) -> Result<(), String> {
    let config_path = data_dir.join(eva_setup::CONFIG_FILE_NAME);
    if !config_path.is_file() {
        return Ok(());
    }
    let raw = fs::read_to_string(&config_path)
        .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?;
    let mut doc = raw
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| crate::settings_cmd::format_toml_edit_parse_error(&config_path, &raw, &e))?;
    let Some(toml_edit::Item::ArrayOfTables(aot)) = doc.get_mut("lanes") else {
        return Ok(());
    };
    let mut changed = false;
    for table in aot.iter_mut() {
        let enabled = table
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if !enabled {
            continue;
        }
        let has_key = table.get("api_key_vault").is_some()
            || table.get("api_key_env").is_some()
            || table.get("vault_key").is_some();
        if has_key {
            continue;
        }
        let Some(url) = table.get("base_url").and_then(|v| v.as_str()) else {
            continue;
        };
        if let Some(account) =
            crate::serve_cmd::managed_server_vault_account_for_url(data_dir, url)
        {
            table["api_key_vault"] = toml_edit::value(account);
            changed = true;
        }
    }
    if changed {
        let _ = crate::lanes_cmd::write_file_atomic(&config_path, &doc.to_string());
    }
    Ok(())
}

pub(crate) fn run_setup(args: SetupArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let raw_host = RealHost::new();
    let data_dir = daemon_data_dir(&raw_host.home_dir());
    let host = CliSetupHost {
        inner: raw_host,
        data_dir: data_dir.clone(),
    };
    let daemon_bin = resolve_daemon_bin(host.platform());
    let clipboard = SystemClipboard::new(host.platform());
    let stdin = io::stdin();
    // Setup started by Eva itself (a worker, a chat command, a check) is never asked the level
    // question and cannot raise the level with `--level`: a raise needs a person at a terminal.
    let by_eva = eva_worklevel::started_by_eva();
    if let Some(to) = args.level.as_deref().and_then(|raw| WorkLevel::parse(raw).ok()) {
        let from = eva_worklevel::load(&data_dir).level;
        if let Some(msg) = eva_worklevel::worker_raise_refusal(from, to, by_eva) {
            return emit_error(&msg, json, 2);
        }
    }
    let is_tty = stdin.is_terminal() && !by_eva;
    let mut reader = stdin.lock();

    match args.action {
        None => run_install(
            &host,
            &data_dir,
            &daemon_bin,
            args.yes,
            args.dry_run,
            args.no_autostart,
            args.pack.as_deref(),
            args.level.as_deref(),
            is_tty,
            &mut reader,
            json,
            style,
        ),
        Some(SetupAction::Remove {
            yes,
            dry_run,
            delete_data,
        }) => run_remove(
            &host,
            &data_dir,
            yes,
            dry_run,
            delete_data,
            is_tty,
            &mut reader,
            json,
            style,
        ),
        Some(SetupAction::Token { copy }) => {
            run_token(&data_dir, copy, &clipboard, json, style)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_install<R: BufRead>(
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: &Path,
    yes: bool,
    dry_run: bool,
    no_autostart: bool,
    pack_id: Option<&str>,
    level_arg: Option<&str>,
    is_tty: bool,
    reader: &mut R,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let work_level = match choose_work_level(data_dir, level_arg, yes, dry_run, is_tty, reader, json) {
        Ok(l) => l,
        Err(msg) => return emit_error(&msg, json, 2),
    };
    let mut opts = SetupOptions::new(data_dir, daemon_bin);
    opts.install_autostart = !no_autostart;

    let plan = plan_setup(host, &opts);
    let token_path = data_dir.join(TOKEN_FILE_NAME);

    let pack_host = RealPackHost::new();
    let pack_plan = if let Some(id) = pack_id {
        let Some(pack) = eva_packs::get_pack(id) else {
            return emit_error(
                &eva_packs::PackError::UnknownPack(id.to_string()).to_string(),
                json,
                1,
            );
        };
        let hw = eva_hardware::hardware_info(false);
        let existing_local_model = pick_local_model(&host.scan_endpoints());
        let has_paid_lane = match has_paid_lane_configured(data_dir) {
            Ok(v) => v,
            Err(msg) => return emit_error(&msg, json, 1),
        };
        let pack_opts = build_pack_options(data_dir, existing_local_model.as_ref(), has_paid_lane);
        match plan_pack(&pack_host, &pack, &hw, &pack_opts) {
            Ok(p) => Some(p),
            Err(err) => return emit_error(&err.to_string(), json, 1),
        }
    } else {
        None
    };

    if dry_run {
        if json {
            return print_json(&SetupJsonOutput {
                dry_run: true,
                applied: false,
                ok: true,
                plan,
                report: None,
                pack_plan,
                pack_report: None,
                attention: Vec::new(),
                token_path: token_path.display().to_string(),
                work_level: work_level.as_str(),
                next_commands: next_commands_for(
                    !no_autostart,
                    host.platform(),
                    &host.home_dir(),
                    data_dir,
                    daemon_bin,
                ),
            });
        }
        print_plan(&plan, "Setup plan (dry run — no changes will be made):", style)?;
        print_work_level_line(work_level)?;
        if let Some(ref p) = pack_plan {
            out_line("")?;
            print_pack_plan(p, style)?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    if !json {
        print_plan(&plan, "Setup plan:", style)?;
        print_work_level_line(work_level)?;
        if let Some(ref p) = pack_plan {
            out_line("")?;
            print_pack_plan(p, style)?;
        }
    }

    if !yes {
        if json && !is_tty {
            return emit_error(
                "Confirmation required. Pass --yes to apply setup non-interactively, or --dry-run to view the plan.",
                true,
                2,
            );
        }
        match confirm_prompt("Apply this setup plan? [y/N] ", reader, false) {
            Ok(true) => {}
            Ok(false) => {
                if json {
                    return print_json(&SetupJsonOutput {
                        dry_run: false,
                        applied: false,
                        ok: true,
                        plan,
                        report: None,
                        pack_plan,
                        pack_report: None,
                        attention: Vec::new(),
                        token_path: token_path.display().to_string(),
                        work_level: work_level.as_str(),
                        next_commands: next_commands_for(
                            !no_autostart,
                            host.platform(),
                            &host.home_dir(),
                            data_dir,
                            daemon_bin,
                        ),
                    });
                }
                out_line("Cancelled. No changes were made.")?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(msg) => return emit_error(&msg, json, 1),
        }
    }

    let report = apply(host, &plan);
    let mut ok = report.all_ok();
    if ok {
        if let Err(msg) = attach_managed_server_vault_key(data_dir) {
            return emit_error(&msg, json, 1);
        }
        if let Err(e) = eva_worklevel::set(data_dir, work_level, SetFrom::Setup) {
            return emit_error(&e.to_string(), json, 1);
        }
    }
    let attention: Vec<DoctorRow> = report.attention_rows().into_iter().cloned().collect();
    let autostart_registered = autostart_was_registered(&report);
    let next_commands = next_commands_for(
        autostart_registered,
        host.platform(),
        &host.home_dir(),
        data_dir,
        daemon_bin,
    );

    let mut pack_report: Option<PackApplyReport> = None;
    let mut pack_error: Option<String> = None;
    if ok {
        if let Some(ref p) = pack_plan {
            match apply_pack(&pack_host, p, None, |_| {}) {
                Ok(rep) => {
                    if !rep.completed {
                        ok = false;
                    }
                    pack_report = Some(rep);
                }
                Err(err) => {
                    ok = false;
                    pack_error = Some(err.to_string());
                }
            }
        }
    }

    if json {
        let code = print_json(&SetupJsonOutput {
            dry_run: false,
            applied: true,
            ok,
            plan,
            report: Some(report),
            pack_plan,
            pack_report,
            attention,
            token_path: token_path.display().to_string(),
            next_commands,
            work_level: work_level.as_str(),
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

    out_line("")?;
    out_line("Applying setup:")?;
    for (i, res) in report.results.iter().enumerate() {
        out_line(&format_step_result(i + 1, res.outcome, &res.detail, style))?;
    }

    if let Some(ref rep) = pack_report {
        out_line("")?;
        out_line(&format!("Applying pack '{}':", rep.pack_id))?;
        for step in &rep.steps {
            out_line(&format!("  - {}", step.detail))?;
        }
    } else if let Some(ref err) = pack_error {
        out_line("")?;
        out_line(&style.red(&format!("Pack setup failed: {err}")))?;
    }

    out_line("")?;
    out_line(&format!(
        "Sign-in token: stored at {} (never printed; run `eva setup token --copy` to copy it).",
        token_path.display()
    ))?;
    out_line(&format!(
        "Safety level: {} — {} Change it later with `eva level`.",
        work_level.title(),
        work_level.tagline()
    ))?;

    out_line("")?;
    if attention.is_empty() {
        out_line(&style.green("Needs attention: nothing."))?;
    } else {
        out_line(&style.yellow("Needs attention:"))?;
        for row in &attention {
            out_line(&format!("  - {}: {}", row.title, row.detail))?;
            if !row.fix.is_empty() {
                out_line(&format!("    fix: {}", row.fix))?;
            }
        }
    }

    out_line("")?;
    if autostart_registered {
        out_line("Eva's background service is running. Next commands to try:")?;
    } else {
        out_line("Eva's background service was not registered to start automatically. Start it by hand, then open Eva:")?;
    }
    for cmd in &next_commands {
        out_line(&format!("  {cmd}"))?;
    }
    if !autostart_registered {
        let register_cmd = register_autostart_command(host.platform(), &host.home_dir(), data_dir);
        out_line(&format!("To register the start-up unit later, run: {register_cmd}"))?;
    }
    out_line("Next: choose what to use Eva for with `eva packs`")?;

    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

#[allow(clippy::too_many_arguments)]
fn run_remove<R: BufRead>(
    host: &dyn SetupHost,
    data_dir: &Path,
    yes: bool,
    dry_run: bool,
    delete_data: bool,
    is_tty: bool,
    reader: &mut R,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let mut opts = UninstallOptions::new(data_dir);
    opts.remove_data_dir = delete_data;

    let plan = plan_uninstall(host, &opts);

    if dry_run {
        if json {
            return print_json(&RemoveJsonOutput {
                dry_run: true,
                applied: false,
                ok: true,
                plan,
                report: None,
                data_dir: data_dir.display().to_string(),
                delete_data,
            });
        }
        print_plan(
            &plan,
            "Removal plan (dry run — no changes will be made):",
            style,
        )?;
        return Ok(ExitCode::SUCCESS);
    }

    if !json {
        print_plan(&plan, "Removal plan:", style)?;
    }

    if !yes {
        if json && !is_tty {
            return emit_error(
                "Confirmation required. Pass --yes to remove non-interactively, or --dry-run to view the plan.",
                true,
                2,
            );
        }
        match confirm_prompt("Apply this removal plan? [y/N] ", reader, false) {
            Ok(true) => {}
            Ok(false) => {
                if json {
                    return print_json(&RemoveJsonOutput {
                        dry_run: false,
                        applied: false,
                        ok: true,
                        plan,
                        report: None,
                        data_dir: data_dir.display().to_string(),
                        delete_data,
                    });
                }
                out_line("Cancelled. Nothing was removed.")?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(msg) => return emit_error(&msg, json, 1),
        }
    }

    // Second, explicit confirmation naming the data folder whenever --delete-data will remove it.
    let will_delete_data = delete_data && host.exists(data_dir);
    if will_delete_data {
        let prompt = format!(
            "This will permanently delete the data folder at {} (including configuration and sign-in token). Type 'yes' to confirm: ",
            data_dir.display()
        );
        match confirm_prompt(&prompt, reader, true) {
            Ok(true) => {}
            Ok(false) => {
                if json {
                    return print_json(&RemoveJsonOutput {
                        dry_run: false,
                        applied: false,
                        ok: true,
                        plan,
                        report: None,
                        data_dir: data_dir.display().to_string(),
                        delete_data,
                    });
                }
                out_line(&format!(
                    "Cancelled. Data folder at {} was not removed.",
                    data_dir.display()
                ))?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(msg) => return emit_error(&msg, json, 1),
        }
    }

    let report = apply(host, &plan);
    let ok = report.all_ok();

    if json {
        let code = print_json(&RemoveJsonOutput {
            dry_run: false,
            applied: true,
            ok,
            plan,
            report: Some(report),
            data_dir: data_dir.display().to_string(),
            delete_data,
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

    out_line("")?;
    out_line("Applying removal:")?;
    for (i, res) in report.results.iter().enumerate() {
        out_line(&format_step_result(i + 1, res.outcome, &res.detail, style))?;
    }

    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

fn run_token(
    data_dir: &Path,
    copy: bool,
    clipboard: &dyn ClipboardTool,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let token_path = data_dir.join(TOKEN_FILE_NAME);
    let exists = token_path.is_file();

    if !copy {
        if json {
            return print_json(&TokenInfoOutput {
                token_path: token_path.display().to_string(),
                exists,
                copied: false,
                tool: None,
            });
        }
        if exists {
            out_line(&format!(
                "Sign-in token is stored at {} (never printed). Run `eva setup token --copy` to put it on the clipboard.",
                token_path.display()
            ))?;
        } else {
            out_line(&format!(
                "No sign-in token file found at {}. Run `eva setup` to create one.",
                token_path.display()
            ))?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    let secret = match read_token_from_file(&token_path) {
        Ok(tok) => tok,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    match clipboard.copy(&secret) {
        Ok(tool) => {
            if json {
                return print_json(&TokenInfoOutput {
                    token_path: token_path.display().to_string(),
                    exists: true,
                    copied: true,
                    tool: Some(tool),
                });
            }
            out_line(&style.green(&format!(
                "Copied the sign-in token from {} to the clipboard using {tool}.",
                token_path.display()
            )))?;
            Ok(ExitCode::SUCCESS)
        }
        Err(msg) => {
            let full = format!(
                "{msg} The sign-in token is stored at {} and was not printed.",
                token_path.display()
            );
            emit_error(&full, json, 1)
        }
    }
}

pub(crate) fn read_token_from_file(path: &Path) -> Result<String, String> {
    let raw = fs::read_to_string(path).map_err(|_| {
        format!(
            "No sign-in token found at {}. Run `eva setup` first.",
            path.display()
        )
    })?;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once('=') {
            if key.trim() == TOKEN_ENV_KEY {
                let value = val.trim().trim_matches('"').trim_matches('\'');
                if !value.is_empty() {
                    return Ok(value.to_string());
                }
            }
        }
    }
    Err(format!(
        "Sign-in token file at {} does not contain a value for {TOKEN_ENV_KEY}.",
        path.display()
    ))
}

fn confirm_prompt<R: BufRead>(
    prompt: &str,
    reader: &mut R,
    require_full_yes: bool,
) -> Result<bool, String> {
    let mut err = io::stderr();
    let _ = write!(err, "{prompt}");
    let _ = err.flush();

    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| format!("Could not read confirmation: {e}"))?;
    if n == 0 {
        return Ok(false);
    }
    let answer = line.trim().to_ascii_lowercase();
    if require_full_yes {
        Ok(answer == "yes")
    } else {
        Ok(matches!(answer.as_str(), "y" | "yes"))
    }
}

/// The sentence used when `--yes --level turbo` is asked for.
pub(crate) const SETUP_TURBO_WITH_YES: &str = "Setup does not switch on Turbo with --yes. Run setup with a lower level, then run `eva level turbo` at this computer and type the confirmation.";

/// Decide the safety level setup sets: `--level` if given; otherwise a question at a terminal; with
/// `--yes`, `--json`, `--dry-run` or no terminal, the level already chosen on this computer, or
/// Safe when none was ever chosen. Turbo needs the typed phrase and is never set with `--yes`.
fn choose_work_level<R: BufRead>(
    data_dir: &Path,
    level_arg: Option<&str>,
    yes: bool,
    dry_run: bool,
    is_tty: bool,
    reader: &mut R,
    json: bool,
) -> Result<WorkLevel, String> {
    let current = eva_worklevel::read(data_dir)
        .ok()
        .filter(|c| c.set_at.is_some())
        .map(|c| c.level);
    let chosen = match level_arg {
        Some(raw) => WorkLevel::parse(raw)?,
        None if yes || json || dry_run || !is_tty => current.unwrap_or(WorkLevel::Safe),
        None => ask_work_level(reader, current.unwrap_or(WorkLevel::Safe))?,
    };
    if chosen == WorkLevel::Turbo && level_arg.is_some() && yes {
        return Err(SETUP_TURBO_WITH_YES.to_string());
    }
    if chosen == WorkLevel::Turbo && current != Some(WorkLevel::Turbo) && !dry_run {
        if !json {
            for line in crate::level_cmd::turbo_explanation() {
                out_line(&line).map_err(|e| e.to_string())?;
            }
        }
        crate::level_cmd::confirm_turbo(None, yes, is_tty, reader)?;
    }
    Ok(chosen)
}

/// The setup question: three levels, two lines each, Enter keeps the default.
fn ask_work_level<R: BufRead>(reader: &mut R, default: WorkLevel) -> Result<WorkLevel, String> {
    let w = |line: &str| out_line(line).map_err(|e| e.to_string());
    w("How much may Eva do on this computer without asking?")?;
    for (i, level) in WorkLevel::ALL.iter().enumerate() {
        let mark = if *level == default { " (default)" } else { "" };
        w(&format!("  {}. {} — {}{mark}", i + 1, level.title(), level.tagline()))?;
        for line in level.two_lines() {
            w(&format!("     {line}"))?;
        }
    }
    w("You can change this later with `eva level`.")?;
    let default_no = WorkLevel::ALL.iter().position(|l| *l == default).unwrap_or(0) + 1;
    for _ in 0..3 {
        let mut err = io::stderr();
        let _ = write!(err, "Choose 1, 2 or 3 [{default_no}]: ");
        let _ = err.flush();
        let mut line = String::new();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("Could not read the answer: {e}"))?;
        if n == 0 {
            return Ok(default);
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "" => return Ok(default),
            "1" | "safe" => return Ok(WorkLevel::Safe),
            "2" | "balanced" => return Ok(WorkLevel::Balanced),
            "3" | "turbo" => return Ok(WorkLevel::Turbo),
            _ => w("Please answer 1, 2 or 3.")?,
        }
    }
    Err("No level was chosen; setup made no changes.".to_string())
}

fn print_work_level_line(level: WorkLevel) -> io::Result<()> {
    out_line(&format!(
        "Safety level: {} — {} (change it later with `eva level`)",
        level.title(),
        level.tagline()
    ))
}

fn print_plan(plan: &SetupPlan, heading: &str, style: &Style) -> io::Result<()> {
    out_line(heading)?;
    for (i, step) in plan.steps.iter().enumerate() {
        let mark = if step.skipped {
            style.dim("[left out]    ")
        } else if step.note {
            style.dim("[note]        ")
        } else if step.done {
            style.dim("[already done]")
        } else {
            style.yellow("[will do]     ")
        };
        out_line(&format!("{}. {} {}", i + 1, mark, step.description))?;
    }
    Ok(())
}

fn format_step_result(index: usize, outcome: StepOutcome, detail: &str, style: &Style) -> String {
    let raw = match outcome {
        StepOutcome::Applied => "[applied]      ",
        StepOutcome::AlreadyDone => "[already done] ",
        StepOutcome::Skipped => "[left out]     ",
        StepOutcome::Note => "[note]         ",
        StepOutcome::NotSupported => "[not supported]",
        StepOutcome::Failed => "[failed]       ",
    };
    let styled = match outcome {
        StepOutcome::Applied => style.green(raw),
        StepOutcome::AlreadyDone | StepOutcome::Skipped | StepOutcome::Note => style.dim(raw),
        StepOutcome::NotSupported => style.yellow(raw),
        StepOutcome::Failed => style.red(raw),
    };
    format!("{index}. {styled} {detail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::io::Cursor;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    use eva_doctor::{DoctorError, Row, Status};
    use eva_endpoints::ScanResult;
    use eva_setup::{CommandOutput, CONFIG_FILE_NAME};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = env::temp_dir().join(format!(
                "eva-setup-cmd-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct FakeHost {
        home: PathBuf,
        modes: Mutex<HashMap<PathBuf, u32>>,
        doctor_rows: Vec<Row>,
        _dir: TempDir,
    }

    impl FakeHost {
        fn new(tag: &str) -> Self {
            let dir = TempDir::new(tag);
            let home = dir.0.join("home");
            fs::create_dir_all(&home).expect("create fake home");
            Self {
                home,
                modes: Mutex::new(HashMap::new()),
                doctor_rows: vec![Row::new(
                    "gpu",
                    "GPU",
                    Status::Warn,
                    "No GPU detected.",
                    "CPU mode will be used.",
                )],
                _dir: dir,
            }
        }
    }

    impl SetupHost for FakeHost {
        fn platform(&self) -> Platform {
            Platform::Linux
        }
        fn home_dir(&self) -> PathBuf {
            self.home.clone()
        }
        fn exists(&self, path: &Path) -> bool {
            path.exists()
        }
        fn is_dir(&self, path: &Path) -> bool {
            path.is_dir()
        }
        fn read_to_string(&self, path: &Path) -> io::Result<String> {
            fs::read_to_string(path)
        }
        fn create_dir_all(&self, path: &Path, owner_only: bool) -> io::Result<()> {
            fs::create_dir_all(path)?;
            self.set_mode(path, if owner_only { 0o700 } else { 0o755 })
        }
        fn write_file(&self, path: &Path, content: &str, owner_only: bool) -> io::Result<()> {
            if let Some(p) = path.parent() {
                fs::create_dir_all(p)?;
            }
            fs::write(path, content)?;
            self.set_mode(path, if owner_only { 0o600 } else { 0o644 })
        }
        fn remove_file(&self, path: &Path) -> io::Result<()> {
            fs::remove_file(path)
        }
        fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
            fs::remove_dir_all(path)
        }
        fn path_mode(&self, path: &Path) -> io::Result<Option<u32>> {
            Ok(Some(
                self.modes.lock().unwrap().get(path).copied().unwrap_or(0o700),
            ))
        }
        fn set_mode(&self, path: &Path, mode: u32) -> io::Result<()> {
            self.modes
                .lock()
                .unwrap()
                .insert(path.to_path_buf(), mode & 0o777);
            Ok(())
        }
        fn run_command(&self, _program: &str, _args: &[&str]) -> io::Result<CommandOutput> {
            Ok(CommandOutput::ok())
        }
        fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String> {
            for (i, b) in buf.iter_mut().enumerate() {
                *b = (i as u8).wrapping_add(0x42);
            }
            Ok(())
        }
        fn is_port_free(&self, _host: &str, _port: u16) -> bool {
            true
        }
        fn scan_endpoints(&self) -> ScanResult {
            ScanResult {
                endpoints: Vec::new(),
                hints: Vec::new(),
            }
        }
        fn run_doctor(&self) -> Result<Vec<Row>, DoctorError> {
            Ok(self.doctor_rows.clone())
        }
    }

    struct FakeClipboard {
        copied: RefCell<Option<String>>,
        error: Option<String>,
    }

    impl FakeClipboard {
        fn ok() -> Self {
            Self {
                copied: RefCell::new(None),
                error: None,
            }
        }

        fn missing() -> Self {
            Self {
                copied: RefCell::new(None),
                error: Some("No clipboard tool found on this computer.".to_string()),
            }
        }
    }

    impl ClipboardTool for FakeClipboard {
        fn copy(&self, secret: &str) -> Result<String, String> {
            if let Some(err) = &self.error {
                return Err(err.clone());
            }
            *self.copied.borrow_mut() = Some(secret.to_string());
            Ok("fake-clip".to_string())
        }
    }

    #[test]
    fn dry_run_does_not_create_files_and_yes_applies() {
        let host = FakeHost::new("dry-and-apply");
        let data_dir = host.home.join(".eva-runtime");
        let bin = PathBuf::from("/usr/local/bin/eva-d");
        let style = Style { color: false };
        let mut empty = Cursor::new(b"");

        let code = run_install(
            &host, &data_dir, &bin, false, true, true, None, None, false, &mut empty, false, &style,
        )
        .expect("dry-run ok");
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!data_dir.exists());

        let code = run_install(
            &host, &data_dir, &bin, true, false, true, None, None, false, &mut empty, false, &style,
        )
        .expect("apply ok");
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(data_dir.join(CONFIG_FILE_NAME).is_file());
        assert!(data_dir.join(TOKEN_FILE_NAME).is_file());
        let cfg = fs::read_to_string(data_dir.join(CONFIG_FILE_NAME)).unwrap();
        assert!(cfg.contains("[[lanes]]"));
        assert!(!cfg.contains("[models."));
    }

    #[test]
    fn setup_sets_the_work_level_and_never_turbo_with_yes() {
        let host = FakeHost::new("work-level");
        let data_dir = host.home.join(".eva-runtime");
        let bin = PathBuf::from("/usr/local/bin/eva-d");
        let style = Style { color: false };
        let mut empty = Cursor::new(b"");

        // --yes without --level on a computer that never chose: Safe, recorded as setup.
        let code = run_install(
            &host, &data_dir, &bin, true, false, true, None, None, false, &mut empty, false, &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let c = eva_worklevel::read(&data_dir).unwrap();
        assert_eq!(c.level, WorkLevel::Safe);
        assert_eq!(c.set_from, Some(SetFrom::Setup));

        // --level balanced with --yes.
        let code = run_install(
            &host, &data_dir, &bin, true, false, true, None, Some("balanced"), false, &mut empty, false, &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(eva_worklevel::current_level(&data_dir), WorkLevel::Balanced);

        // --yes --level turbo is refused and changes nothing.
        let code = run_install(
            &host, &data_dir, &bin, true, false, true, None, Some("turbo"), false, &mut empty, true, &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(2));
        assert_eq!(eva_worklevel::current_level(&data_dir), WorkLevel::Balanced);

        // A later --yes without --level keeps the level chosen before.
        let code = run_install(
            &host, &data_dir, &bin, true, false, true, None, None, false, &mut empty, false, &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(eva_worklevel::current_level(&data_dir), WorkLevel::Balanced);

        // Unknown words are refused.
        let code = run_install(
            &host, &data_dir, &bin, true, false, true, None, Some("loose"), false, &mut empty, true, &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(2));
    }

    #[test]
    fn setup_question_offers_three_levels_and_turbo_needs_the_phrase() {
        let host = FakeHost::new("work-level-question");
        let data_dir = host.home.join(".eva-runtime");
        let bin = PathBuf::from("/usr/local/bin/eva-d");
        let style = Style { color: false };

        // At a terminal: pick 3 (Turbo), refuse to type the phrase -> nothing applied.
        let mut no_phrase = Cursor::new(b"3
yes
");
        let code = run_install(
            &host, &data_dir, &bin, false, false, true, None, None, true, &mut no_phrase, false, &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(2));
        assert!(eva_worklevel::read(&data_dir).unwrap().set_at.is_none());

        // Pick 2 (Balanced) and approve the plan.
        let mut balanced = Cursor::new(b"2
y
");
        let code = run_install(
            &host, &data_dir, &bin, false, false, true, None, None, true, &mut balanced, false, &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(eva_worklevel::current_level(&data_dir), WorkLevel::Balanced);

        // Pick 3 and type the phrase, then approve.
        let mut turbo = Cursor::new(b"3
turbo
y
");
        let code = run_install(
            &host, &data_dir, &bin, false, false, true, None, None, true, &mut turbo, false, &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(eva_worklevel::current_level(&data_dir), WorkLevel::Turbo);
        let hist = eva_worklevel::history(&data_dir, 5);
        assert_eq!(hist[0].from, WorkLevel::Balanced);
        assert_eq!(hist[0].set_from, SetFrom::Setup);
    }

    #[test]
    fn remove_delete_data_requires_second_explicit_yes() {
        let host = FakeHost::new("remove-second-prompt");
        let data_dir = host.home.join(".eva-runtime");
        fs::create_dir_all(&data_dir).unwrap();
        let style = Style { color: false };

        // Decline second prompt even when --yes skipped the first.
        let mut decline = Cursor::new(b"no\n");
        let code = run_remove(
            &host, &data_dir, true, false, true, false, &mut decline, false, &style,
        )
        .expect("remove declined");
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(data_dir.exists(), "data dir must remain when second prompt declined");

        // Confirm second prompt with 'yes'.
        let mut accept = Cursor::new(b"yes\n");
        let code = run_remove(
            &host, &data_dir, true, false, true, false, &mut accept, false, &style,
        )
        .expect("remove accepted");
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!data_dir.exists(), "data dir should be deleted after explicit 'yes'");
    }

    #[test]
    fn token_copy_sends_secret_to_clipboard_and_handles_missing_tool() {
        let dir = TempDir::new("token-copy");
        let token_path = dir.0.join(TOKEN_FILE_NAME);
        let secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        fs::write(&token_path, format!("{TOKEN_ENV_KEY}={secret}\n")).unwrap();
        let style = Style { color: false };

        let clip = FakeClipboard::ok();
        let code = run_token(&dir.0, true, &clip, false, &style).expect("token copy ok");
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(clip.copied.borrow().as_deref(), Some(secret));

        let missing = FakeClipboard::missing();
        let code = run_token(&dir.0, true, &missing, false, &style).expect("missing tool handled");
        assert_eq!(code, ExitCode::from(1));
    }

    #[test]
    fn closing_next_commands_and_note_formatting_depend_on_autostart() {
        let home = Path::new("/home/user");
        let default_data = home.join(".eva-runtime");
        let custom_data = Path::new("/tmp/eva-custom");
        let daemon_bin = Path::new("/home/user/.local/bin/eva-d");

        assert_eq!(
            next_commands_for(true, Platform::Linux, home, &default_data, daemon_bin),
            vec!["eva open", "eva doctor"]
        );
        assert_eq!(
            next_commands_for(false, Platform::Linux, home, &default_data, daemon_bin),
            vec!["/home/user/.local/bin/eva-d", "eva open", "eva doctor"]
        );
        assert_eq!(
            next_commands_for(false, Platform::Linux, home, custom_data, daemon_bin),
            vec![
                "EVA_HOME=/tmp/eva-custom /home/user/.local/bin/eva-d",
                "eva open",
                "eva doctor"
            ]
        );
        assert_eq!(
            register_autostart_command(Platform::Linux, home, &default_data),
            "eva setup"
        );
        assert_eq!(
            register_autostart_command(Platform::Linux, home, custom_data),
            "EVA_HOME=/tmp/eva-custom eva setup"
        );

        let win_home = Path::new(r"C:\Users\demo");
        let win_custom = Path::new(r"C:\Users\demo\my eva");
        let win_bin = Path::new(r"C:\Users\demo\AppData\Local\Programs\Eva\eva-d.exe");
        assert_eq!(
            next_commands_for(false, Platform::Windows, win_home, win_custom, win_bin),
            vec![
                r"$env:EVA_HOME='C:\Users\demo\my eva'; C:\Users\demo\AppData\Local\Programs\Eva\eva-d.exe",
                "eva open",
                "eva doctor"
            ]
        );

        let style = Style { color: false };
        let left_out = format_step_result(4, StepOutcome::Skipped, "Not requested.", &style);
        assert!(left_out.contains("[left out]"), "line was: {left_out}");
        let note = format_step_result(5, StepOutcome::Note, "No local model server.", &style);
        assert!(note.contains("[note]"), "line was: {note}");
    }
}

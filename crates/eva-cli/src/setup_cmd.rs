//! First-time setup, removal, and safe sign-in token handling (`eva setup`).

use std::env;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use clap::{Args, Subcommand};
use eva_doctor::Row as DoctorRow;
use eva_packs::{
    apply_pack, plan_pack, ApplyReport as PackApplyReport, PackPlan, RealPackHost,
};
use eva_setup::{
    apply, is_autostart_registered_for, pick_local_model, plan_setup, plan_uninstall,
    system_service_restart_for, ApplyReport, ChatEngineChoice, FreehandDetection, Platform,
    RealHost, SetupHost, SetupOptions, SetupPlan, StepAction, StepId, StepOutcome,
    UninstallOptions, CONFIG_FILE_NAME, TOKEN_ENV_KEY, TOKEN_FILE_NAME,
};
use eva_worklevel::{SetFrom, WorkLevel};
use serde::Serialize;
use serde_json::Value;

use crate::batteries::{
    Outcome as BatteryOutcome, Profile as BatteriesProfile, ProfilePlan as BatteriesProfilePlan,
    RealSetupBatteries, SetupBatteries, WEB_EXPLANATION,
};
use crate::connect_cmd::{run_connect_with, ConnectArgs};
use crate::daemon_client::DaemonError;
use crate::packs_cmd::{build_pack_options, has_paid_lane_configured, print_pack_plan};
use crate::phone_cmd::{Look, Pause, PhoneApi, RealApi, RealPause};
use crate::program_lookup;
use crate::service_cmd::{
    check_daemon_identity, DaemonIdentity, RealServiceRuntime, ServiceRuntime,
};
use crate::{emit_error, out_line, print_json, Style};

pub(crate) fn shell_quote(platform: Platform, value: &str) -> String {
    match platform {
        // Even a plain path on the right of a PowerShell assignment needs quotes.
        Platform::Windows => eva_machines::win_quote(value)
            .unwrap_or_else(|_| "'<invalid Windows path>'".to_string()),
        Platform::Linux | Platform::MacOs => {
            if !value.is_empty()
                && value.chars().all(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '/' | '.' | '_' | '-' | ':' | '~' | '+')
                })
            {
                value.to_string()
            } else {
                format!("'{}'", value.replace('\'', "'\\''"))
            }
        }
    }
}

pub(crate) fn is_custom_data_dir(home_dir: &Path, data_dir: &Path) -> bool {
    !eva_setup::paths_match(data_dir, &home_dir.join(".eva-runtime"))
}

pub(crate) fn manual_start_command(
    platform: Platform,
    home_dir: &Path,
    data_dir: &Path,
    daemon_bin: &Path,
) -> String {
    let bin_str = daemon_bin.display().to_string();
    let bin_q = shell_quote(platform, &bin_str);
    match platform {
        Platform::Windows => {
            // A second window can inherit another EVA_HOME or start in another folder.
            // Resolve relative paths here, even when the data folder does not exist yet.
            #[cfg(windows)]
            let data_dir = std::path::absolute(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
            let home_q = shell_quote(platform, &data_dir.display().to_string());
            format!("$env:EVA_HOME={home_q}; & {bin_q}")
        }
        Platform::Linux | Platform::MacOs => {
            if is_custom_data_dir(home_dir, data_dir) {
                let home_q = shell_quote(platform, &data_dir.display().to_string());
                format!("EVA_HOME={home_q} {bin_q}")
            } else {
                bin_q
            }
        }
    }
}

/// `eva`, or this program's whole path while its folder is not on the PATH: then the bare name finds
/// nothing, or another Eva.
fn own_name(platform: Platform, exe: Option<PathBuf>, on_path: Option<PathBuf>) -> String {
    let real = |path: PathBuf| path.canonicalize().unwrap_or(path);
    match exe {
        Some(exe) if on_path.map(real) != Some(real(exe.clone())) => shell_quote(platform, &exe.display().to_string()),
        _ => "eva".to_string(),
    }
}

/// A new PowerShell window may have a different PATH and no EVA_HOME.
pub(crate) fn eva_cli_command(
    platform: Platform,
    home_dir: &Path,
    data_dir: &Path,
    args: &str,
) -> String {
    if platform == Platform::Windows {
        let exe = env::current_exe().unwrap_or_else(|_| PathBuf::from("eva.exe"));
        let command = manual_start_command(platform, home_dir, data_dir, &exe);
        format!("{command} {args}")
    } else {
        let eva = own_name(platform, env::current_exe().ok(), program_lookup::find_program("eva"));
        if !is_custom_data_dir(home_dir, data_dir) {
            return format!("{eva} {args}");
        }
        let home_q = shell_quote(platform, &data_dir.display().to_string());
        format!("EVA_HOME={home_q} {eva} {args}")
    }
}

fn next_commands_for(
    autostart_registered: bool,
    platform: Platform,
    home_dir: &Path,
    data_dir: &Path,
    daemon_bin: &Path,
) -> Vec<String> {
    let cli = |args| eva_cli_command(platform, home_dir, data_dir, args);
    let mut commands = Vec::new();
    if !autostart_registered {
        commands.push(manual_start_command(
            platform, home_dir, data_dir, daemon_bin,
        ));
    } else if platform != Platform::MacOs {
        // Registering a task or a unit for the next sign-in does not start it now. A Mac starts it.
        commands.push(cli("service start"));
    }
    commands.extend([cli("open"), cli("doctor")]);
    commands
}

/// What is true of Eva after setup, above the next commands.
fn closing_line(autostart_registered: bool, platform: Platform) -> &'static str {
    match (autostart_registered, platform) {
        (true, Platform::MacOs) => "Eva is running. Next:",
        (true, Platform::Linux) => "Eva starts by herself when you sign in. To start and open her now:",
        (true, Platform::Windows) => "Eva is registered to start at sign-in. To start and open it now, run these commands in PowerShell:",
        (false, Platform::Windows) => "Eva was not registered to start at sign-in. Start it in PowerShell:",
        (false, _) => "Eva does not start by herself. Start her, then open her in a second terminal:",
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

    /// How much Eva may do on this computer without asking: safe, balanced (the default of a new install) or
    /// turbo. Turbo is never switched on with --yes; run `eva level turbo` afterwards.
    #[arg(long, value_name = "LEVEL")]
    pub(crate) level: Option<String>,

    /// Chat engine to write into eva.toml: harness (Eva built-in) or freehand (Microsoft FreeHand).
    #[arg(long, value_name = "harness|freehand")]
    pub(crate) harness: Option<String>,

    /// Set this computer up as a server: also let Eva listen on the network, restart it, and
    /// print a one-time link that signs in the browser on another computer.
    #[arg(long)]
    pub(crate) server: bool,

    /// With --server: the port Eva listens on (default: the port in eva.toml, else 4310).
    #[arg(long, value_name = "PORT", requires = "server", value_parser = clap::value_parser!(u16).range(1..))]
    pub(crate) port: Option<u16>,

    /// Optional batteries to install after setup: manual (default, install nothing),
    /// balanced (SearXNG, Firecrawl Local, documents, code search, memory, skills, MCP),
    /// or all (everything eligible without sign-ins, including Sculta).
    #[arg(long, value_name = "manual|balanced|all")]
    pub(crate) batteries: Option<String>,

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
    /// Chat engine configured by this setup (`"harness"` or `"freehand"`).
    chat_engine: &'static str,
    /// With `--server`: where Eva listens on the network and what to run next. Never the token.
    #[serde(skip_serializing_if = "Option::is_none")]
    server: Option<ServerJson>,
    /// With `--batteries`: the chosen optional batteries profile, plan, and any install outcomes.
    #[serde(skip_serializing_if = "Option::is_none")]
    batteries: Option<BatteriesJson>,
}

/// The `batteries` part of `eva setup --batteries ... --json`.
#[derive(Serialize)]
struct BatteriesJson {
    profile: BatteriesProfile,
    applied: bool,
    ok: bool,
    plan: BatteriesProfilePlan,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    outcomes: Vec<BatteryOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
}

impl BatteriesJson {
    fn not_applied(plan: BatteriesProfilePlan) -> Self {
        Self {
            profile: plan.profile,
            applied: false,
            ok: true,
            plan,
            outcomes: Vec::new(),
            problem: None,
        }
    }
}

/// The `server` part of `eva setup --server --json`.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
struct ServerJson {
    /// The address Eva listens on once this is applied: `0.0.0.0:<port>`.
    bind: String,
    port: u16,
    /// The address was written to `eva.toml`.
    applied: bool,
    /// Eva was restarted and answered again.
    restarted: bool,
    /// What to run next on this computer, in this order.
    next_commands: Vec<String>,
    /// Why the server part stopped early, when it did.
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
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

pub(crate) use crate::base::daemon_data_dir;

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
            let mut cmd = Command::new(&executable);
            cmd.args(*args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            let mut child = cmd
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

/// The model servers on this computer that Eva's own settings name. They can listen on any port.
fn own_servers(data_dir: &Path) -> Vec<String> {
    let settings = fs::read_to_string(data_dir.join(eva_setup::CONFIG_FILE_NAME)).unwrap_or_default();
    let settings: toml::Value = toml::from_str(&settings).unwrap_or(toml::Value::Boolean(false));
    let lanes = settings.get("lanes").and_then(|lanes| lanes.as_array()).cloned().unwrap_or_default();
    let on = lanes.iter().filter(|lane| lane.get("enabled").and_then(|on| on.as_bool()) != Some(false));
    let here = |address: &&str| {
        let host = address.split_once("://").map_or(*address, |(_, rest)| rest).split('/').next().unwrap_or_default();
        eva_endpoints::is_loopback(host.rsplit_once(':').map_or(host, |(host, _)| host))
    };
    on.filter_map(|lane| lane.get("base_url")?.as_str().filter(here).map(str::to_string)).collect()
}

/// The servers that were known already come before the ones that were found, and each only once.
fn known_first(known: Vec<eva_endpoints::DescribedEndpoint>, result: &mut eva_endpoints::ScanResult) {
    result.endpoints.retain(|found| !known.iter().any(|known| known.base == found.base));
    result.endpoints.splice(0..0, known);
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
        let known = own_servers(&self.data_dir).into_iter().filter_map(|address| eva_endpoints::probe(&address, "").ok()).collect();
        known_first(known, &mut result);
        crate::serve_cmd::enrich_scan_with_managed_server(&self.data_dir, &mut result);
        result
    }
    fn run_doctor(&self) -> Result<Vec<eva_doctor::Row>, eva_doctor::DoctorError> {
        self.inner.run_doctor()
    }
    fn detect_freehand(&self) -> Option<FreehandDetection> {
        self.inner.detect_freehand()
    }
}

fn attach_managed_server_vault_key(data_dir: &Path) -> Result<(), String> {
    let config_path = data_dir.join(eva_setup::CONFIG_FILE_NAME);
    if !config_path.is_file() {
        return Ok(());
    }
    crate::doctor_repair::refuse_unusable_settings(&config_path)?;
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
            || table.get("api_key_file").is_some()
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
    let by_eva = crate::asking_off::started_by_eva();
    if let Some(to) = args.level.as_deref().and_then(|raw| WorkLevel::parse(raw).ok()) {
        let from = eva_worklevel::load(&data_dir).level;
        // The first setup of a computer may run from a script that nobody watches.
        let again = to > from && eva_worklevel::load(&data_dir).set_at.is_some();
        if let Some(msg) = eva_worklevel::worker_raise_refusal(from, to, by_eva).or_else(|| (again && crate::asking_off::nobody_asks()).then(|| crate::level_cmd::NOBODY_ASKS.into())) {
            return emit_error(&msg, json, 2);
        }
    }
    let is_tty = stdin.is_terminal() && !by_eva;
    let mut reader = stdin.lock();
    if args.server && args.action.is_some() {
        return emit_error(SERVER_WITH_ACTION, json, 2);
    }
    if args.batteries.is_some() && args.action.is_some() {
        return emit_error(BATTERIES_WITH_ACTION, json, 2);
    }

    match args.action {
        None => {
            // At a terminal the level is chosen with the arrows, before anything else is said.
            let asks = is_tty && args.level.is_none() && !(args.yes || args.dry_run || json);
            let known = args.harness.as_deref().is_none_or(|name| ChatEngineChoice::parse(name).is_some());
            let known_batteries = args
                .batteries
                .as_deref()
                .is_none_or(|name| BatteriesProfile::parse(name).is_ok());
            let level = match asks && known && known_batteries && crate::chat::at_terminal() {
                true => match pick_work_level(&data_dir)? {
                    Ok(level) => level.map(|level| level.as_str().to_string()),
                    Err(why) => return emit_error(&why, json, 2),
                },
                false => args.level.clone(),
            };
            let runtime = RealServiceRuntime;
            let api = LazyApi::default();
            // Ctrl-C is only listened for once the link is shown, so that it can cancel the
            // code; before that it ends setup as usual.
            let answer_pause = RealPause::new(false);
            let link_pause = || -> Box<dyn Pause> { Box::new(RealPause::new(true)) };
            let mut out = io::stdout();
            let mut err = io::stderr();
            let server = if args.server {
                Some(ServerAsk {
                    port: args.port,
                    side: ServerSide {
                        runtime: &runtime,
                        api: &api,
                        answer_pause: &answer_pause,
                        link_pause: &link_pause,
                        started_by_eva: by_eva,
                        out: &mut out,
                        err: &mut err,
                    },
                })
            } else {
                None
            };
            run_install_with(
                &host,
                &data_dir,
                &daemon_bin,
                args.yes,
                args.dry_run,
                args.no_autostart,
                args.pack.as_deref(),
                level.as_deref(),
                args.harness.as_deref(),
                args.batteries.as_deref(),
                is_tty,
                by_eva,
                &mut reader,
                json,
                style,
                server,
                &RealSetupBatteries { plugins: crate::eva_data_dir() },
            )
        }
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

/// `eva setup` without `--server`, as the tests of everything else in setup call it.
#[cfg(test)]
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
    run_install_with(
        host,
        data_dir,
        daemon_bin,
        yes,
        dry_run,
        no_autostart,
        pack_id,
        level_arg,
        None,
        None,
        is_tty,
        false,
        reader,
        json,
        style,
        None,
        &tests::NoopSetupBatteries,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_install_with<R: BufRead>(
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: &Path,
    yes: bool,
    dry_run: bool,
    no_autostart: bool,
    pack_id: Option<&str>,
    level_arg: Option<&str>,
    harness_arg: Option<&str>,
    batteries_arg: Option<&str>,
    is_tty: bool,
    started_by_eva: bool,
    reader: &mut R,
    json: bool,
    style: &Style,
    mut server: Option<ServerAsk<'_>>,
    batteries_runner: &dyn SetupBatteries,
) -> io::Result<ExitCode> {
    if server.as_ref().is_some_and(|ask| ask.side.started_by_eva) {
        return emit_error(SERVER_STARTED_BY_EVA, json, 2);
    }
    let explicit_batteries = match batteries_arg {
        None => None,
        Some(raw) => match BatteriesProfile::parse(raw) {
            Ok(profile) => Some(profile),
            Err(msg) => return emit_error(&msg, json, 2),
        },
    };
    if started_by_eva
        && !dry_run
        && matches!(
            explicit_batteries,
            Some(BatteriesProfile::Balanced | BatteriesProfile::All)
        )
    {
        return emit_error(BATTERIES_STARTED_BY_EVA, json, 2);
    }
    let chat_engine = match harness_arg {
        None => ChatEngineChoice::Harness,
        Some(raw) => match ChatEngineChoice::parse(raw) {
            Some(choice) => choice,
            None => {
                return emit_error(
                    &format!("Unknown --harness value '{raw}'. Choose 'harness' or 'freehand'."),
                    json,
                    2,
                );
            }
        },
    };
    let work_level =
        match choose_work_level(data_dir, level_arg, yes, dry_run, is_tty, reader, json) {
            Ok(l) => l,
            Err(msg) => return emit_error(&msg, json, 2),
        };
    let mut opts = SetupOptions::new(data_dir, daemon_bin).with_chat_engine(chat_engine);
    opts.install_autostart = !no_autostart;

    let plan = plan_setup(host, &opts);
    let token_path = data_dir.join(TOKEN_FILE_NAME);
    // With --server: the port and whether Eva can be restarted, before anything changes. A port
    // that something else uses ends setup here.
    let server_plan = match server.as_ref() {
        Some(ask) => match plan_server(
            host,
            ask.side.runtime,
            data_dir,
            daemon_bin,
            &plan,
            ask.port,
        ) {
            Ok(p) => Some(p),
            Err(msg) => return emit_error(&msg, json, 1),
        },
        None => None,
    };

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

    let explicit_batteries_plan = explicit_batteries.map(|profile| {
        let list = if profile == BatteriesProfile::Manual {
            Vec::new()
        } else {
            batteries_runner.list(data_dir)
        };
        BatteriesProfilePlan::from_list(profile, &list)
    });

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
                chat_engine: chat_engine.as_str(),
                next_commands: next_commands_for(
                    !no_autostart,
                    host.platform(),
                    &host.home_dir(),
                    data_dir,
                    daemon_bin,
                ),
                server: server_plan.as_ref().map(ServerPlan::not_applied),
                batteries: explicit_batteries_plan.map(BatteriesJson::not_applied),
            });
        }
        print_plan(&plan, "Setup plan (dry run — no changes will be made):", style)?;
        print_permissions(host.platform())?;
        print_work_level_line(work_level)?;
        print_harness_options(&plan, chat_engine, style)?;
        print_server_plan(server_plan.as_ref(), server.as_mut())?;
        if let Some(ref p) = pack_plan {
            out_line("")?;
            print_pack_plan(p, style)?;
        }
        if let Some(bp) = &explicit_batteries_plan {
            out_line("")?;
            print_batteries_plan(bp, style)?;
        }
        return Ok(ExitCode::SUCCESS);
    }

    if !json {
        print_plan(&plan, "Setup plan:", style)?;
        print_permissions(host.platform())?;
        print_work_level_line(work_level)?;
        print_harness_options(&plan, chat_engine, style)?;
        print_server_plan(server_plan.as_ref(), server.as_mut())?;
        if let Some(ref p) = pack_plan {
            out_line("")?;
            print_pack_plan(p, style)?;
        }
        if let Some(bp) = &explicit_batteries_plan {
            out_line("")?;
            print_batteries_plan(bp, style)?;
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
                        chat_engine: chat_engine.as_str(),
                        next_commands: next_commands_for(
                            !no_autostart,
                            host.platform(),
                            &host.home_dir(),
                            data_dir,
                            daemon_bin,
                        ),
                        server: server_plan.as_ref().map(ServerPlan::not_applied),
                        batteries: explicit_batteries_plan.map(BatteriesJson::not_applied),
                    });
                }
                out_line("Cancelled. No changes were made.")?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(msg) => return emit_error(&msg, json, 1),
        }
    }

    let first_time = eva_setup::is_new(data_dir);
    let recovery = is_recovery_setup(data_dir);
    let report = apply(host, &plan);
    let mut ok = report.all_ok();
    if first_time && ok {
        eva_setup::expect_first_open(data_dir);
    }
    if ok {
        if let Err(msg) = attach_managed_server_vault_key(data_dir) {
            return emit_error(&msg, json, 1);
        }
    }
    let active_level = match setup_work_level(data_dir, work_level, &report) {
        Ok(level) => level,
        Err(msg) => return emit_error(&msg, json, 1),
    };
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

    if !json {
        out_line("")?;
        out_line("Applying setup:")?;
        // What stays as it was is in the plan just above.
        for (i, res) in report.results.iter().enumerate() {
            if matches!(res.outcome, StepOutcome::Applied | StepOutcome::NotSupported | StepOutcome::Failed) {
                out_line(&format_step_result(i + 1, res.outcome, &res.detail, style))?;
            }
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
    }

    let batteries_plan = if explicit_batteries_plan.is_none() && is_tty && !json && !yes && !started_by_eva && !recovery && ok {
        let list = batteries_runner.list(data_dir);
        let chosen = ask_batteries_profile(reader, &list, style)?;
        Some(BatteriesProfilePlan::from_list(chosen, &list))
    } else {
        explicit_batteries_plan
    };
    let batteries_json = batteries_plan.map(|plan| {
        let mut result = BatteriesJson::not_applied(plan);
        if result.profile == BatteriesProfile::Manual {
            return result;
        }
        if !ok {
            result.ok = false;
            result.problem = Some(BATTERIES_SKIPPED.into());
            return result;
        }
        result.applied = true;
        let progress = !json && io::stderr().is_terminal();
        let mut note = |text: &str| {
            if progress {
                let _ = writeln!(io::stderr(), "{}", style.dim(text));
            }
        };
        match batteries_runner.install_profile(data_dir, &result.plan, &mut note) {
            Ok(outcomes) => result.outcomes = outcomes,
            Err(why) => result.problem = Some(why),
        }
        result.ok = result.problem.is_none() && result.outcomes.iter().all(|o| o.ok);
        result
    });
    ok &= batteries_json.as_ref().is_none_or(|result| result.ok);

    if json {
        // With --json the server part binds and restarts, but hands out no link and waits for
        // no browser: `eva connect` is the next command.
        let server_json = match (server, server_plan.as_ref()) {
            (Some(ask), Some(sp)) if ok => {
                let (server_json, code) =
                    finish_server(host, data_dir, daemon_bin, sp, true, ask.side)?;
                if code != ExitCode::SUCCESS {
                    ok = false;
                }
                Some(server_json)
            }
            (Some(_), Some(sp)) => Some(ServerJson {
                problem: Some(SERVER_SKIPPED.to_string()),
                ..sp.not_applied()
            }),
            _ => None,
        };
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
            work_level: active_level.as_str(),
            chat_engine: chat_engine.as_str(),
            server: server_json,
            batteries: batteries_json,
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

    if let Some(result) = batteries_json {
        if let Some(problem) = result.problem {
            out_line(&style.red(&problem))?;
        } else if result.applied {
            out_line("")?;
            out_line(&format!("Optional batteries · {}", result.profile.title()))?;
            crate::batteries::print_outcomes(&result.outcomes, style)?;
        }
    }

    let cli = |args| eva_cli_command(host.platform(), &host.home_dir(), data_dir, args);
    out_line("")?;
    let copy = cli("setup token --copy");
    out_line(&if first_time {
        format!("Your browser is signed in when you open Eva for the first time. For another one, copy your sign-in token with `{copy}`.")
    } else {
        format!("To sign in with another browser, copy your sign-in token with `{copy}`.")
    })?;
    if !report.all_ok() {
        out_line(&format!("A setup step failed, so Eva left your safety level unchanged ({}).", active_level.title()))?;
    }

    out_line("")?;
    if attention.is_empty() {
        out_line(&style.green("Everything Eva needs is here."))?;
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
    let windows = host.platform() == Platform::Windows;
    out_line(closing_line(autostart_registered, host.platform()))?;
    for (index, cmd) in next_commands.iter().enumerate() {
        if windows && !autostart_registered && index == 1 {
            out_line(SECOND_POWERSHELL)?;
        }
        out_line(&format!("  {cmd}"))?;
    }
    if !autostart_registered {
        out_line(&format!("To let Eva start with this computer later, run: {}", cli("setup")))?;
    }
    if pack_report.is_none() {
        out_line(&format!("Ready-made setups to choose from: {}", cli("packs")))?;
    }

    if let (Some(ask), Some(sp)) = (server, server_plan.as_ref()) {
        if ok {
            let (_, code) = finish_server(host, data_dir, daemon_bin, sp, false, ask.side)?;
            return Ok(code);
        }
        writeln!(ask.side.err, "{SERVER_SKIPPED}")?;
    }

    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

const SECOND_POWERSHELL: &str = "Keep this window open. In a second PowerShell window, run:";

/// Said when Eva itself started `eva setup --server` (a worker, a chat command, a check).
const SERVER_STARTED_BY_EVA: &str = "Putting Eva on the network and handing out a sign-in link needs a person at this computer. Open a terminal yourself and run: eva setup --server";
const SERVER_WITH_ACTION: &str =
    "--server belongs to `eva setup` itself, not to `eva setup remove` or `eva setup token`.";
const BATTERIES_STARTED_BY_EVA: &str = "Installing optional batteries needs a person at this computer. Open a terminal yourself and run `eva setup --batteries ...` or `eva batteries install ...`.";
const BATTERIES_WITH_ACTION: &str =
    "--batteries belongs to `eva setup` itself, not to `eva setup remove` or `eva setup token`.";
const BATTERIES_SKIPPED: &str = "Setup did not finish, so optional batteries were not installed. Fix the issue above and run `eva batteries` to see the choices.";

/// Whether this setup run is repairing an existing install (lost settings, missing sign-in token,
/// or unreadable `eva.toml`) rather than a fresh or healthy install.
fn is_recovery_setup(data_dir: &Path) -> bool {
    let cfg = data_dir.join(CONFIG_FILE_NAME);
    let tok = data_dir.join(TOKEN_FILE_NAME);
    if !cfg.is_file() && !eva_setup::is_new(data_dir) {
        return true;
    }
    if cfg.is_file()
        && (!tok.is_file() || crate::doctor_repair::refuse_unusable_settings(&cfg).is_err())
    {
        return true;
    }
    false
}

fn print_batteries_plan(plan: &BatteriesProfilePlan, style: &Style) -> io::Result<()> {
    out_line(&format!(
        "Batteries · {} ({})",
        plan.profile.title(),
        plan.profile.as_str()
    ))?;
    out_line(&format!("  {}", plan.profile.summary()))?;
    if plan.profile == BatteriesProfile::Manual {
        return Ok(());
    }
    out_line(&format!("  {}", style.dim(WEB_EXPLANATION)))?;
    print_battery_items(plan, style)
}

fn print_battery_items(plan: &BatteriesProfilePlan, style: &Style) -> io::Result<()> {
    if plan.to_install.is_empty() {
        out_line("  Nothing new to download.")?;
    } else {
        out_line("  To install")?;
        for item in &plan.to_install {
            let size = item
                .megabytes
                .map_or(String::new(), |mb| format!(" ({mb} MB)"));
            out_line(&format!("    - {}: {}{size}", item.name, item.what))?;
        }
        if let Some(size) = &plan.size_summary {
            out_line(&format!("  {size}"))?;
        }
    }
    if !plan.ready.is_empty() {
        out_line(&format!("  Ready · {}", plan.ready.join(", ")))?;
    }
    if !plan.unavailable.is_empty() {
        out_line("  Skipped for now")?;
        for item in &plan.unavailable {
            let detail = if item.reason.is_empty() {
                item.state.words().to_string()
            } else {
                format!("{} — {}", item.state.words(), item.reason)
            };
            out_line(&format!("    - {}: {}", item.name, style.dim(&detail)))?;
        }
    }
    Ok(())
}

fn ask_batteries_profile<R: BufRead>(
    reader: &mut R,
    list: &[crate::batteries::Battery],
    style: &Style,
) -> io::Result<BatteriesProfile> {
    if list.is_empty() {
        return Ok(BatteriesProfile::Manual);
    }
    out_line("")?;
    out_line("Optional batteries · Change these later with `eva batteries`.")?;
    out_line(&format!("  {}", style.dim(WEB_EXPLANATION)))?;
    for (i, profile) in BatteriesProfile::ALL_CHOICES.iter().enumerate() {
        let mark = if *profile == BatteriesProfile::Manual { " (default)" } else { "" };
        out_line(&format!("  {}. {} · {}{mark}", i + 1, profile.as_str(), profile.title()))?;
        out_line(&format!("     {}", profile.summary()))?;
    }
    // Show each download and missing prerequisite once. The plan on a dry run has
    // the same details for the chosen profile.
    for (label, balanced) in [("Balanced", true), ("Extra tools in All", false)] {
        let rows: Vec<_> = list.iter().filter(|b| crate::batteries::BALANCED_IDS.contains(&b.id) == balanced).cloned().collect();
        let plan = BatteriesProfilePlan::from_list(BatteriesProfile::All, &rows);
        if !plan.to_install.is_empty() || !plan.unavailable.is_empty() {
            out_line(&format!("  {label}"))?;
            print_battery_items(&plan, style)?;
        }
    }
    for _ in 0..3 {
        let mut err = io::stderr();
        let _ = write!(err, "Choose 1, 2, 3, or n to skip [1]: ");
        let _ = err.flush();
        let mut line = String::new();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            return Ok(BatteriesProfile::Manual);
        }
        match line.trim().to_ascii_lowercase().as_str() {
            "" | "n" | "no" | "1" | "manual" => return Ok(BatteriesProfile::Manual),
            "2" | "balanced" => return Ok(BatteriesProfile::Balanced),
            "3" | "all" => return Ok(BatteriesProfile::All),
            _ => out_line("Please answer 1, 2, 3, or n (Enter keeps Set it up myself).")?,
        }
    }
    Ok(BatteriesProfile::Manual)
}


/// Added to a port refusal that ends setup before the plan is shown.
const SERVER_NOTHING_CHANGED: &str =
    "Nothing was changed. Choose a free port with: eva setup --server --port <PORT>";
/// Added to a port refusal after setup itself was applied.
const SERVER_STILL_LOCAL: &str = "Setup itself is done, but Eva still listens where it did before. Choose a free port with: eva setup --server --port <PORT>";
const SERVER_SKIPPED: &str = "Setup did not finish, so Eva's listening address was not changed and no link was made. Fix what is listed above and run `eva setup --server` again.";
/// How long setup waits for the restarted Eva to answer: it asks, and waits a second, this many
/// times.
const SERVER_ANSWER_WAITS: u32 = 30;
const SERVER_ANSWER_EVERY: Duration = Duration::from_secs(1);

/// What `eva setup --server` needs from the machine besides the [`SetupHost`]: health checks,
/// waiting, the daemon's pairing requests and where to print. Tests stand in for all of it.
pub(crate) struct ServerSide<'a> {
    pub(crate) runtime: &'a dyn ServiceRuntime,
    pub(crate) api: &'a dyn PhoneApi,
    /// Waits between health checks after the restart.
    pub(crate) answer_pause: &'a dyn Pause,
    /// Starts the clock of the one-time link, when the link is shown.
    pub(crate) link_pause: &'a dyn Fn() -> Box<dyn Pause>,
    pub(crate) started_by_eva: bool,
    pub(crate) out: &'a mut dyn Write,
    pub(crate) err: &'a mut dyn Write,
}

/// `--server [--port <PORT>]` and what carries it out.
pub(crate) struct ServerAsk<'a> {
    pub(crate) port: Option<u16>,
    pub(crate) side: ServerSide<'a>,
}

/// The daemon's pairing requests, connected at the first one: Eva is restarted before that, and
/// its local socket is looked up afterwards.
#[derive(Default)]
struct LazyApi(std::cell::OnceCell<RealApi>);

impl PhoneApi for LazyApi {
    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, DaemonError> {
        self.0.get_or_init(RealApi::new).call(method, path, body)
    }
}

/// What `--server` will do, worked out together with the setup plan and before anything changes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ServerPlan {
    port: u16,
    /// `0.0.0.0:<port>`.
    bind: String,
    /// This install has a start-up unit, or setup is about to install one, so Eva can be
    /// restarted. Without one, setup names the command that starts Eva by hand.
    will_restart: bool,
    /// The command that starts Eva by hand.
    manual_start: String,
    /// The command to get a link from the same install, even in a new terminal.
    connect: String,
}

impl ServerPlan {
    /// The `server` part of the JSON output while nothing was changed (a dry run, a "no").
    fn not_applied(&self) -> ServerJson {
        ServerJson {
            bind: self.bind.clone(),
            port: self.port,
            applied: false,
            restarted: false,
            next_commands: self.next_commands(self.will_restart),
            problem: None,
        }
    }

    /// `eva connect`, after the command that starts Eva when nothing restarts it.
    fn next_commands(&self, restarted: bool) -> Vec<String> {
        let mut commands = Vec::new();
        if !restarted {
            commands.push(self.manual_start.clone());
        }
        commands.push(self.connect.clone());
        commands
    }

    /// The lines under the setup plan: what changes, and what that means for who can reach Eva.
    fn lines(&self) -> Vec<String> {
        let then = if self.will_restart {
            "Eva is restarted for that. Setup then prints a one-time link to open in the browser on your other computer."
        } else {
            "No start-up unit is there to restart Eva, so setup prints the command that starts it; `eva connect` then prints a one-time link for the browser on your other computer."
        };
        vec![
            format!(
                "Server: Eva will listen on every network address of this computer ({}), not only on the computer itself.",
                self.bind
            ),
            format!("        {then}"),
            "        Anyone who can reach that port still needs the sign-in token or a one-time link. Plain http:// on a home network is not encrypted.".to_string(),
        ]
    }
}

fn print_server_plan(
    plan: Option<&ServerPlan>,
    server: Option<&mut ServerAsk<'_>>,
) -> io::Result<()> {
    if let (Some(plan), Some(ask)) = (plan, server) {
        for line in plan.lines() {
            writeln!(ask.side.out, "{line}")?;
        }
    }
    Ok(())
}

/// Why Eva cannot listen on the network on `port`: something that is not this install's own Eva
/// already listens there. `None` when the port is free, or held by this Eva (which is restarted,
/// or started again by hand, on the same port).
fn server_port_problem(
    host: &dyn SetupHost,
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
    port: u16,
) -> Option<String> {
    // Both are asked: some systems let a program take every address of a port while another
    // one already listens on the same port of the computer itself.
    if host.is_port_free("0.0.0.0", port) && host.is_port_free("127.0.0.1", port) {
        return None;
    }
    let config_present = host.exists(&data_dir.join(CONFIG_FILE_NAME));
    let holder = match check_daemon_identity(
        runtime.probe_health(&answer_host(data_dir, port), port),
        data_dir,
        config_present,
    ) {
        DaemonIdentity::ThisCopy(_) => return None,
        DaemonIdentity::OtherCopy { .. } => "another copy of Eva",
        DaemonIdentity::NotRunning(_) => "another program",
    };
    Some(format!(
        "Port {port} is used by {holder} on this computer, so Eva cannot listen on the network there."
    ))
}

/// Where this install's Eva is asked whether it answers on `port`: the address in `eva.toml` when
/// that names this port, else the computer itself.
fn answer_host(data_dir: &Path, port: u16) -> String {
    crate::open_cmd::read_configured_bind_if_present(data_dir)
        .ok()
        .flatten()
        .and_then(|bind| crate::open_cmd::resolve_app_address(&bind).ok())
        .filter(|(_, configured_port, _)| *configured_port == port)
        .map(|(host, _, _)| host)
        .unwrap_or_else(|| "127.0.0.1".to_string())
}

/// The port (`--port`, else the one setup is about to write, else the one in `eva.toml`), checked
/// against what already listens on this computer, and whether Eva can be restarted afterwards.
/// An error is the whole sentence to show; nothing was changed when it is returned.
fn plan_server(
    host: &dyn SetupHost,
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
    daemon_bin: &Path,
    plan: &SetupPlan,
    port_arg: Option<u16>,
) -> Result<ServerPlan, String> {
    let about_to_write = plan.steps.iter().find_map(|step| match &step.action {
        StepAction::WriteDefaultConfig { port, .. } => Some(*port),
        StepAction::UpdateConfig { port: Some(port), .. } => Some(*port),
        _ => None,
    });
    let port = match port_arg.or(about_to_write) {
        Some(port) => port,
        None => crate::serve_cmd::plan_lan_bind(data_dir, None)?.port,
    };
    if let Some(problem) = server_port_problem(host, runtime, data_dir, port) {
        return Err(format!("{problem} {SERVER_NOTHING_CHANGED}"));
    }
    let will_install = plan.steps.iter().any(|step| {
        !step.skipped
            && !step.note
            && !step.done
            && matches!(
                step.action,
                StepAction::InstallAutoStart { .. } | StepAction::InstallWindowsTask { .. }
            )
    });
    Ok(ServerPlan {
        port,
        bind: format!("0.0.0.0:{port}"),
        will_restart: will_install || is_autostart_registered_for(host, data_dir),
        manual_start: manual_start_command(host.platform(), &host.home_dir(), data_dir, daemon_bin),
        connect: eva_cli_command(host.platform(), &host.home_dir(), data_dir, "connect"),
    })
}

/// The last part of `eva setup --server`, after setup itself was applied: write the network
/// address to `eva.toml`, restart Eva, wait until it answers, then hand over to `eva connect`
/// (links, the code, waiting for the browser). With `json` nothing is printed here and no link is
/// made; the returned part goes into setup's one JSON document.
fn finish_server(
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: &Path,
    plan: &ServerPlan,
    json: bool,
    side: ServerSide<'_>,
) -> io::Result<(ServerJson, ExitCode)> {
    let ServerSide {
        runtime,
        api,
        answer_pause,
        link_pause,
        started_by_eva,
        out,
        err,
    } = side;
    let mut report = plan.not_applied();
    // What ends this part early: said on the error stream, or in the JSON document.
    let mut stop = |report: &mut ServerJson, problem: String, code: u8| -> io::Result<ExitCode> {
        if !json {
            writeln!(err, "{problem}")?;
        }
        report.problem = Some(problem);
        Ok(ExitCode::from(code))
    };

    // Setup itself ran in between; look once more before the address is written.
    if let Some(problem) = server_port_problem(host, runtime, data_dir, plan.port) {
        let code = stop(&mut report, format!("{problem} {SERVER_STILL_LOCAL}"), 1)?;
        return Ok((report, code));
    }
    let applied = match crate::serve_cmd::apply_lan_bind(data_dir, Some(plan.port), false) {
        Ok(applied) => applied,
        Err(msg) => {
            let code = stop(&mut report, msg, 1)?;
            return Ok((report, code));
        }
    };
    report.applied = true;
    if !json {
        writeln!(out)?;
        if applied.current_bind == applied.proposed_bind {
            writeln!(
                out,
                "Server: Eva's listening address in {} already is {}.",
                applied.config_path.display(),
                applied.proposed_bind
            )?;
        } else {
            writeln!(
                out,
                "Server: Eva's listening address in {} is now {} (it was {}).",
                applied.config_path.display(),
                applied.proposed_bind,
                applied.current_bind
            )?;
        }
    }

    if !is_autostart_registered_for(host, data_dir) {
        report.next_commands = plan.next_commands(false);
        if !json {
            writeln!(
                out,
                "No start-up unit is registered for this install, so Eva was not restarted. Start it by hand (stop it first if it is running), then ask for the one-time link:"
            )?;
            for (index, command) in report.next_commands.iter().enumerate() {
                if host.platform() == Platform::Windows && index == 1 {
                    writeln!(out, "{SECOND_POWERSHELL}")?;
                }
                writeln!(out, "  {command}")?;
            }
        }
        return Ok((report, ExitCode::SUCCESS));
    }

    match system_service_restart_for(host, data_dir, Some(daemon_bin)) {
        Ok(msg) => {
            if !json {
                writeln!(out, "{msg}")?;
                out.flush()?;
            }
        }
        Err(msg) => {
            let restart = eva_cli_command(
                host.platform(),
                &host.home_dir(),
                data_dir,
                "service restart",
            );
            report.next_commands = vec![restart.clone(), plan.connect.clone()];
            let code = stop(
                &mut report,
                format!("Could not restart Eva's service: {msg} When Eva runs again (`{restart}`), ask for the one-time link with `{}`.", plan.connect),
                1,
            )?;
            return Ok((report, code));
        }
    }

    let mut waited = 0;
    loop {
        match check_daemon_identity(runtime.probe_health("127.0.0.1", plan.port), data_dir, true) {
            DaemonIdentity::ThisCopy(_) => break,
            DaemonIdentity::OtherCopy { .. } => {
                let code = stop(
                    &mut report,
                    format!(
                        "After the restart another copy of Eva, with a different data folder, answers on port {} instead of this one. No link was made.",
                        plan.port
                    ),
                    1,
                )?;
                return Ok((report, code));
            }
            DaemonIdentity::NotRunning(_) => {}
        }
        if waited >= SERVER_ANSWER_WAITS {
            let logs = eva_cli_command(host.platform(), &host.home_dir(), data_dir, "service logs");
            report.next_commands = vec![logs.clone(), plan.connect.clone()];
            let code = stop(
                &mut report,
                format!(
                    "Eva was restarted but did not answer on port {} within {} seconds. Look at its log with `{logs}`; when Eva answers, ask for the one-time link with `{}`.",
                    plan.port,
                    SERVER_ANSWER_EVERY.as_secs() * u64::from(SERVER_ANSWER_WAITS),
                    plan.connect
                ),
                1,
            )?;
            return Ok((report, code));
        }
        if !answer_pause.pause(SERVER_ANSWER_EVERY) {
            let code = stop(
                &mut report,
                format!("Stopped waiting for Eva to answer. When it does, ask for the one-time link with `{}`.", plan.connect),
                130,
            )?;
            return Ok((report, code));
        }
        waited += 1;
    }
    report.restarted = true;
    report.next_commands = plan.next_commands(true);
    if json {
        return Ok((report, ExitCode::SUCCESS));
    }

    // From here on it is `eva connect`: the links, the code, and waiting for the browser.
    writeln!(out)?;
    let args = ConnectArgs {
        urls: Vec::new(),
        no_wait: false,
    };
    let look = Look {
        color: false,
        json: false,
    };
    let pause = link_pause();
    let code = run_connect_with(api, pause.as_ref(), args, look, started_by_eva, out, err)?;
    Ok((report, code))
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

    if will_delete_data {
        crate::chatgpt_cmd::sign_out_of_all(data_dir);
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

/// A failed setup step leaves the previous level in force, even after a confirmed choice.
fn setup_work_level(
    data_dir: &Path,
    requested: WorkLevel,
    report: &ApplyReport,
) -> Result<WorkLevel, String> {
    if !report.all_ok() {
        return Ok(eva_worklevel::current_level(data_dir));
    }
    eva_worklevel::set(data_dir, requested, SetFrom::Setup).map_err(|e| e.to_string())?;
    Ok(requested)
}

/// Decide the safety level setup sets: `--level` if given; otherwise a question at a terminal; with
/// `--yes`, `--json`, `--dry-run` or no terminal, the level already chosen on this computer, or
/// the usual one for this computer when none was ever chosen. Turbo needs the typed phrase and is never set with `--yes`.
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
    // An agent that runs setup raises nothing by that.
    let usual = if eva_worklevel::started_by_eva() { WorkLevel::Safe } else { eva_worklevel::usual(data_dir) };
    let chosen = match level_arg {
        Some(raw) => WorkLevel::parse(raw)?,
        None if yes || json || dry_run || !is_tty => current.unwrap_or(usual),
        None => ask_work_level(reader, current.unwrap_or(usual))?,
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

const LEVEL_QUESTION: &str = "How much may Eva do on this computer without asking?";
const NO_LEVEL: &str = "No level was chosen; setup made no changes.";

/// The setup question as a list. `None` where a list cannot be drawn: then it is asked in lines.
fn pick_work_level(data_dir: &Path) -> io::Result<Result<Option<WorkLevel>, String>> {
    let (_raw, mut screen, _) = crate::chat::open_terminal(false)?;
    if screen.motion() == eva_tui::Motion::Words {
        return Ok(Ok(None));
    }
    let now = eva_worklevel::read(data_dir).ok().filter(|kept| kept.set_at.is_some()).map(|kept| kept.level);
    let level = level_from_list(&mut screen, now.unwrap_or_else(|| eva_worklevel::usual(data_dir)))?;
    if let Some(level) = level {
        screen.say(&format!("Safety level: {}. You can change it later with eva level.", level.title()), eva_tui::Paint::dim)?;
    }
    screen.close()?;
    Ok(level.map(Some).ok_or_else(|| NO_LEVEL.to_string()))
}

fn level_from_list<K: eva_tui::Keys, W: Write>(screen: &mut eva_tui::Screen<K, W>, now: WorkLevel) -> io::Result<Option<WorkLevel>> {
    let items = WorkLevel::ALL.iter().map(|level| eva_tui::Item::new(level.title(), level.tagline())).collect();
    let at = WorkLevel::ALL.iter().position(|level| *level == now).unwrap_or(0);
    let chosen = screen.pick(LEVEL_QUESTION, eva_tui::Picker::new(items, at), false)?.made();
    Ok(chosen.map(|chosen| WorkLevel::ALL[chosen[0]]))
}

/// The same question in lines: three levels, two lines each, Enter keeps the default.
fn ask_work_level<R: BufRead>(reader: &mut R, default: WorkLevel) -> Result<WorkLevel, String> {
    let w = |line: &str| out_line(line).map_err(|e| e.to_string());
    w(LEVEL_QUESTION)?;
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
    Err(NO_LEVEL.to_string())
}

fn print_work_level_line(level: WorkLevel) -> io::Result<()> {
    out_line(&format!(
        "Safety level: {} — {} (change it later with `eva level`)",
        level.title(),
        level.tagline()
    ))
}

fn print_harness_options(
    plan: &SetupPlan,
    selected: ChatEngineChoice,
    style: &Style,
) -> io::Result<()> {
    // With only Eva's own agent there is nothing to choose.
    if plan.freehand.is_none() && selected == ChatEngineChoice::Harness {
        return Ok(());
    }
    out_line("Who answers in Chat (choose with `--harness harness|freehand`):")?;
    for opt in &plan.harnesses {
        let mut tags = Vec::new();
        if opt.id == selected.as_str() {
            tags.push("selected");
        }
        if opt.recommended {
            tags.push("recommended");
        }
        if opt.available {
            tags.push("ready");
        } else {
            tags.push("not installed");
        }
        let badge = if opt.id == selected.as_str() {
            style.green(&format!("[{}]", tags.join(", ")))
        } else {
            style.dim(&format!("[{}]", tags.join(", ")))
        };
        out_line(&format!("  - {} ({}) {badge}", opt.label, opt.id))?;
        if let Some(ref detail) = opt.detail {
            out_line(&format!("      {}", style.dim(detail)))?;
        }
    }
    if selected == ChatEngineChoice::Freehand || plan.freehand.as_ref().is_some_and(|f| f.ready) {
        out_line(&format!(
            "  {}",
            style.dim("Tip: run `eva freehand setup` to install Eva skills, hooks, and MCP tools for FreeHand.")
        ))?;
    }
    Ok(())
}

fn setup_permissions(platform: Platform) -> &'static str {
    match platform {
        Platform::Windows => "If Windows Security blocks a write, look in its Protection history before you allow Eva's program. Eva needs no firewall rule on this computer.",
        Platform::MacOs => "macOS asks by itself the first time Eva opens a folder such as Documents. You can change the answer in System Settings → Privacy & Security → Files & Folders.",
        Platform::Linux => "Eva runs as your own user and can reach the folders that you can.",
    }
}

fn print_permissions(platform: Platform) -> io::Result<()> {
    out_line(setup_permissions(platform))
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
        crate::by_window::out_row(&format!("{}. {} {}", i + 1, mark, step.description))?;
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

    pub(super) struct NoopSetupBatteries;

    impl SetupBatteries for NoopSetupBatteries {
        fn list(&self, _data: &Path) -> Vec<crate::batteries::Battery> {
            Vec::new()
        }
        fn install_profile(
            &self,
            _data: &Path,
            _plan: &BatteriesProfilePlan,
            _note: &mut dyn FnMut(&str),
        ) -> Result<Vec<BatteryOutcome>, String> {
            Ok(Vec::new())
        }
    }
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
        /// Every command setup asked for, in order. None is run.
        commands: Mutex<Vec<String>>,
        /// Ports something already listens on.
        busy_ports: Vec<u16>,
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
                commands: Mutex::new(Vec::new()),
                busy_ports: Vec::new(),
                _dir: dir,
            }
        }

        fn commands(&self) -> Vec<String> {
            self.commands.lock().unwrap().clone()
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
        fn run_command(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
            self.commands
                .lock()
                .unwrap()
                .push(format!("{program} {}", args.join(" ")));
            Ok(CommandOutput::ok())
        }
        fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String> {
            for (i, b) in buf.iter_mut().enumerate() {
                *b = (i as u8).wrapping_add(0x42);
            }
            Ok(())
        }
        fn is_port_free(&self, _host: &str, port: u16) -> bool {
            !self.busy_ports.contains(&port)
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

    #[test]
    fn the_server_in_evas_own_settings_is_looked_at_first() {
        let folder = tempfile::tempdir().unwrap();
        assert!(own_servers(folder.path()).is_empty(), "no settings");
        let lane = |on: bool, address: &str| format!("[[lanes]]\nid = \"x\"\nenabled = {on}\nbase_url = \"{address}\"\n");
        let settings = [(true, "http://127.0.0.1:9731/v1"), (false, "http://127.0.0.1:9732/v1"), (true, "https://models.example.com/v1"), (true, "http://localhost:9733")].map(|(on, address)| lane(on, address)).concat();
        fs::write(folder.path().join(eva_setup::CONFIG_FILE_NAME), settings).unwrap();
        assert_eq!(own_servers(folder.path()), ["http://127.0.0.1:9731/v1", "http://localhost:9733"]);

        let server = |base: &str, label: &str| -> eva_endpoints::DescribedEndpoint {
            serde_json::from_value(serde_json::json!({"base": base, "kind": "openai", "label": label, "auth": "none", "models": [], "protocols": {}, "compat": {}, "warnings": [], "connection_id": ""})).unwrap()
        };
        let mut found = ScanResult { endpoints: vec![server("http://127.0.0.1:1234", "found"), server("http://127.0.0.1:9731", "found")], hints: Vec::new() };
        known_first(vec![server("http://127.0.0.1:9731", "known")], &mut found);
        let order: Vec<_> = found.endpoints.iter().map(|one| (one.base.as_str(), one.label.as_str())).collect();
        assert_eq!(order, [("http://127.0.0.1:9731", "known"), ("http://127.0.0.1:1234", "found")]);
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
    fn failed_task_registration_keeps_and_reports_the_previous_level() {
        let dir = TempDir::new("level-after-failure");
        let report = ApplyReport {
            results: vec![eva_setup::StepResult {
                id: StepId::AutoStart,
                description: "Register the sign-in task.".into(),
                outcome: StepOutcome::Failed,
                detail: "Access is denied.".into(),
                doctor_rows: None,
            }],
        };
        let selected = WorkLevel::Turbo;
        assert_eq!(
            setup_work_level(&dir.0, selected, &report).unwrap(),
            WorkLevel::Safe
        );
        assert!(!eva_worklevel::level_path(&dir.0).exists());

        eva_worklevel::set(&dir.0, WorkLevel::Balanced, SetFrom::Setup).unwrap();
        let before = eva_worklevel::history(&dir.0, 5);
        assert_eq!(
            setup_work_level(&dir.0, selected, &report).unwrap(),
            WorkLevel::Balanced
        );
        assert_eq!(eva_worklevel::current_level(&dir.0), WorkLevel::Balanced);
        assert_eq!(eva_worklevel::history(&dir.0, 5), before);
    }

    #[test]
    fn setup_sets_the_work_level_and_never_turbo_with_yes() {
        let host = FakeHost::new("work-level");
        let data_dir = host.home.join(".eva-runtime");
        let bin = PathBuf::from("/usr/local/bin/eva-d");
        let style = Style { color: false };
        let mut empty = Cursor::new(b"");

        // --yes without --level on a computer that never had Eva: Balanced, recorded as setup.
        let code = run_install(
            &host, &data_dir, &bin, true, false, true, None, None, false, &mut empty, false, &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let c = eva_worklevel::read(&data_dir).unwrap();
        assert_eq!(c.level, WorkLevel::Balanced);
        assert_eq!(c.set_from, Some(SetFrom::Setup));

        // An Eva that was used before nobody chose a level keeps Safe.
        fs::remove_file(eva_worklevel::level_path(&data_dir)).unwrap();
        let code = run_install(
            &host, &data_dir, &bin, true, false, true, None, None, false, &mut empty, false, &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(eva_worklevel::read(&data_dir).unwrap().level, WorkLevel::Safe);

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

        // This test program is not on the PATH, so the commands name it with its whole path.
        let eva = shell_quote(Platform::Linux, &env::current_exe().unwrap().to_string_lossy());
        assert_eq!(
            next_commands_for(true, Platform::Linux, home, &default_data, daemon_bin),
            vec![format!("{eva} service start"), format!("{eva} open"), format!("{eva} doctor")]
        );
        // Only a Mac starts Eva while it registers her.
        assert!(next_commands_for(true, Platform::MacOs, home, &default_data, daemon_bin)[0].ends_with(" open"));
        for platform in [Platform::Linux, Platform::Windows] {
            for registered in [true, false] {
                assert!(!closing_line(registered, platform).contains("is running"));
            }
        }
        assert_eq!(
            next_commands_for(false, Platform::Linux, home, &default_data, daemon_bin),
            vec!["/home/user/.local/bin/eva-d".to_string(), format!("{eva} open"), format!("{eva} doctor")]
        );
        // Without its data folder, `eva open` would open the other Eva on this computer.
        assert_eq!(
            next_commands_for(false, Platform::Linux, home, custom_data, daemon_bin),
            vec![
                "EVA_HOME=/tmp/eva-custom /home/user/.local/bin/eva-d".to_string(),
                format!("EVA_HOME=/tmp/eva-custom {eva} open"),
                format!("EVA_HOME=/tmp/eva-custom {eva} doctor"),
            ]
        );
        assert_eq!(
            eva_cli_command(Platform::Linux, home, &default_data, "setup"),
            format!("{eva} setup")
        );
        assert_eq!(
            eva_cli_command(Platform::Linux, home, custom_data, "setup"),
            format!("EVA_HOME=/tmp/eva-custom {eva} setup")
        );

        let win_home = Path::new(r"C:\Users\demo");
        let win_custom = Path::new(r"C:\Users\demo\.eva");
        let win_bin = Path::new(r"C:\Users\demo\AppData\Local\Programs\Eva\eva-d.exe");
        let cli = shell_quote(
            Platform::Windows,
            &env::current_exe().unwrap().to_string_lossy(),
        );
        let prefix = format!(r"$env:EVA_HOME='C:\Users\demo\.eva'; & {cli}");
        assert_eq!(
            next_commands_for(false, Platform::Windows, win_home, win_custom, win_bin),
            vec![
                r"$env:EVA_HOME='C:\Users\demo\.eva'; & 'C:\Users\demo\AppData\Local\Programs\Eva\eva-d.exe'".to_string(),
                format!("{prefix} open"),
                format!("{prefix} doctor"),
            ]
        );
        assert_eq!(
            next_commands_for(true, Platform::Windows, win_home, win_custom, win_bin),
            vec![
                format!("{prefix} service start"),
                format!("{prefix} open"),
                format!("{prefix} doctor")
            ]
        );
        assert_eq!(
            eva_cli_command(Platform::Windows, win_home, win_custom, "setup"),
            format!("{prefix} setup")
        );

        let style = Style { color: false };
        let left_out = format_step_result(4, StepOutcome::Skipped, "Not requested.", &style);
        assert!(left_out.contains("[left out]"), "line was: {left_out}");
        let note = format_step_result(5, StepOutcome::Note, "No local model server.", &style);
        assert!(note.contains("[note]"), "line was: {note}");
    }

    #[test]
    fn a_program_on_the_path_is_called_by_its_name() {
        let here = tempfile::tempdir().unwrap();
        let exe = here.path().join("eva");
        fs::write(&exe, "").unwrap();
        let name = |on_path| own_name(Platform::Linux, Some(exe.clone()), on_path);
        assert_eq!(name(Some(exe.clone())), "eva");
        assert_eq!(name(None), shell_quote(Platform::Linux, &exe.display().to_string()));
        assert_ne!(name(Some("/usr/bin/eva".into())), "eva", "another Eva is first on the PATH");
    }

    #[test]
    fn powershell_start_quotes_paths_and_escapes_straight_and_curly_apostrophes() {
        let home = Path::new(r"C:\Users\demo");
        let bin = Path::new(r"C:\Apps & Tools\Eva's (local)\eva-d.exe");
        let custom = Path::new(r"C:\Data\Demo’s $cache; 'files'");
        assert_eq!(
            manual_start_command(Platform::Windows, home, custom, bin),
            r"$env:EVA_HOME='C:\Data\Demo’’s $cache; ''files'''; & 'C:\Apps & Tools\Eva''s (local)\eva-d.exe'"
        );
        let default_dir = home.join(".eva-runtime");
        assert_eq!(
            manual_start_command(Platform::Windows, home, &default_dir, bin),
            format!(
                r"$env:EVA_HOME='{}'; & 'C:\Apps & Tools\Eva''s (local)\eva-d.exe'",
                default_dir.display()
            )
        );
    }

    #[cfg(windows)]
    #[test]
    fn powershell_commands_pin_a_relative_home_to_the_setup_directory() {
        let relative = Path::new("demo's workspace").join("eva data");
        let resolved = env::current_dir().unwrap().join(&relative);
        let quoted = eva_machines::win_quote(&resolved.to_string_lossy()).unwrap();
        let prefix = format!("$env:EVA_HOME={quoted}; & ");
        let home = Path::new(r"C:\Users\demo");
        let bin = Path::new(r"C:\Program Files\Eva\eva-d.exe");
        for registered in [true, false] {
            let commands = next_commands_for(registered, Platform::Windows, home, &relative, bin);
            assert!(
                commands.iter().all(|cmd| cmd.starts_with(&prefix)),
                "{commands:?}"
            );
        }
        let retry = eva_cli_command(Platform::Windows, home, &relative, "setup");
        assert!(retry.starts_with(&prefix), "{retry}");
    }

    // ---- `eva setup --server` -------------------------------------------------------------

    /// How setup writes an `eva` command here: this test program is not the `eva` on the PATH.
    fn eva(args: &str) -> String {
        eva_cli_command(Platform::Linux, Path::new("/home/user"), Path::new("/home/user/.eva-runtime"), args)
    }

    use crate::phone_cmd::fakes::{FakeApi, FakePause};
    use crate::phone_cmd::PAIR_PATH;
    use crate::service_cmd::{HealthInfo, HealthStatus, ProcessIdentity};
    use serde_json::json;
    use std::collections::VecDeque;

    const CODE: &str = "0123456789abcdef0123456789abcdef";
    const RESTART: &str = "systemctl --user restart eva-d.service";

    /// Answers health checks from a list, then with `then`, and remembers what was asked.
    struct FakeRuntime {
        first: RefCell<VecDeque<HealthStatus>>,
        then: HealthStatus,
        asked: RefCell<Vec<(String, u16)>>,
    }

    impl FakeRuntime {
        fn silent() -> Self {
            Self {
                first: RefCell::new(VecDeque::new()),
                then: HealthStatus::NotAnswering("connection refused".to_string()),
                asked: RefCell::new(Vec::new()),
            }
        }

        /// This install's Eva answers, after `misses` checks that nothing answers.
        fn answering(data_dir: &Path, misses: usize) -> Self {
            let miss = HealthStatus::NotAnswering("connection refused".to_string());
            Self {
                first: RefCell::new(std::iter::repeat(miss).take(misses).collect()),
                then: HealthStatus::Answering(HealthInfo {
                    version: Some("0.11.3".to_string()),
                    started_at: None,
                    status: Some("ok".to_string()),
                    data_dir: Some(data_dir.display().to_string()),
                }),
                asked: RefCell::new(Vec::new()),
            }
        }
    }

    impl ServiceRuntime for FakeRuntime {
        fn probe_health(&self, host: &str, port: u16) -> HealthStatus {
            self.asked.borrow_mut().push((host.to_string(), port));
            self.first
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| self.then.clone())
        }
        fn verify_eva_d_pid(&self, _pid: u32) -> ProcessIdentity {
            ProcessIdentity::NotRunning
        }
        fn start_again(&self, _stopped: u32) -> Result<(), String> {
            Ok(())
        }
        fn terminate_pid(&self, _pid: u32) -> Result<(), String> {
            Err("the tests stop nothing".to_string())
        }
        fn follow_system_logs(
            &self,
            _platform: Platform,
            _unit_name: Option<&str>,
            _lines: usize,
        ) -> io::Result<ExitCode> {
            Ok(ExitCode::SUCCESS)
        }
        fn follow_log_file(&self, _log_path: &Path, _lines: usize) -> io::Result<ExitCode> {
            Ok(ExitCode::SUCCESS)
        }
    }

    /// What the daemon answers to `eva connect`: nothing connected before, a code for two
    /// addresses on `port`, then a browser that connects.
    fn browser_connects(port: u16) -> FakeApi {
        let urls = [
            format!("http://192.168.1.20:{port}"),
            format!("http://100.64.0.10:{port}"),
        ];
        FakeApi::with(vec![
            Ok(json!({ "waiting": false, "last_claim": null })),
            Ok(json!({
                "code": CODE,
                "for": "browser",
                "urls": urls,
                "ttl_seconds": 600,
                "listening": { "bind": format!("0.0.0.0:{port}"), "loopback_only": false },
                "notes": [eva_pair::HTTP_NOTE],
            })),
            Ok(json!({ "waiting": true, "waiting_for": "browser", "last_claim": null })),
            Ok(json!({
                "waiting": false,
                "last_claim": { "device_name": "Firefox on Linux", "kind": "browser" },
            })),
        ])
    }

    struct ServerRun {
        code: ExitCode,
        out: String,
        err: String,
    }

    /// One `eva setup [--server]` against fakes. `server` is `Some(port)` for `--server
    /// [--port]`; `flags` are (`--dry-run`, `--no-autostart`, `--json`, started by Eva).
    fn setup_server(
        host: &FakeHost,
        runtime: &FakeRuntime,
        api: &FakeApi,
        server: Option<Option<u16>>,
        flags: (bool, bool, bool, bool),
    ) -> ServerRun {
        let (dry_run, no_autostart, json, started_by_eva) = flags;
        let data_dir = host.home.join(".eva-runtime");
        let bin = PathBuf::from("/usr/local/bin/eva-d");
        let style = Style { color: false };
        let mut empty = Cursor::new(b"");
        let answer_pause = FakePause::new();
        let link_pause = || -> Box<dyn Pause> { Box::new(FakePause::new()) };
        let mut out = Vec::new();
        let mut err = Vec::new();
        let ask = server.map(|port| ServerAsk {
            port,
            side: ServerSide {
                runtime,
                api,
                answer_pause: &answer_pause,
                link_pause: &link_pause,
                started_by_eva,
                out: &mut out,
                err: &mut err,
            },
        });
        let code = run_install_with(
            host,
            &data_dir,
            &bin,
            !dry_run,
            dry_run,
            no_autostart,
            None,
            None,
            None,
            None,
            false,
            started_by_eva,
            &mut empty,
            json,
            &style,
            ask,
            &NoopSetupBatteries,
        )
        .expect("setup ran");
        ServerRun {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
        }
    }

    fn config_of(host: &FakeHost) -> String {
        fs::read_to_string(host.home.join(".eva-runtime").join(CONFIG_FILE_NAME)).unwrap()
    }

    fn token_of(host: &FakeHost) -> String {
        let path = host.home.join(".eva-runtime").join(TOKEN_FILE_NAME);
        read_token_from_file(&path).unwrap()
    }

    #[test]
    fn server_flag_binds_restarts_and_ends_with_links() {
        let host = FakeHost::new("server-flag");
        let data_dir = host.home.join(".eva-runtime");
        // Eva needs two checks before it answers after the restart.
        let runtime = FakeRuntime::answering(&data_dir, 2);
        let api = browser_connects(4310);

        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(None),
            (false, false, false, false),
        );
        assert_eq!(r.code, ExitCode::SUCCESS, "{}{}", r.out, r.err);

        // The address is written, and nothing else in the file changes.
        let cfg = config_of(&host);
        assert!(cfg.contains("bind = \"0.0.0.0:4310\""), "{cfg}");
        assert!(!cfg.contains("127.0.0.1:4310"), "{cfg}");
        assert!(cfg.contains("[[lanes]]"));

        // Eva is restarted once, after the unit was installed, and asked until it answers.
        let commands = host.commands();
        assert_eq!(
            commands,
            vec![
                "systemctl --user daemon-reload".to_string(),
                "systemctl --user enable eva-d.service".to_string(),
                RESTART.to_string(),
            ]
        );
        assert_eq!(
            *runtime.asked.borrow(),
            vec![("127.0.0.1".to_string(), 4310); 3],
            "asked until Eva answered, and no more"
        );

        // The plan said so before anything changed, and the run ends as `eva connect` does.
        let config_path = data_dir.join(CONFIG_FILE_NAME);
        assert_eq!(
            r.out,
            format!(
                "\
Server: Eva will listen on every network address of this computer (0.0.0.0:4310), not only on the computer itself.
        Eva is restarted for that. Setup then prints a one-time link to open in the browser on your other computer.
        Anyone who can reach that port still needs the sign-in token or a one-time link. Plain http:// on a home network is not encrypted.

Server: Eva's listening address in {} is now 0.0.0.0:4310 (it was 127.0.0.1:4310).
Restarted eva-d.service via systemd.

Open one of these links in the browser on your other computer:

  Same network  http://192.168.1.20:4310/app/#pair={CODE}
  VPN           http://100.64.0.10:4310/app/#pair={CODE}

Or open Eva in that browser and paste this code into the sign-in box:
  {CODE}

The link and the code work once and for 10 minutes. Anyone who has them in that time can sign in.
Plain http:// on the home network is not encrypted. Use it only on a network you trust.
Waiting for the browser to connect (press Ctrl-C to stop)...
✓ Firefox on Linux is connected.
",
                config_path.display()
            )
        );
        assert!(r.err.is_empty(), "{}", r.err);
        assert!(
            !r.out.contains(&token_of(&host)),
            "the token is never printed"
        );

        // The pairing is the one `eva connect` starts: for a browser, after the restart.
        let calls = api.calls.borrow();
        assert_eq!(
            (calls[0].0.as_str(), calls[0].1.as_str()),
            ("GET", PAIR_PATH)
        );
        assert_eq!(
            (calls[1].0.as_str(), calls[1].1.as_str()),
            ("POST", PAIR_PATH)
        );
        assert_eq!(calls[1].2, Some(json!({ "for": "browser" })));
        assert_eq!(calls.len(), 4);
    }

    #[test]
    fn server_dry_run_changes_nothing() {
        let host = FakeHost::new("server-dry-run");
        let data_dir = host.home.join(".eva-runtime");
        let runtime = FakeRuntime::answering(&data_dir, 0);
        let api = browser_connects(4555);

        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(Some(4555)),
            (true, false, false, false),
        );
        assert_eq!(r.code, ExitCode::SUCCESS);
        // The plan names the address, the restart, the link, and who can get in.
        assert!(r.out.starts_with(
            "Server: Eva will listen on every network address of this computer (0.0.0.0:4555)"
        ));
        assert!(r.out.contains("Eva is restarted for that."), "{}", r.out);
        assert!(r.out.contains("one-time link"), "{}", r.out);
        assert!(
            r.out
                .contains("still needs the sign-in token or a one-time link")
                && r.out.contains("not encrypted"),
            "{}",
            r.out
        );
        assert_eq!(
            r.out.lines().count(),
            3,
            "the plan and nothing after it: {}",
            r.out
        );
        // Nothing is written, run, restarted or paired.
        assert!(!data_dir.exists());
        assert!(!host.home.join(".config").exists(), "no start-up unit");
        assert!(host.commands().is_empty(), "{:?}", host.commands());
        assert!(api.calls.borrow().is_empty());
        assert!(runtime.asked.borrow().is_empty());

        // The same on an install that exists: the dry run leaves its files as they are.
        setup_server(&host, &runtime, &api, None, (false, false, false, false));
        let (cfg, commands) = (config_of(&host), host.commands());
        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(None),
            (true, false, false, false),
        );
        assert_eq!(r.code, ExitCode::SUCCESS);
        assert_eq!(config_of(&host), cfg);
        assert_eq!(host.commands(), commands);
        assert!(api.calls.borrow().is_empty());
    }

    #[test]
    fn setup_without_server_is_unchanged() {
        let host = FakeHost::new("no-server");
        let data_dir = host.home.join(".eva-runtime");
        let runtime = FakeRuntime::answering(&data_dir, 0);
        let api = browser_connects(4310);

        let r = setup_server(&host, &runtime, &api, None, (false, false, false, false));
        assert_eq!(r.code, ExitCode::SUCCESS);
        // Eva keeps listening on the computer itself, is not restarted, and no link is made.
        let cfg = config_of(&host);
        assert!(cfg.contains("bind = \"127.0.0.1:4310\""), "{cfg}");
        assert!(!cfg.contains("0.0.0.0"), "{cfg}");
        assert_eq!(
            host.commands(),
            vec![
                "systemctl --user daemon-reload".to_string(),
                "systemctl --user enable eva-d.service".to_string(),
            ]
        );
        assert!(api.calls.borrow().is_empty());
        assert!(runtime.asked.borrow().is_empty());
        assert!(r.out.is_empty() && r.err.is_empty());

        // The JSON document has no `server` part unless --server was given.
        let plain = SetupJsonOutput {
            dry_run: true,
            applied: false,
            ok: true,
            plan: plan_setup(&host, &SetupOptions::new(&data_dir, "/usr/local/bin/eva-d")),
            report: None,
            pack_plan: None,
            pack_report: None,
            attention: Vec::new(),
            token_path: String::new(),
            next_commands: Vec::new(),
            work_level: "safe",
            chat_engine: "harness",
            server: None,
            batteries: None,
        };
        let doc = serde_json::to_value(&plain).unwrap();
        assert!(doc.get("server").is_none(), "{doc}");
        assert!(doc.get("batteries").is_none(), "{doc}");
    }

    #[test]
    fn server_without_a_start_up_unit_binds_and_names_the_manual_start() {
        let host = FakeHost::new("server-no-autostart");
        let data_dir = host.home.join(".eva-runtime");
        let runtime = FakeRuntime::answering(&data_dir, 0);
        let api = browser_connects(4310);

        // --no-autostart: the address is written, nothing is restarted, no link is made.
        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(None),
            (false, true, false, false),
        );
        assert_eq!(r.code, ExitCode::SUCCESS, "{}{}", r.out, r.err);
        assert!(config_of(&host).contains("bind = \"0.0.0.0:4310\""));
        assert!(host.commands().is_empty(), "{:?}", host.commands());
        assert!(api.calls.borrow().is_empty());
        let config_path = data_dir.join(CONFIG_FILE_NAME);
        assert_eq!(
            r.out,
            format!(
                "\
Server: Eva will listen on every network address of this computer (0.0.0.0:4310), not only on the computer itself.
        No start-up unit is there to restart Eva, so setup prints the command that starts it; `eva connect` then prints a one-time link for the browser on your other computer.
        Anyone who can reach that port still needs the sign-in token or a one-time link. Plain http:// on a home network is not encrypted.

Server: Eva's listening address in {} is now 0.0.0.0:4310 (it was 127.0.0.1:4310).
No start-up unit is registered for this install, so Eva was not restarted. Start it by hand (stop it first if it is running), then ask for the one-time link:
  /usr/local/bin/eva-d
  {}
",
                config_path.display(),
                eva("connect")
            )
        );
        assert!(r.err.is_empty());
    }

    #[test]
    fn server_json_binds_and_restarts_without_pairing_or_the_token() {
        let host = FakeHost::new("server-json");
        let data_dir = host.home.join(".eva-runtime");
        let bin = PathBuf::from("/usr/local/bin/eva-d");
        let runtime = FakeRuntime::answering(&data_dir, 1);
        let api = browser_connects(4310);

        // The whole command with --json: bound and restarted, and the daemon is asked for no code.
        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(None),
            (false, false, true, false),
        );
        assert_eq!(r.code, ExitCode::SUCCESS);
        assert!(config_of(&host).contains("bind = \"0.0.0.0:4310\""));
        assert_eq!(host.commands().last().map(String::as_str), Some(RESTART));
        assert!(api.calls.borrow().is_empty(), "--json makes no link");
        assert!(
            r.out.is_empty() && r.err.is_empty(),
            "one JSON document, nothing beside it"
        );

        // The `server` part of that document, from the same step run again on this install.
        let plan = plan_setup(&host, &SetupOptions::new(&data_dir, &bin));
        let server_plan = plan_server(&host, &runtime, &data_dir, &bin, &plan, None).unwrap();
        assert_eq!(
            serde_json::to_value(server_plan.not_applied()).unwrap(),
            json!({
                "bind": "0.0.0.0:4310",
                "port": 4310,
                "applied": false,
                "restarted": false,
                "next_commands": [eva("connect")],
            }),
            "what a dry run reports"
        );
        let pause = FakePause::new();
        let link_pause = || -> Box<dyn Pause> { Box::new(FakePause::new()) };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let side = ServerSide {
            runtime: &runtime,
            api: &api,
            answer_pause: &pause,
            link_pause: &link_pause,
            started_by_eva: false,
            out: &mut out,
            err: &mut err,
        };
        let (server, code) =
            finish_server(&host, &data_dir, &bin, &server_plan, true, side).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let doc = serde_json::to_value(&server).unwrap();
        assert_eq!(
            doc,
            json!({
                "bind": "0.0.0.0:4310",
                "port": 4310,
                "applied": true,
                "restarted": true,
                "next_commands": [eva("connect")],
            })
        );
        assert!(
            !doc.to_string().contains(&token_of(&host)),
            "never the token"
        );
        assert!(out.is_empty() && err.is_empty());
        assert!(api.calls.borrow().is_empty());
    }

    #[test]
    fn server_on_an_install_that_exists_only_binds_restarts_and_connects() {
        let host = FakeHost::new("server-existing");
        let data_dir = host.home.join(".eva-runtime");
        let runtime = FakeRuntime::answering(&data_dir, 0);
        let api = browser_connects(4310);

        // An install made earlier by plain `eva setup`, with a setting of the person's own.
        setup_server(&host, &runtime, &api, None, (false, false, false, false));
        let config_path = data_dir.join(CONFIG_FILE_NAME);
        let before = format!("{}\n[notes]\nkeep_me = \"unchanged\"\n", config_of(&host));
        fs::write(&config_path, &before).unwrap();
        let token = token_of(&host);
        let unit = fs::read_to_string(eva_setup::systemd_unit_path(&host.home)).unwrap();
        let earlier = host.commands().len();

        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(None),
            (false, false, false, false),
        );
        assert_eq!(r.code, ExitCode::SUCCESS, "{}{}", r.out, r.err);
        // Setup's own steps find everything done; only the address changes, then the restart.
        assert_eq!(
            config_of(&host),
            before.replace("127.0.0.1:4310", "0.0.0.0:4310"),
            "one line of eva.toml changes"
        );
        assert_eq!(token_of(&host), token, "the sign-in token is kept");
        assert_eq!(
            fs::read_to_string(eva_setup::systemd_unit_path(&host.home)).unwrap(),
            unit
        );
        assert_eq!(host.commands()[earlier..], [RESTART.to_string()]);
        assert!(
            r.out.ends_with("✓ Firefox on Linux is connected.\n"),
            "{}",
            r.out
        );

        // Once more: the address is already there, and Eva is restarted and connected again.
        let api = browser_connects(4310);
        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(None),
            (false, false, false, false),
        );
        assert_eq!(r.code, ExitCode::SUCCESS);
        assert!(
            r.out.contains(&format!(
                "Server: Eva's listening address in {} already is 0.0.0.0:4310.\n",
                config_path.display()
            )),
            "{}",
            r.out
        );
        assert_eq!(
            host.commands()[earlier..],
            [RESTART.to_string(), RESTART.to_string()]
        );
    }

    #[test]
    fn server_refuses_a_port_something_else_uses_and_changes_nothing() {
        let mut host = FakeHost::new("server-port-taken");
        host.busy_ports = vec![4310, 4555];
        let data_dir = host.home.join(".eva-runtime");
        let api = browser_connects(4555);

        // Nothing of Eva's answers on 4555: another program has it.
        let runtime = FakeRuntime::silent();
        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(Some(4555)),
            (false, false, false, false),
        );
        assert_eq!(r.code, ExitCode::from(1));
        assert!(!data_dir.exists(), "refused before anything was written");
        assert!(host.commands().is_empty() && api.calls.borrow().is_empty());
        assert!(r.out.is_empty(), "not even a plan: {}", r.out);
        assert_eq!(
            server_port_problem(&host, &runtime, &data_dir, 4555).as_deref(),
            Some("Port 4555 is used by another program on this computer, so Eva cannot listen on the network there.")
        );
        // A dry run says the same instead of showing a plan that could not be applied.
        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(Some(4555)),
            (true, false, false, false),
        );
        assert_eq!(r.code, ExitCode::from(1));

        // Another copy of Eva (another data folder) answers there.
        let other = FakeRuntime::answering(Path::new("/home/user/eva-second"), 0);
        assert_eq!(
            server_port_problem(&host, &other, &data_dir, 4555).as_deref(),
            Some("Port 4555 is used by another copy of Eva on this computer, so Eva cannot listen on the network there.")
        );

        // Without --port, setup has already moved a new install off the taken default port.
        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(None),
            (false, true, false, false),
        );
        assert_eq!(r.code, ExitCode::SUCCESS, "{}{}", r.out, r.err);
        assert!(
            config_of(&host).contains("bind = \"0.0.0.0:4311\""),
            "{}",
            config_of(&host)
        );

        // This install's own Eva holding its port is no obstacle: it is the one restarted.
        host.busy_ports = vec![4311];
        let own = FakeRuntime::answering(&data_dir, 0);
        assert_eq!(server_port_problem(&host, &own, &data_dir, 4311), None);
        assert_eq!(*own.asked.borrow(), vec![("127.0.0.1".to_string(), 4311)]);

        // The refusal is one whole sentence with the way out. Settings that cannot be read are
        // refused in their own words, without advice about ports.
        let bin = PathBuf::from("/usr/local/bin/eva-d");
        let plan = plan_setup(&host, &SetupOptions::new(&data_dir, &bin));
        let taken = plan_server(&host, &runtime, &data_dir, &bin, &plan, None).unwrap_err();
        assert_eq!(
            taken,
            "Port 4311 is used by another program on this computer, so Eva cannot listen on the network there. Nothing was changed. Choose a free port with: eva setup --server --port <PORT>"
        );
        fs::write(data_dir.join(CONFIG_FILE_NAME), "[server\n").unwrap();
        let plan = plan_setup(&host, &SetupOptions::new(&data_dir, &bin));
        let broken = plan_server(&host, &runtime, &data_dir, &bin, &plan, None).unwrap_err();
        assert!(
            broken.contains("Settings file") && !broken.contains("free port"),
            "{broken}"
        );
    }

    #[test]
    fn server_says_so_when_eva_does_not_answer_after_the_restart() {
        let host = FakeHost::new("server-no-answer");
        let runtime = FakeRuntime::silent();
        let api = browser_connects(4310);

        let r = setup_server(
            &host,
            &runtime,
            &api,
            Some(None),
            (false, false, false, false),
        );
        assert_eq!(r.code, ExitCode::from(1));
        assert_eq!(
            r.err,
            format!("Eva was restarted but did not answer on port 4310 within 30 seconds. Look at its log with `{}`; when Eva answers, ask for the one-time link with `{}`.\n", eva("service logs"), eva("connect"))
        );
        assert_eq!(
            runtime.asked.borrow().len(),
            31,
            "asked before each of 30 one-second waits and once after the last"
        );
        assert!(config_of(&host).contains("bind = \"0.0.0.0:4310\""));
        assert!(
            r.out.ends_with("Restarted eva-d.service via systemd.\n"),
            "{}",
            r.out
        );
        assert!(
            api.calls.borrow().is_empty(),
            "no link without an Eva that answers"
        );
    }

    #[test]
    fn server_started_by_eva_is_refused() {
        let host = FakeHost::new("server-by-eva");
        let data_dir = host.home.join(".eva-runtime");
        let runtime = FakeRuntime::answering(&data_dir, 0);
        let api = browser_connects(4310);

        for dry_run in [true, false] {
            let r = setup_server(
                &host,
                &runtime,
                &api,
                Some(None),
                (dry_run, false, false, true),
            );
            assert_eq!(r.code, ExitCode::from(2));
            assert!(!data_dir.exists());
            assert!(host.commands().is_empty() && api.calls.borrow().is_empty());
            assert!(r.out.is_empty());
        }
        assert!(SERVER_STARTED_BY_EVA.contains("needs a person at this computer"));
    }

    #[test]
    fn the_level_is_chosen_with_the_arrows_and_esc_chooses_nothing() {
        use eva_tui::testing::{press, Reader};
        use eva_tui::KeyCode::{Down, Enter, Esc, Up};
        for (now, keys, chosen) in [
            (WorkLevel::Safe, vec![Enter], Some(WorkLevel::Safe)),
            (WorkLevel::Safe, vec![Down, Enter], Some(WorkLevel::Balanced)),
            (WorkLevel::Balanced, vec![Enter], Some(WorkLevel::Balanced)),
            (WorkLevel::Turbo, vec![Up, Enter], Some(WorkLevel::Balanced)),
            (WorkLevel::Safe, vec![Down, Esc], None),
        ] {
            let steps = vec![("How much may Eva do", keys.into_iter().map(press).collect())];
            let (mut screen, paper) = Reader::sit((60, 20), steps);
            assert_eq!(level_from_list(&mut screen, now).unwrap(), chosen);
            assert!(WorkLevel::ALL.iter().all(|level| paper.text().contains(level.title())));
        }
    }

    struct FakeSetupBatteries {
        items: Vec<crate::batteries::Battery>,
        installed: RefCell<Vec<BatteriesProfile>>,
        fail_id: Option<&'static str>,
    }

    impl FakeSetupBatteries {
        fn sample() -> Self {
            use crate::batteries::{Battery, Offer, State};
            Self {
                items: vec![
                    Battery { id: "searxng", name: "SearXNG", state: State::Missing, about: "Docker needed.".into(), offer: None, next: Some("Install Docker.".into()) },
                    Battery { id: "firecrawl", name: "Firecrawl Local", state: State::Missing, about: "Not installed.".into(), offer: Some(Offer { what: "via cargo".into(), megabytes: Some(45) }), next: None },
                    Battery { id: "code-search", name: "Code search", state: State::Ready, about: "Built in.".into(), offer: None, next: None },
                    Battery { id: "sculta", name: "3D models (Sculta)", state: State::Missing, about: "3D.".into(), offer: Some(Offer { what: "Sculta CLI".into(), megabytes: Some(8) }), next: None },
                ],
                installed: RefCell::new(Vec::new()),
                fail_id: None,
            }
        }
    }

    impl SetupBatteries for FakeSetupBatteries {
        fn list(&self, _data: &Path) -> Vec<crate::batteries::Battery> {
            self.items.clone()
        }

        fn install_profile(
            &self,
            _data: &Path,
            plan: &BatteriesProfilePlan,
            _note: &mut dyn FnMut(&str),
        ) -> Result<Vec<BatteryOutcome>, String> {
            let profile = plan.profile;
            self.installed.borrow_mut().push(profile);
            let ids = profile.ids();
            let mut out = Vec::new();
            for item in self.items.iter().filter(|b| ids.contains(&b.id)) {
                if item.offer.is_some() {
                    let failed = self.fail_id == Some(item.id);
                    out.push(BatteryOutcome {
                        id: item.id,
                        name: item.name,
                        ok: !failed,
                        new: true,
                        missing: false,
                        said: if failed { "install failed".into() } else { "installed".into() },
                    });
                } else if item.state != crate::batteries::State::Ready {
                    out.push(BatteryOutcome {
                        id: item.id,
                        name: item.name,
                        ok: true,
                        new: false,
                        missing: true,
                        said: format!("{}. {}", item.state.words(), item.about),
                    });
                }
            }
            Ok(out)
        }
    }

    #[test]
    fn setup_batteries_flags_defaults_failures_and_agent_refusal() {
        let style = Style { color: false };
        let bin = PathBuf::from("/usr/local/bin/eva-d");

        // Invalid --batteries returns exit 2 and writes nothing.
        let host = FakeHost::new("bat-invalid");
        let data_dir = host.home.join(".eva-runtime");
        let fake = FakeSetupBatteries::sample();
        let mut empty = Cursor::new(b"");
        let code = run_install_with(
            &host, &data_dir, &bin, true, false, true, None, None, None, Some("bogus"), false, false, &mut empty, true, &style, None, &fake,
        ).unwrap();
        assert_eq!(code, ExitCode::from(2));
        assert!(!data_dir.exists() && fake.installed.borrow().is_empty());

        // --yes alone keeps default manual (no batteries installed).
        let code = run_install_with(
            &host, &data_dir, &bin, true, false, true, None, None, None, None, false, false, &mut empty, false, &style, None, &fake,
        ).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(fake.installed.borrow().is_empty());

        // --dry-run --batteries balanced --json does not install anything.
        let host_dry = FakeHost::new("bat-dry");
        let dry_dir = host_dry.home.join(".eva-runtime");
        let code = run_install_with(
            &host_dry, &dry_dir, &bin, false, true, true, None, None, None, Some("balanced"), false, false, &mut empty, true, &style, None, &fake,
        ).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(!dry_dir.exists() && fake.installed.borrow().is_empty());

        // Agent cannot install --batteries balanced or all, even on a brand-new folder with --yes.
        for choice in ["balanced", "all"] {
            let host_agent = FakeHost::new(&format!("bat-agent-{choice}"));
            let agent_dir = host_agent.home.join(".eva-runtime");
            let code = run_install_with(
                &host_agent, &agent_dir, &bin, true, false, true, None, None, None, Some(choice), false, true, &mut empty, true, &style, None, &fake,
            ).unwrap();
            assert_eq!(code, ExitCode::from(2));
            assert!(!agent_dir.exists() && fake.installed.borrow().is_empty());
        }

        // --yes --batteries balanced installs balanced; failure sets exit code 1.
        let mut failing = FakeSetupBatteries::sample();
        failing.fail_id = Some("firecrawl");
        let host_fail = FakeHost::new("bat-fail");
        let fail_dir = host_fail.home.join(".eva-runtime");
        let code = run_install_with(
            &host_fail, &fail_dir, &bin, true, false, true, None, None, None, Some("balanced"), false, false, &mut empty, true, &style, None, &failing,
        ).unwrap();
        assert_eq!(code, ExitCode::from(1));
        assert_eq!(*failing.installed.borrow(), [BatteriesProfile::Balanced]);

        // JSON schema stays a single parseable object with truthful batteries fields.
        let plan = plan_setup(&host_dry, &SetupOptions::new(&dry_dir, &bin));
        let bp = BatteriesProfilePlan::from_list(BatteriesProfile::All, &fake.items);
        let raw = serde_json::to_string(&SetupJsonOutput {
            dry_run: true,
            applied: false,
            ok: true,
            plan,
            report: None,
            pack_plan: None,
            pack_report: None,
            attention: Vec::new(),
            token_path: String::new(),
            next_commands: Vec::new(),
            work_level: "balanced",
            chat_engine: "harness",
            server: None,
            batteries: Some(BatteriesJson::not_applied(bp)),
        }).unwrap();
        let doc: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(doc["batteries"]["profile"], "all");
        assert_eq!(doc["batteries"]["applied"], false);
        assert_eq!(doc["batteries"]["plan"]["unavailable"][0]["id"], "searxng");
        assert_eq!(doc["batteries"]["plan"]["to_install"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn interactive_setup_batteries_choices_and_recovery_skip() {
        let style = Style { color: false };
        let bin = PathBuf::from("/usr/local/bin/eva-d");

        // Enter and `n` default safely to manual; `2` picks balanced; `3` picks all.
        for (idx, (input, expected)) in [
            ("2\ny\n\n", vec![]),
            ("2\ny\nn\n", vec![]),
            ("2\ny\n2\n", vec![BatteriesProfile::Balanced]),
            ("2\ny\n3\n", vec![BatteriesProfile::All]),
        ]
        .into_iter()
        .enumerate()
        {
            let host = FakeHost::new(&format!("bat-tty-{idx}"));
            let data_dir = host.home.join(".eva-runtime");
            let fake = FakeSetupBatteries::sample();
            let mut reader = Cursor::new(input.as_bytes());
            let code = run_install_with(
                &host, &data_dir, &bin, false, false, true, None, None, None, None, true, false, &mut reader, false, &style, None, &fake,
            ).unwrap();
            assert_eq!(code, ExitCode::SUCCESS);
            assert_eq!(*fake.installed.borrow(), expected, "input={input:?}");
        }

        // Recovery setup (eva.db exists without eva.toml) skips the interactive batteries prompt.
        let host = FakeHost::new("bat-recovery");
        let data_dir = host.home.join(".eva-runtime");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(data_dir.join("eva.db"), "").unwrap();
        assert!(is_recovery_setup(&data_dir));
        let fake = FakeSetupBatteries::sample();
        // Even if stdin had `3\n` queued after `2\ny\n`, recovery skips the batteries prompt.
        let mut reader = Cursor::new(b"2\ny\n3\n");
        let code = run_install_with(
            &host, &data_dir, &bin, false, false, true, None, None, None, None, true, false, &mut reader, false, &style, None, &fake,
        ).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert!(fake.installed.borrow().is_empty(), "recovery must skip interactive batteries prompt");
    }
}

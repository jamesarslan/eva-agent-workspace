//! Manage Eva's background service (`eva service status|start|stop|restart|logs`).

use std::cmp::Ordering;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::Path;
#[cfg(any(test, target_os = "linux"))]
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::thread;
use std::time::Duration;

use clap::{Args, Subcommand};
use eva_setup::{
    autostart_kind, autostart_status_for, paths_match, system_service_follow_command_for,
    system_service_logs_for, system_service_restart_for, system_service_start_for,
    system_service_stop_for, AutostartStatus, Platform, RealHost, SetupHost,
};
use serde::Serialize;
use serde_json::Value;

use crate::open_cmd::{
    read_configured_bind_if_present, resolve_app_address, DEFAULT_BIND,
};
use crate::program_lookup;
use crate::setup_cmd::{
    daemon_data_dir, eva_cli_command, manual_start_command, resolve_daemon_bin,
};
use crate::{emit_error, out_line, out_str, print_json, Style};

pub(crate) const PID_FILE_NAME: &str = "eva-d.pid";
/// No start-up unit and no `eva` started this Eva, so only her own terminal ends her.
const RUNS_IN_A_TERMINAL: &str = "This Eva was started by hand in a terminal. Press Ctrl+C there to stop her.";
pub(crate) const LOG_FILE_NAME: &str = "eva-d.log";
pub(crate) const OTHER_COPY_MESSAGE: &str =
    "Another copy of Eva is running on this computer with a different data folder";

pub(crate) const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");

const HEALTH_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Args)]
pub(crate) struct ServiceArgs {
    #[command(subcommand)]
    pub(crate) action: ServiceAction,
}

#[derive(Subcommand)]
pub(crate) enum ServiceAction {
    /// Show whether Eva's background service is running, its version, and its data folder.
    Status,

    /// Start Eva's background service.
    Start,

    /// Stop Eva's background service.
    Stop,

    /// Restart Eva's background service.
    Restart,

    /// Print the last lines of the service's log.
    Logs {
        /// Keep printing new log lines as they arrive.
        #[arg(long, short = 'f')]
        follow: bool,

        /// Number of recent lines to show.
        #[arg(long, short = 'n', default_value_t = 50)]
        lines: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HealthInfo {
    pub(crate) version: Option<String>,
    pub(crate) started_at: Option<String>,
    pub(crate) status: Option<String>,
    pub(crate) data_dir: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HealthStatus {
    Answering(HealthInfo),
    NotAnswering(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProcessIdentity {
    EvaDaemon,
    OtherProcess(String),
    NotRunning,
}

#[derive(Serialize)]
struct LaneStatusOutput {
    id: String,
    label: String,
    kind: String,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Serialize)]
struct ServiceStatusOutput {
    running: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    other_copy: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    other_data_dir: Option<String>,
    address: String,
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    cli_version: &'static str,
    version_mismatch: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    started_at: Option<String>,
    autostart: bool,
    autostart_kind: &'static str,
    data_dir: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lanes: Vec<LaneStatusOutput>,
}

#[derive(Serialize)]
struct ServiceActionOutput {
    action: &'static str,
    ok: bool,
    managed_by_system: bool,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pid: Option<u32>,
    address: String,
}

#[derive(Serialize)]
struct ServiceLogsOutput {
    source: String,
    lines: Vec<String>,
}

/// Runtime operations for detached daemon management, health probes, and log streaming.
pub(crate) trait ServiceRuntime {
    fn probe_health(&self, host: &str, port: u16) -> HealthStatus;
    /// Lane readiness reported by the running daemon (`id -> not_ready_reason`), when reachable.
    fn daemon_lane_readiness(
        &self,
        _data_dir: &Path,
    ) -> Option<std::collections::BTreeMap<String, Option<String>>> {
        None
    }
    fn verify_eva_d_pid(&self, pid: u32) -> ProcessIdentity;
    /// Whether Windows itself starts this Eva at sign-in, without the scheduled task.
    fn starts_at_sign_in(&self, _data_dir: &Path, _home: &Path) -> bool {
        false
    }
    fn terminate_pid(&self, pid: u32) -> Result<(), String>;
    /// Start an Eva without a start-up unit again, once the one with this PID has ended.
    fn start_again(&self, stopped: u32) -> Result<(), String>;
    fn follow_system_logs(
        &self,
        platform: Platform,
        unit_name: Option<&str>,
        lines: usize,
    ) -> io::Result<ExitCode>;
    fn follow_log_file(&self, log_path: &Path, lines: usize) -> io::Result<ExitCode>;
}

pub(crate) struct RealServiceRuntime;

impl ServiceRuntime for RealServiceRuntime {
    fn probe_health(&self, host: &str, port: u16) -> HealthStatus {
        probe_health_http(host, port)
    }

    fn daemon_lane_readiness(
        &self,
        data_dir: &Path,
    ) -> Option<std::collections::BTreeMap<String, Option<String>>> {
        let client = crate::daemon_client::DaemonClient::connect_to(data_dir).ok()?;
        let doc: Value = client.get_json("/api/models/order").ok()?;
        let rows = doc.get("lanes")?.as_array()?;
        let mut out = std::collections::BTreeMap::new();
        for row in rows {
            let Some(id) = row.get("id").and_then(Value::as_str) else {
                continue;
            };
            let ready = row.get("ready").and_then(Value::as_bool).unwrap_or(true);
            let reason = if ready {
                None
            } else {
                Some(
                    row.get("not_ready_reason")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("API key missing")
                        .to_string(),
                )
            };
            out.insert(id.to_string(), reason);
        }
        Some(out)
    }

    fn verify_eva_d_pid(&self, pid: u32) -> ProcessIdentity {
        inspect_pid(pid)
    }

    fn starts_at_sign_in(&self, data_dir: &Path, home: &Path) -> bool {
        eva_setup::windows_app::starts_at_sign_in(data_dir, home)
    }

    fn start_again(&self, stopped: u32) -> Result<(), String> {
        for _ in 0..100 {
            if !matches!(inspect_pid(stopped), ProcessIdentity::EvaDaemon) {
                return crate::open_cmd::start_eva();
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err("Eva has not stopped yet. Try again in a moment.".into())
    }

    fn terminate_pid(&self, pid: u32) -> Result<(), String> {
        #[cfg(unix)]
        {
            let exe = program_lookup::find_program("kill")
                .ok_or_else(|| "Could not find 'kill' on PATH.".to_string())?;
            let status = Command::new(&exe)
                .args(["-TERM", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("Could not send stop signal to process {pid}: {e}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!(
                    "Could not stop process {pid} (kill exited with status {:?}).",
                    status.code()
                ))
            }
        }
        #[cfg(windows)]
        {
            let exe = program_lookup::find_program("taskkill")
                .ok_or_else(|| "Could not find 'taskkill' on PATH.".to_string())?;
            let mut cmd = Command::new(&exe);
            cmd.args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
            let status = cmd
                .status()
                .map_err(|e| format!("Could not stop process {pid}: {e}"))?;
            if status.success() {
                Ok(())
            } else {
                Err(format!(
                    "Could not stop process {pid} (taskkill exited with status {:?}).",
                    status.code()
                ))
            }
        }
    }

    fn follow_system_logs(
        &self,
        platform: Platform,
        unit_name: Option<&str>,
        lines: usize,
    ) -> io::Result<ExitCode> {
        let (program, args) = system_service_follow_command_for(platform, unit_name, lines);
        let Some(exe) = program_lookup::find_program(program) else {
            return emit_error(
                &format!("Could not find '{program}' on PATH to follow system logs."),
                false,
                1,
            );
        };
        let mut cmd = Command::new(&exe);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = match cmd.spawn()
        {
            Ok(c) => c,
            Err(err) => {
                return emit_error(
                    &format!("Could not follow system logs via '{program}': {err}"),
                    false,
                    1,
                );
            }
        };

        if let Some(mut stdout) = child.stdout.take() {
            let mut buf = [0u8; 4096];
            loop {
                let n = stdout.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                let chunk = String::from_utf8_lossy(&buf[..n]);
                if let Err(err) = out_str(&chunk) {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(err);
                }
            }
        }

        let status = child.wait()?;
        Ok(if status.success() {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(1)
        })
    }

    fn follow_log_file(&self, log_path: &Path, lines: usize) -> io::Result<ExitCode> {
        let initial = match fs::read_to_string(log_path) {
            Ok(text) => text,
            Err(err) => {
                return emit_error(
                    &format!("Could not read log file {}: {err}", log_path.display()),
                    false,
                    1,
                );
            }
        };
        let tail = tail_text(&initial, lines);
        if !tail.is_empty() {
            out_str(&tail)?;
        }

        let mut file = fs::File::open(log_path)?;
        let mut pos = file.seek(SeekFrom::End(0))?;
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let current_len = file.metadata().map(|m| m.len()).unwrap_or(pos);
            if current_len < pos {
                pos = file.seek(SeekFrom::Start(0))?;
            }
            let n = file.read_to_end(&mut buf)?;
            if n > 0 {
                pos += n as u64;
                let chunk = String::from_utf8_lossy(&buf);
                out_str(&chunk)?;
            } else {
                thread::sleep(Duration::from_millis(250));
            }
        }
    }
}

pub(crate) fn run_service(args: ServiceArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let host = RealHost::new();
    let data_dir = daemon_data_dir(&host.home_dir());
    let daemon_bin = resolve_daemon_bin(host.platform());
    let runtime = RealServiceRuntime;
    run_service_with(&host, &runtime, &data_dir, &daemon_bin, args.action, json, style)
}

pub(crate) fn daemon_on_path(platform: Platform) -> bool {
    let bin_name = match platform {
        Platform::Windows => "eva-d.exe",
        Platform::Linux | Platform::MacOs => "eva-d",
    };
    program_lookup::find_program(bin_name).is_some()
}

fn manual_start_clause(
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: &Path,
    on_path: bool,
) -> String {
    let platform = host.platform();
    let home = host.home_dir();
    // On Windows a different installation may be first on PATH.
    let bin = if on_path && platform != Platform::Windows {
        Path::new("eva-d")
    } else {
        daemon_bin
    };
    let cmd = manual_start_command(platform, &home, data_dir, bin);
    let setup = eva_cli_command(platform, &home, data_dir, "setup");
    let where_to_run = if platform == Platform::Windows {
        " in a separate PowerShell window"
    } else {
        ""
    };
    format!(
        "Start her{where_to_run} with `{cmd}`, or run `{setup}` so that she starts with this computer"
    )
}

pub(crate) fn daemon_start_clause(
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: &Path,
    on_path: bool,
) -> String {
    if matches!(
        autostart_status_for(host, data_dir),
        AutostartStatus::Owned { .. }
    ) {
        let start = eva_cli_command(host.platform(), &host.home_dir(), data_dir, "service start");
        format!("Start her with `{start}`")
    } else {
        manual_start_clause(host, data_dir, daemon_bin, on_path)
    }
}

pub(crate) fn daemon_not_answering_message(
    base_url: &str,
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: &Path,
    on_path: bool,
) -> String {
    let clause = daemon_start_clause(host, data_dir, daemon_bin, on_path);
    format!("Eva is not running at {base_url}. {clause}.")
}

pub(crate) fn no_unit_start_message(
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: &Path,
    on_path: bool,
) -> String {
    let clause = manual_start_clause(host, data_dir, daemon_bin, on_path);
    format!("This Eva was not set up to start with the computer. {clause}.")
}

fn parse_semver_core(version: &str) -> Option<(u64, u64, u64)> {
    let trimmed = version.trim().strip_prefix('v').unwrap_or(version.trim());
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = parts.next()?.parse::<u64>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn compare_versions(daemon: &str, cli: &str) -> Option<Ordering> {
    let d = daemon.trim();
    let c = cli.trim();
    if d == c {
        return Some(Ordering::Equal);
    }
    let d_core = parse_semver_core(d)?;
    let c_core = parse_semver_core(c)?;
    match d_core.cmp(&c_core) {
        Ordering::Equal => None,
        ord => Some(ord),
    }
}

fn version_mismatch_note(daemon: &str, cli: &str) -> Option<&'static str> {
    if daemon.trim() == cli.trim() {
        return None;
    }
    match compare_versions(daemon, cli) {
        Some(Ordering::Less) => Some(
            "Note:           The daemon is older than this command; restart the daemon after an update to fix it.",
        ),
        Some(Ordering::Greater) => Some(
            "Note:           The daemon is newer than this command; restart the daemon after an update to fix it.",
        ),
        _ => Some(
            "Note:           The daemon version differs from this command; restart the daemon after an update to fix it.",
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OtherRunningCopy {
    pub(crate) url: String,
    pub(crate) reported_dir: Option<String>,
}

/// Probe the configured or default Eva daemon address and return details when another copy
/// of Eva (with a different data folder) is answering there.
pub(crate) fn detect_other_running_copy() -> Option<OtherRunningCopy> {
    let host = RealHost::new();
    let data_dir = daemon_data_dir(&host.home_dir());
    let runtime = RealServiceRuntime;
    detect_other_running_copy_for(&runtime, &data_dir)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DaemonProbe {
    pub(crate) connect_host: String,
    pub(crate) port: u16,
    pub(crate) url: String,
    pub(crate) config_present: bool,
    pub(crate) identity: DaemonIdentity,
}

/// Resolve this install's daemon address and probe its identity so `eva service`,
/// `eva doctor`, and authenticated daemon commands always agree.
pub(crate) fn probe_daemon_identity(
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
) -> Result<DaemonProbe, String> {
    let configured_bind = read_configured_bind_if_present(data_dir)?;
    let config_present = configured_bind.is_some();
    let bind = configured_bind.unwrap_or_else(|| DEFAULT_BIND.to_string());
    let (connect_host, port, url) = resolve_app_address(&bind)?;
    let identity = check_daemon_identity(
        runtime.probe_health(&connect_host, port),
        data_dir,
        config_present,
    );
    Ok(DaemonProbe {
        connect_host,
        port,
        url,
        config_present,
        identity,
    })
}

/// The port this install's Eva listens on, whether it runs or not.
pub(crate) fn own_port(data_dir: &Path) -> u16 {
    let bind = read_configured_bind_if_present(data_dir).ok().flatten().unwrap_or_else(|| DEFAULT_BIND.to_string());
    resolve_app_address(&bind).map_or(0, |(_, port, _)| port)
}

pub(crate) fn detect_other_running_copy_for(
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
) -> Option<OtherRunningCopy> {
    let probe = probe_daemon_identity(runtime, data_dir).ok()?;
    match probe.identity {
        DaemonIdentity::OtherCopy { reported_dir } => Some(OtherRunningCopy {
            url: probe.url,
            reported_dir,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DaemonIdentity {
    ThisCopy(HealthInfo),
    OtherCopy { reported_dir: Option<String> },
    NotRunning(String),
}

pub(crate) fn check_daemon_identity(
    health: HealthStatus,
    data_dir: &Path,
    config_present: bool,
) -> DaemonIdentity {
    match health {
        HealthStatus::NotAnswering(reason) => DaemonIdentity::NotRunning(reason),
        HealthStatus::Answering(info) => {
            if let Some(ref reported) = info.data_dir {
                if paths_match(Path::new(reported), data_dir) {
                    DaemonIdentity::ThisCopy(info)
                } else {
                    DaemonIdentity::OtherCopy {
                        reported_dir: Some(reported.clone()),
                    }
                }
            } else if config_present {
                DaemonIdentity::ThisCopy(info)
            } else {
                DaemonIdentity::OtherCopy { reported_dir: None }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_service_with(
    host: &dyn SetupHost,
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
    daemon_bin: &Path,
    action: ServiceAction,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    match action {
        ServiceAction::Status => run_status(host, runtime, data_dir, json, style),
        ServiceAction::Start => run_start(host, runtime, data_dir, daemon_bin, json, style),
        ServiceAction::Stop => run_stop(host, runtime, data_dir, daemon_bin, json, style),
        ServiceAction::Restart => run_restart(host, runtime, data_dir, daemon_bin, json, style),
        ServiceAction::Logs { follow, lines } => {
            run_logs(host, runtime, data_dir, daemon_bin, follow, lines, json)
        }
    }
}

/// What starts this Eva when the person signs in. The setup file for Windows adds her to the startup
/// apps instead of making a task.
fn started_by(host: &dyn SetupHost, runtime: &dyn ServiceRuntime, data_dir: &Path, unit: &AutostartStatus) -> Option<&'static str> {
    if matches!(unit, AutostartStatus::Owned { .. }) {
        return Some(autostart_kind(host.platform()));
    }
    runtime.starts_at_sign_in(data_dir, &host.home_dir()).then_some("Windows startup apps")
}

fn run_status(
    host: &dyn SetupHost,
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let probe = match probe_daemon_identity(runtime, data_dir) {
        Ok(p) => p,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let address = format!("{}:{}", probe.connect_host, probe.port);
    let url = probe.url;
    let config_present = probe.config_present;
    let autostart_status = autostart_status_for(host, data_dir);
    let started_by = started_by(host, runtime, data_dir, &autostart_status);
    let autostart = started_by.is_some();
    let other_copy_unit = matches!(autostart_status, AutostartStatus::OtherCopy { .. });
    let kind = started_by.unwrap_or_else(|| autostart_kind(host.platform()));
    let pid = read_pid_file(&data_dir.join(PID_FILE_NAME));

    let (running, other_copy, other_data_dir, version, started_at, detail) =
        match probe.identity {
            DaemonIdentity::ThisCopy(info) => {
                (true, false, None, info.version, info.started_at, None)
            }
            DaemonIdentity::OtherCopy { reported_dir } => (
                false,
                true,
                reported_dir,
                None,
                None,
                Some(OTHER_COPY_MESSAGE.to_string()),
            ),
            DaemonIdentity::NotRunning(reason) => {
                let note = if !config_present {
                    format!("Not set up here ({reason})")
                } else {
                    reason
                };
                (false, false, None, None, None, Some(note))
            }
        };

    let configured_lanes = match crate::try_load_configured_lanes(data_dir, false) {
        Ok(lanes) => lanes,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let daemon_lanes = if running && !configured_lanes.is_empty() {
        runtime.daemon_lane_readiness(data_dir)
    } else {
        None
    };
    let lanes = collect_lane_statuses(data_dir, &configured_lanes, running, daemon_lanes.as_ref());
    let version_mismatch = version
        .as_deref()
        .is_some_and(|v| v.trim() != CLI_VERSION);

    if json {
        return print_json(&ServiceStatusOutput {
            running,
            other_copy,
            other_data_dir,
            address,
            url,
            version,
            cli_version: CLI_VERSION,
            version_mismatch,
            started_at,
            autostart,
            autostart_kind: kind,
            data_dir: data_dir.display().to_string(),
            pid,
            detail,
            lanes,
        });
    }

    if running {
        out_line(&style.green(&format!(
            "Eva's background service is answering at {url}."
        )))?;
        if let Some(ver) = &version {
            out_line(&format!("Version:        {ver} (eva {CLI_VERSION})"))?;
            if let Some(note) = version_mismatch_note(ver, CLI_VERSION) {
                out_line(&style.yellow(note))?;
            }
        }
        if let Some(since) = started_at {
            out_line(&format!("Running since:  {since}"))?;
        }
    } else if other_copy {
        out_line(&style.yellow(&format!(
            "{OTHER_COPY_MESSAGE} (answering at {url})."
        )))?;
        if let Some(other_dir) = other_data_dir {
            out_line(&format!("Other folder:   {other_dir}"))?;
        }
    } else {
        out_line(&style.yellow(&format!(
            "Eva is not running at {url}."
        )))?;
        if let Some(reason) = detail {
            out_line(&format!("Reason:         {reason}"))?;
        }
    }

    if autostart {
        out_line(&format!("Starts at login: yes ({kind})"))?;
    } else if other_copy_unit {
        out_line("Starts at login: no (existing start-up unit belongs to a different data folder)")?;
    } else {
        out_line("Starts at login: no")?;
    }
    out_line(&format!("Data folder:    {}", data_dir.display()))?;
    if let Some(pid_val) = pid {
        out_line(&format!("Recorded PID:   {pid_val}"))?;
    }
    if !lanes.is_empty() {
        out_line("Models:")?;
        for lane in &lanes {
            let summary = match lane.note.as_deref() {
                Some(note) if lane.status == "fail" => style.red(note),
                Some(note) => style.yellow(note),
                None => style.green("ok"),
            };
            out_line(&format!("  - {} ({}): {}", lane.label, lane.kind, summary))?;
        }
    }

    Ok(ExitCode::SUCCESS)
}

fn collect_lane_statuses(
    data_dir: &Path,
    configured_lanes: &[crate::ConfiguredLane],
    running: bool,
    daemon_lanes: Option<&std::collections::BTreeMap<String, Option<String>>>,
) -> Vec<LaneStatusOutput> {
    if configured_lanes.is_empty() {
        return Vec::new();
    }
    let doctor_env = crate::CliDoctorEnv::with_data_dir(data_dir.to_path_buf());
    let mut vertex_state: Option<eva_doctor::GoogleSignInState> = None;

    configured_lanes
        .iter()
        .map(|lane| {
            if lane.kind == "vertex" && lane.key_spec.is_none() {
                let state = *vertex_state
                    .get_or_insert_with(|| eva_doctor::probe_google_signin(&doctor_env));
                let (status, note) = match state {
                    eva_doctor::GoogleSignInState::Working => ("ok", None),
                    eva_doctor::GoogleSignInState::RunOut => (
                        "warn",
                        Some("sign-in has run out (run `eva doctor`)".to_string()),
                    ),
                    eva_doctor::GoogleSignInState::NotSaved => (
                        "warn",
                        Some("no Google sign-in saved (run `eva doctor`)".to_string()),
                    ),
                    eva_doctor::GoogleSignInState::MissingGcloudNoFile => (
                        "fail",
                        Some("gcloud not installed (run `eva doctor`)".to_string()),
                    ),
                    eva_doctor::GoogleSignInState::MissingGcloudWithFile => (
                        "warn",
                        Some("gcloud not installed (run `eva doctor`)".to_string()),
                    ),
                    eva_doctor::GoogleSignInState::TimedOut => (
                        "warn",
                        Some("sign-in check timed out (run `eva doctor`)".to_string()),
                    ),
                    eva_doctor::GoogleSignInState::OtherError => (
                        "warn",
                        Some("could not confirm sign-in (run `eva doctor`)".to_string()),
                    ),
                };
                return LaneStatusOutput {
                    id: lane.id.clone(),
                    label: lane.label.clone(),
                    kind: lane.kind.clone(),
                    status,
                    note,
                };
            }
            if let Some(spec) = &lane.key_spec {
                if let Some(reason_opt) = daemon_lanes.and_then(|map| map.get(&lane.id)) {
                    let (status, note) = match reason_opt {
                        None => ("ok", None),
                        Some(reason) if reason.contains("both ") => (
                            "fail",
                            Some("API key missing (run `eva doctor`)".to_string()),
                        ),
                        Some(_) => (
                            "warn",
                            Some("API key missing (run `eva doctor`)".to_string()),
                        ),
                    };
                    return LaneStatusOutput {
                        id: lane.id.clone(),
                        label: lane.label.clone(),
                        kind: lane.kind.clone(),
                        status,
                        note,
                    };
                }
                let row = eva_doctor::check_lane_key(&doctor_env, spec);
                let missing_msg = if running {
                    "API key missing in this terminal (run `eva doctor`)"
                } else {
                    "API key missing (run `eva doctor`)"
                };
                let (status, note) = match row.status {
                    eva_doctor::Status::Ok => ("ok", None),
                    eva_doctor::Status::Fail => ("fail", Some(missing_msg.to_string())),
                    _ => ("warn", Some(missing_msg.to_string())),
                };
                return LaneStatusOutput {
                    id: lane.id.clone(),
                    label: lane.label.clone(),
                    kind: lane.kind.clone(),
                    status,
                    note,
                };
            }
            LaneStatusOutput {
                id: lane.id.clone(),
                label: lane.label.clone(),
                kind: lane.kind.clone(),
                status: "ok",
                note: None,
            }
        })
        .collect()
}

fn run_start(
    host: &dyn SetupHost,
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
    daemon_bin: &Path,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let configured_bind = match read_configured_bind_if_present(data_dir) {
        Ok(bind) => bind,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let config_present = configured_bind.is_some();
    let bind = configured_bind.unwrap_or_else(|| DEFAULT_BIND.to_string());
    let (connect_host, port, url) = match resolve_app_address(&bind) {
        Ok(parts) => parts,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let address = format!("{connect_host}:{port}");

    if matches!(
        autostart_status_for(host, data_dir),
        AutostartStatus::Owned { .. }
    ) {
        match system_service_start_for(host, data_dir, Some(daemon_bin)) {
            Ok(msg) => {
                if json {
                    return print_json(&ServiceActionOutput {
                        action: "start",
                        ok: true,
                        managed_by_system: true,
                        message: msg,
                        pid: None,
                        address,
                    });
                }
                out_line(&style.green(&msg))?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(err) => return emit_error(&format!("Could not start Eva's service: {err}"), json, 1),
        }
    }

    // No start-up unit registered for this install: report already-running or refuse foreign copy,
    // otherwise explain how to start eva-d directly or register a unit with `eva setup`.
    match check_daemon_identity(
        runtime.probe_health(&connect_host, port),
        data_dir,
        config_present,
    ) {
        DaemonIdentity::ThisCopy(_) => {
            let msg = format!("Eva's background service is already answering at {url}.");
            if json {
                return print_json(&ServiceActionOutput {
                    action: "start",
                    ok: true,
                    managed_by_system: false,
                    message: msg,
                    pid: read_pid_file(&data_dir.join(PID_FILE_NAME)),
                    address,
                });
            }
            out_line(&style.green(&msg))?;
            Ok(ExitCode::SUCCESS)
        }
        DaemonIdentity::OtherCopy { .. } => emit_error(OTHER_COPY_MESSAGE, json, 1),
        DaemonIdentity::NotRunning(_) => {
            let msg =
                no_unit_start_message(host, data_dir, daemon_bin, daemon_on_path(host.platform()));
            emit_error(&msg, json, 1)
        }
    }
}

fn run_stop(
    host: &dyn SetupHost,
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
    daemon_bin: &Path,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let configured_bind = match read_configured_bind_if_present(data_dir) {
        Ok(bind) => bind,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let config_present = configured_bind.is_some();
    let bind = configured_bind.unwrap_or_else(|| DEFAULT_BIND.to_string());
    let (connect_host, port, url) = match resolve_app_address(&bind) {
        Ok(parts) => parts,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let address = format!("{connect_host}:{port}");

    if matches!(
        autostart_status_for(host, data_dir),
        AutostartStatus::Owned { .. }
    ) {
        match system_service_stop_for(host, data_dir, Some(daemon_bin)) {
            Ok(msg) => {
                if json {
                    return print_json(&ServiceActionOutput {
                        action: "stop",
                        ok: true,
                        managed_by_system: true,
                        message: msg,
                        pid: None,
                        address,
                    });
                }
                out_line(&style.green(&msg))?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(err) => return emit_error(&format!("Could not stop Eva's service: {err}"), json, 1),
        }
    }

    if !data_dir.join(PID_FILE_NAME).is_file() {
        match check_daemon_identity(runtime.probe_health(&connect_host, port), data_dir, config_present) {
            DaemonIdentity::OtherCopy { .. } => return emit_error(OTHER_COPY_MESSAGE, json, 1),
            DaemonIdentity::ThisCopy(_) => return emit_error(RUNS_IN_A_TERMINAL, json, 1),
            DaemonIdentity::NotRunning(_) => {}
        }
    }

    match stop_detached(runtime, data_dir, &url)? {
        DetachedStopOutcome::Stopped(pid) => {
            let msg = format!("Stopped Eva's background service (PID {pid}).");
            if json {
                return print_json(&ServiceActionOutput {
                    action: "stop",
                    ok: true,
                    managed_by_system: false,
                    message: msg,
                    pid: Some(pid),
                    address,
                });
            }
            out_line(&style.green(&msg))?;
            Ok(ExitCode::SUCCESS)
        }
        DetachedStopOutcome::AlreadyStopped(msg) => {
            if json {
                return print_json(&ServiceActionOutput {
                    action: "stop",
                    ok: true,
                    managed_by_system: false,
                    message: msg,
                    pid: None,
                    address,
                });
            }
            out_line(&msg)?;
            Ok(ExitCode::SUCCESS)
        }
        DetachedStopOutcome::Error(err) => emit_error(&err, json, 1),
    }
}

fn run_restart(
    host: &dyn SetupHost,
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
    daemon_bin: &Path,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let configured_bind = match read_configured_bind_if_present(data_dir) {
        Ok(bind) => bind,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let config_present = configured_bind.is_some();
    let bind = configured_bind.unwrap_or_else(|| DEFAULT_BIND.to_string());
    let (connect_host, port, url) = match resolve_app_address(&bind) {
        Ok(parts) => parts,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let address = format!("{connect_host}:{port}");

    if matches!(
        autostart_status_for(host, data_dir),
        AutostartStatus::Owned { .. }
    ) {
        match system_service_restart_for(host, data_dir, Some(daemon_bin)) {
            Ok(msg) => {
                if json {
                    return print_json(&ServiceActionOutput {
                        action: "restart",
                        ok: true,
                        managed_by_system: true,
                        message: msg,
                        pid: None,
                        address,
                    });
                }
                out_line(&style.green(&msg))?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(err) => {
                return emit_error(&format!("Could not restart Eva's service: {err}"), json, 1)
            }
        }
    }

    if !data_dir.join(PID_FILE_NAME).is_file() {
        match check_daemon_identity(runtime.probe_health(&connect_host, port), data_dir, config_present) {
            DaemonIdentity::OtherCopy { .. } => return emit_error(OTHER_COPY_MESSAGE, json, 1),
            DaemonIdentity::ThisCopy(_) => return emit_error(RUNS_IN_A_TERMINAL, json, 1),
            DaemonIdentity::NotRunning(_) => {}
        }
    }

    let stopped = match stop_detached(runtime, data_dir, &url)? {
        DetachedStopOutcome::Error(err) => return emit_error(&err, json, 1),
        DetachedStopOutcome::AlreadyStopped(_) => return run_start(host, runtime, data_dir, daemon_bin, json, style),
        DetachedStopOutcome::Stopped(pid) => pid,
    };
    if let Err(err) = runtime.start_again(stopped) {
        return emit_error(&err, json, 1);
    }
    let message = "Eva has started again.".to_string();
    if json {
        return print_json(&ServiceActionOutput { action: "restart", ok: true, managed_by_system: false, message,
            pid: read_pid_file(&data_dir.join(PID_FILE_NAME)), address });
    }
    out_line(&style.green(&message))?;
    Ok(ExitCode::SUCCESS)
}

fn run_logs(
    host: &dyn SetupHost,
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
    daemon_bin: &Path,
    follow: bool,
    lines: usize,
    json: bool,
) -> io::Result<ExitCode> {
    let log_path = data_dir.join(LOG_FILE_NAME);
    let owned_unit = match autostart_status_for(host, data_dir) {
        AutostartStatus::Owned { unit_name, .. } => Some(unit_name),
        _ => None,
    };

    if follow {
        if json {
            return emit_error(
                "`eva service logs --follow` streams text and cannot be combined with `--json`.",
                true,
                2,
            );
        }
        if let Some(unit_name) = owned_unit.as_deref() {
            return runtime.follow_system_logs(host.platform(), Some(unit_name), lines);
        }
        if !log_path.is_file() {
            let clause =
                daemon_start_clause(host, data_dir, daemon_bin, daemon_on_path(host.platform()));
            return emit_error(
                &format!(
                    "There is no log yet at {}. {clause}.",
                    log_path.display()
                ),
                false,
                1,
            );
        }
        return runtime.follow_log_file(&log_path, lines);
    }

    if owned_unit.is_some() {
        match system_service_logs_for(host, data_dir, lines) {
            Ok(text) => {
                let source = format!("system ({})", autostart_kind(host.platform()));
                return print_logs_output(&source, &text, json);
            }
            Err(err) => {
                if log_path.is_file() {
                    if let Ok(raw) = fs::read_to_string(&log_path) {
                        let tail = tail_text(&raw, lines);
                        return print_logs_output(&log_path.display().to_string(), &tail, json);
                    }
                }
                return emit_error(&format!("Could not read system logs: {err}"), json, 1);
            }
        }
    }

    if !log_path.is_file() {
        if json {
            return print_json(&ServiceLogsOutput {
                source: log_path.display().to_string(),
                lines: Vec::new(),
            });
        }
        out_line(&format!(
            "No service log file found at {} yet.",
            log_path.display()
        ))?;
        return Ok(ExitCode::SUCCESS);
    }

    match fs::read_to_string(&log_path) {
        Ok(raw) => {
            let tail = tail_text(&raw, lines);
            print_logs_output(&log_path.display().to_string(), &tail, json)
        }
        Err(err) => emit_error(
            &format!("Could not read log file {}: {err}", log_path.display()),
            json,
            1,
        ),
    }
}

fn print_logs_output(source: &str, text: &str, json: bool) -> io::Result<ExitCode> {
    if json {
        let lines: Vec<String> = text.lines().map(ToOwned::to_owned).collect();
        return print_json(&ServiceLogsOutput {
            source: source.to_string(),
            lines,
        });
    }
    if text.is_empty() {
        out_line("No log lines recorded yet.")?;
    } else {
        out_str(text)?;
        if !text.ends_with('\n') {
            out_line("")?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

enum DetachedStopOutcome {
    Stopped(u32),
    AlreadyStopped(String),
    Error(String),
}

fn stop_detached(
    runtime: &dyn ServiceRuntime,
    data_dir: &Path,
    url: &str,
) -> io::Result<DetachedStopOutcome> {
    let pid_path = data_dir.join(PID_FILE_NAME);
    let Some(pid) = read_pid_file(&pid_path) else {
        return Ok(DetachedStopOutcome::AlreadyStopped(format!("Eva is not running at {url}.")));
    };

    match runtime.verify_eva_d_pid(pid) {
        ProcessIdentity::EvaDaemon => {
            if let Err(err) = runtime.terminate_pid(pid) {
                return Ok(DetachedStopOutcome::Error(err));
            }
            let _ = fs::remove_file(&pid_path);
            Ok(DetachedStopOutcome::Stopped(pid))
        }
        ProcessIdentity::NotRunning => {
            let _ = fs::remove_file(&pid_path);
            Ok(DetachedStopOutcome::AlreadyStopped(format!(
                "Eva's background service (PID {pid}) was already not running; removed stale PID file."
            )))
        }
        ProcessIdentity::OtherProcess(other) => Ok(DetachedStopOutcome::Error(format!(
            "Refusing to stop PID {pid} from {}: that process is '{other}', not eva-d.",
            pid_path.display()
        ))),
    }
}

fn read_pid_file(path: &Path) -> Option<u32> {
    let raw = fs::read_to_string(path).ok()?;
    raw.trim().parse::<u32>().ok().filter(|&p| p > 0)
}

fn tail_text(text: &str, max_lines: usize) -> String {
    if max_lines == 0 {
        return String::new();
    }
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(max_lines);
    let mut out = all[start..].join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

pub(crate) fn probe_health_http(host: &str, port: u16) -> HealthStatus {
    let addr = match resolve_socket_addr(host, port) {
        Ok(a) => a,
        Err(err) => return HealthStatus::NotAnswering(err),
    };
    let mut stream = match TcpStream::connect_timeout(&addr, HEALTH_TIMEOUT) {
        Ok(s) => s,
        Err(e) => return HealthStatus::NotAnswering(format!("connection refused or timed out: {e}")),
    };
    let _ = stream.set_read_timeout(Some(HEALTH_TIMEOUT));
    let _ = stream.set_write_timeout(Some(HEALTH_TIMEOUT));

    let host_header = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let request = format!(
        "GET /api/health HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n\r\n"
    );
    if let Err(e) = stream.write_all(request.as_bytes()) {
        return HealthStatus::NotAnswering(format!("could not send health request: {e}"));
    }
    let _ = stream.flush();

    let mut raw = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if raw.len() >= 16_384 {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    if raw.is_empty() {
        return HealthStatus::NotAnswering("empty response from daemon".to_string());
    }

    let text = String::from_utf8_lossy(&raw);
    let (head, body) = match text.split_once("\r\n\r\n") {
        Some((h, b)) => (h, b),
        None => match text.split_once("\n\n") {
            Some((h, b)) => (h, b),
            None => (text.as_ref(), ""),
        },
    };
    let status_line = head.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok());

    match status_code {
        Some(200..=399) => {
            let info = parse_health_body(body);
            HealthStatus::Answering(info)
        }
        Some(code) => HealthStatus::NotAnswering(format!("daemon returned HTTP {code}")),
        None => HealthStatus::NotAnswering("unexpected response from daemon".to_string()),
    }
}

fn parse_health_body(body: &str) -> HealthInfo {
    let parsed: Option<Value> = serde_json::from_str(body.trim()).ok();
    let Some(doc) = parsed else {
        return HealthInfo {
            version: None,
            started_at: None,
            status: None,
            data_dir: None,
        };
    };
    let version = doc
        .get("version")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let started_at = doc
        .get("started_at")
        .or_else(|| doc.get("since"))
        .or_else(|| doc.get("started"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let status = doc
        .get("status")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let data_dir = doc
        .get("data_dir")
        .or_else(|| doc.get("eva_home"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    HealthInfo {
        version,
        started_at,
        status,
        data_dir,
    }
}

fn resolve_socket_addr(host: &str, port: u16) -> Result<SocketAddr, String> {
    (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("could not resolve {host}:{port}: {e}"))?
        .next()
        .ok_or_else(|| format!("could not resolve {host}:{port}"))
}

fn is_eva_d_name(name: &str) -> bool {
    let base = Path::new(name.trim())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(name.trim());
    base.eq_ignore_ascii_case("eva-d") || base.eq_ignore_ascii_case("eva-d.exe")
}

fn inspect_pid(pid: u32) -> ProcessIdentity {
    #[cfg(target_os = "linux")]
    {
        let proc_dir = PathBuf::from(format!("/proc/{pid}"));
        if !proc_dir.exists() {
            return ProcessIdentity::NotRunning;
        }
        if let Ok(comm) = fs::read_to_string(proc_dir.join("comm")) {
            let trimmed = comm.trim();
            if is_eva_d_name(trimmed) {
                return ProcessIdentity::EvaDaemon;
            }
            if let Ok(cmdline) = fs::read(proc_dir.join("cmdline")) {
                if let Some(first) = cmdline.split(|&b| b == 0).next() {
                    let arg0 = String::from_utf8_lossy(first);
                    if is_eva_d_name(&arg0) {
                        return ProcessIdentity::EvaDaemon;
                    }
                }
            }
            return ProcessIdentity::OtherProcess(trimmed.to_string());
        }
        ProcessIdentity::NotRunning
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let Some(exe) = program_lookup::find_program("ps") else {
            return ProcessIdentity::NotRunning;
        };
        let Ok(out) = Command::new(&exe)
            .args(["-p", &pid.to_string(), "-o", "comm="])
            .output()
        else {
            return ProcessIdentity::NotRunning;
        };
        if !out.status.success() {
            return ProcessIdentity::NotRunning;
        }
        let comm = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if comm.is_empty() {
            return ProcessIdentity::NotRunning;
        }
        if is_eva_d_name(&comm) {
            ProcessIdentity::EvaDaemon
        } else {
            ProcessIdentity::OtherProcess(comm)
        }
    }
    #[cfg(windows)]
    {
        let Some(exe) = program_lookup::find_program("tasklist") else {
            return ProcessIdentity::NotRunning;
        };
        let mut cmd = Command::new(&exe);
        cmd.args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .stdin(Stdio::null());
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let Ok(out) = cmd.output() else {
            return ProcessIdentity::NotRunning;
        };
        if !out.status.success() {
            return ProcessIdentity::NotRunning;
        }
        let line = String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        if line.is_empty() || !line.starts_with('"') {
            return ProcessIdentity::NotRunning;
        }
        let image = line
            .split(',')
            .next()
            .unwrap_or("")
            .trim_matches('"')
            .to_string();
        if is_eva_d_name(&image) {
            ProcessIdentity::EvaDaemon
        } else {
            ProcessIdentity::OtherProcess(image)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    use eva_doctor::{DoctorError, Row};
    use eva_endpoints::ScanResult;
    use eva_setup::{systemd_unit_path, CommandOutput, SYSTEMD_UNIT_NAME};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "eva-service-cmd-{tag}-{}-{nanos}",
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
        platform: Platform,
        home: PathBuf,
        commands: Mutex<Vec<(String, Vec<String>)>>,
        command_stdout: String,
        _dir: TempDir,
    }

    impl FakeHost {
        fn new(tag: &str, platform: Platform) -> Self {
            let dir = TempDir::new(tag);
            let home = dir.0.join("home");
            fs::create_dir_all(&home).unwrap();
            Self {
                platform,
                home,
                commands: Mutex::new(Vec::new()),
                command_stdout: String::new(),
                _dir: dir,
            }
        }

        fn recorded(&self) -> Vec<(String, Vec<String>)> {
            self.commands.lock().unwrap().clone()
        }
    }

    impl SetupHost for FakeHost {
        fn platform(&self) -> Platform {
            self.platform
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
        fn create_dir_all(&self, path: &Path, _owner_only: bool) -> io::Result<()> {
            fs::create_dir_all(path)
        }
        fn write_file(&self, path: &Path, content: &str, _owner_only: bool) -> io::Result<()> {
            if let Some(p) = path.parent() {
                fs::create_dir_all(p)?;
            }
            fs::write(path, content)
        }
        fn remove_file(&self, path: &Path) -> io::Result<()> {
            fs::remove_file(path)
        }
        fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
            fs::remove_dir_all(path)
        }
        fn path_mode(&self, _path: &Path) -> io::Result<Option<u32>> {
            Ok(Some(0o700))
        }
        fn set_mode(&self, _path: &Path, _mode: u32) -> io::Result<()> {
            Ok(())
        }
        fn run_command(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
            self.commands.lock().unwrap().push((
                program.to_string(),
                args.iter().map(|s| (*s).to_string()).collect(),
            ));
            Ok(CommandOutput {
                success: true,
                status_code: Some(0),
                stdout: self.command_stdout.clone(),
                stderr: String::new(),
            })
        }
        fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String> {
            buf.fill(0x11);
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
            Ok(Vec::new())
        }
    }

    struct FakeRuntime {
        health_queue: RefCell<VecDeque<HealthStatus>>,
        default_health: HealthStatus,
        pid_identity: ProcessIdentity,
        terminated: RefCell<Vec<u32>>,
        started_after: RefCell<Vec<u32>>,
        startup_app: bool,
    }

    impl FakeRuntime {
        fn new(default_health: HealthStatus) -> Self {
            Self {
                health_queue: RefCell::new(VecDeque::new()),
                default_health,
                pid_identity: ProcessIdentity::EvaDaemon,
                terminated: RefCell::new(Vec::new()),
                started_after: RefCell::new(Vec::new()),
                startup_app: false,
            }
        }
    }

    impl ServiceRuntime for FakeRuntime {
        fn probe_health(&self, _host: &str, _port: u16) -> HealthStatus {
            self.health_queue
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| self.default_health.clone())
        }

        fn verify_eva_d_pid(&self, _pid: u32) -> ProcessIdentity {
            self.pid_identity.clone()
        }

        fn starts_at_sign_in(&self, _data_dir: &Path, _home: &Path) -> bool {
            self.startup_app
        }

        fn terminate_pid(&self, pid: u32) -> Result<(), String> {
            self.terminated.borrow_mut().push(pid);
            Ok(())
        }
        fn start_again(&self, stopped: u32) -> Result<(), String> {
            self.started_after.borrow_mut().push(stopped);
            Ok(())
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

    #[test]
    fn start_without_unit_fails_when_not_running_and_succeeds_when_already_answering() {
        let host = FakeHost::new("no-unit-start", Platform::Linux);
        let data_dir = host.home.join(".eva-runtime");
        fs::create_dir_all(&data_dir).unwrap();
        let style = Style { color: false };

        let down = FakeRuntime::new(HealthStatus::NotAnswering("connection refused".into()));
        let code = run_service_with(
            &host,
            &down,
            &data_dir,
            Path::new("/usr/local/bin/eva-d"),
            ServiceAction::Start,
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(1));

        let up = FakeRuntime::new(HealthStatus::Answering(HealthInfo {
            version: Some(CLI_VERSION.into()),
            started_at: Some("2026-12-04T00:00:00Z".into()),
            status: Some("ok".into()),
            data_dir: Some(data_dir.display().to_string()),
        }));
        let code = run_service_with(
            &host,
            &up,
            &data_dir,
            Path::new("/usr/local/bin/eva-d"),
            ServiceAction::Start,
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
    }

    #[test]
    fn status_names_what_starts_eva_at_sign_in() {
        let host = FakeHost::new("startup-app", Platform::Windows);
        let mut runtime = FakeRuntime::new(HealthStatus::NotAnswering("connection refused".into()));
        let by = |runtime: &FakeRuntime, unit: AutostartStatus| started_by(&host, runtime, Path::new("eva-home"), &unit);
        assert_eq!(by(&runtime, AutostartStatus::NotRegistered), None);
        runtime.startup_app = true;
        assert_eq!(by(&runtime, AutostartStatus::NotRegistered), Some("Windows startup apps"));
        let task = AutostartStatus::Owned { unit_name: "EvaDaemon".into(), unit_path: None, daemon_bin: None };
        assert_eq!(by(&runtime, task), Some("Windows sign-in scheduled task"));
    }

    #[test]
    fn windows_start_hint_prefers_bundled_daemon_even_with_another_on_path() {
        let host = FakeHost::new("windows-hint", Platform::Windows);
        let bin = Path::new(r"C:\Program Files\Eva's tools\eva-d.exe");
        let data = Path::new(r"C:\Data\Eva & work");
        let hint = no_unit_start_message(&host, data, bin, true);
        assert_eq!(hint, no_unit_start_message(&host, data, bin, false));
        assert!(hint.contains("separate PowerShell window"), "{hint}");
        assert!(hint.contains(
            r"$env:EVA_HOME='C:\Data\Eva & work'; & 'C:\Program Files\Eva''s tools\eva-d.exe'"
        ));
        assert_eq!(
            hint.matches(r"$env:EVA_HOME='C:\Data\Eva & work'").count(),
            2
        );
    }

    #[test]
    fn daemon_not_answering_hint_varies_by_unit_home_and_path() {
        let host = FakeHost::new("hint-cases", Platform::Linux);
        let default_dir = host.home.join(".eva-runtime");
        let custom_dir = host.home.join("custom-eva");
        let daemon_bin = Path::new("/opt/eva/bin/eva-d");
        let url = "http://127.0.0.1:4311";
        let setup = |dir: &Path| eva_cli_command(Platform::Linux, &host.home_dir(), dir, "setup");

        // No unit, default home, eva-d on PATH
        let msg = daemon_not_answering_message(url, &host, &default_dir, daemon_bin, true);
        assert_eq!(
            msg,
            format!("Eva is not running at http://127.0.0.1:4311. Start her with `eva-d`, or run `{}` so that she starts with this computer.", setup(&default_dir))
        );

        // No unit, default home, eva-d not on PATH
        let msg = daemon_not_answering_message(url, &host, &default_dir, daemon_bin, false);
        assert_eq!(
            msg,
            format!("Eva is not running at http://127.0.0.1:4311. Start her with `/opt/eva/bin/eva-d`, or run `{}` so that she starts with this computer.", setup(&default_dir))
        );

        // The folder is quoted the way the message quotes it (a Windows temp path has `\` and `~`).
        let quoted_custom =
            crate::setup_cmd::shell_quote(Platform::Linux, &custom_dir.display().to_string());
        // No unit, non-default home, eva-d on PATH
        let msg = daemon_not_answering_message(url, &host, &custom_dir, daemon_bin, true);
        assert_eq!(
            msg,
            format!(
                "Eva is not running at http://127.0.0.1:4311. Start her with `EVA_HOME={} eva-d`, or run `{}` so that she starts with this computer.",
                quoted_custom,
                setup(&custom_dir)
            )
        );

        // No unit, non-default home, eva-d not on PATH
        let msg = daemon_not_answering_message(url, &host, &custom_dir, daemon_bin, false);
        assert_eq!(
            msg,
            format!(
                "Eva is not running at http://127.0.0.1:4311. Start her with `EVA_HOME={} /opt/eva/bin/eva-d`, or run `{}` so that she starts with this computer.",
                quoted_custom,
                setup(&custom_dir)
            )
        );

        // With registered unit -> keeps `eva service start`
        let unit_path = systemd_unit_path(&host.home_dir());
        let unit_content = eva_setup::render_systemd_unit(daemon_bin, &default_dir);
        host.write_file(&unit_path, &unit_content, false).unwrap();
        let msg = daemon_not_answering_message(url, &host, &default_dir, daemon_bin, false);
        assert_eq!(
            msg,
            format!("Eva is not running at http://127.0.0.1:4311. Start her with `{}`.", eva_cli_command(Platform::Linux, &host.home_dir(), &default_dir, "service start"))
        );
    }

    #[test]
    fn version_mismatch_note_reports_older_newer_and_none_when_equal() {
        assert_eq!(version_mismatch_note("0.10.0", "0.10.0"), None);
        let older = version_mismatch_note("0.9.6", "0.10.0").unwrap();
        assert!(older.contains("older"), "older: {older}");
        assert!(older.contains("restart"), "older: {older}");
        let newer = version_mismatch_note("0.11.0", "0.10.0").unwrap();
        assert!(newer.contains("newer"), "newer: {newer}");
        assert!(newer.contains("restart"), "newer: {newer}");
    }

    #[test]
    fn detached_stop_verifies_eva_d_and_refuses_other_process() {
        let host = FakeHost::new("detached-stop", Platform::Linux);
        let data_dir = host.home.join(".eva-runtime");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(data_dir.join(PID_FILE_NAME), "9999\n").unwrap();

        // Non-eva-d process: must refuse and never terminate.
        let mut wrong = FakeRuntime::new(HealthStatus::NotAnswering("down".into()));
        wrong.pid_identity = ProcessIdentity::OtherProcess("bash".into());
        let style = Style { color: false };
        let code = run_service_with(
            &host,
            &wrong,
            &data_dir,
            Path::new("/usr/local/bin/eva-d"),
            ServiceAction::Stop,
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::from(1));
        assert!(wrong.terminated.borrow().is_empty());
        assert!(data_dir.join(PID_FILE_NAME).exists());

        // Verified eva-d process: terminates and removes PID file.
        let right = FakeRuntime::new(HealthStatus::NotAnswering("down".into()));
        let code = run_service_with(
            &host,
            &right,
            &data_dir,
            Path::new("/usr/local/bin/eva-d"),
            ServiceAction::Stop,
            false,
            &style,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        assert_eq!(*right.terminated.borrow(), vec![9999]);
        assert!(!data_dir.join(PID_FILE_NAME).exists());
    }

    #[test]
    fn an_eva_without_a_start_up_unit_restarts_and_one_in_a_terminal_is_left_to_it() {
        let host = FakeHost::new("detached-restart", Platform::Linux);
        let data_dir = host.home.join(".eva-runtime");
        fs::create_dir_all(&data_dir).unwrap();
        let style = Style { color: false };
        let run = |runtime: &FakeRuntime, action| {
            run_service_with(&host, runtime, &data_dir, Path::new("/usr/local/bin/eva-d"), action, false, &style).unwrap()
        };
        let up = || {
            FakeRuntime::new(HealthStatus::Answering(HealthInfo {
                version: Some(CLI_VERSION.into()),
                started_at: None,
                status: Some("ok".into()),
                data_dir: Some(data_dir.display().to_string()),
            }))
        };

        // Started by `eva open --start` or the menu of `eva`: those leave the PID.
        fs::write(data_dir.join(PID_FILE_NAME), "9999\n").unwrap();
        let ours = up();
        assert_eq!(run(&ours, ServiceAction::Restart), ExitCode::SUCCESS);
        assert_eq!((ours.terminated.take(), ours.started_after.take()), (vec![9999], vec![9999]));

        // Started as `eva-d` in a terminal: it runs, so "stopped" would be wrong.
        let by_hand = up();
        for action in [ServiceAction::Stop, ServiceAction::Restart] {
            assert_eq!(run(&by_hand, action), ExitCode::from(1));
        }
        assert!(by_hand.terminated.borrow().is_empty() && by_hand.started_after.borrow().is_empty());
        // Nothing runs, nothing to stop.
        assert_eq!(run(&FakeRuntime::new(HealthStatus::NotAnswering("down".into())), ServiceAction::Stop), ExitCode::SUCCESS);
    }

    #[test]
    fn system_managed_service_uses_systemctl_when_autostart_registered() {
        let mut host = FakeHost::new("systemd-managed", Platform::Linux);
        host.command_stdout = "eva-d ready\n".into();
        let data_dir = host.home.join(".eva-runtime");
        let unit_path = systemd_unit_path(&host.home_dir());
        let unit_content =
            eva_setup::render_systemd_unit(Path::new("/usr/local/bin/eva-d"), &data_dir);
        host.write_file(&unit_path, &unit_content, false).unwrap();

        let runtime = FakeRuntime::new(HealthStatus::Answering(HealthInfo {
            version: Some("0.9.6".into()),
            started_at: None,
            status: Some("ok".into()),
            data_dir: Some(data_dir.display().to_string()),
        }));
        let style = Style { color: false };

        assert_eq!(
            run_service_with(
                &host,
                &runtime,
                &data_dir,
                Path::new("/usr/local/bin/eva-d"),
                ServiceAction::Start,
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_service_with(
                &host,
                &runtime,
                &data_dir,
                Path::new("/usr/local/bin/eva-d"),
                ServiceAction::Stop,
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_service_with(
                &host,
                &runtime,
                &data_dir,
                Path::new("/usr/local/bin/eva-d"),
                ServiceAction::Restart,
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );
        assert_eq!(
            run_service_with(
                &host,
                &runtime,
                &data_dir,
                Path::new("/usr/local/bin/eva-d"),
                ServiceAction::Logs {
                    follow: false,
                    lines: 10,
                },
                false,
                &style,
            )
            .unwrap(),
            ExitCode::SUCCESS
        );

        assert_eq!(
            host.recorded(),
            vec![
                (
                    "systemctl".into(),
                    vec!["--user".into(), "start".into(), SYSTEMD_UNIT_NAME.into()]
                ),
                (
                    "systemctl".into(),
                    vec!["--user".into(), "stop".into(), SYSTEMD_UNIT_NAME.into()]
                ),
                (
                    "systemctl".into(),
                    vec!["--user".into(), "restart".into(), SYSTEMD_UNIT_NAME.into()]
                ),
                (
                    "journalctl".into(),
                    vec![
                        "--user".into(),
                        "-u".into(),
                        SYSTEMD_UNIT_NAME.into(),
                        "-n".into(),
                        "10".into(),
                        "--no-pager".into(),
                    ]
                ),
            ]
        );
    }

    #[test]
    fn parses_health_json_fields() {
        let info = parse_health_body(
            r#"{"service":"eva-d","version":"0.9.6","started_at":"2026-12-04T01:02:03Z","status":"ok","data_dir":"/home/user/.eva-runtime"}"#,
        );
        assert_eq!(info.version.as_deref(), Some("0.9.6"));
        assert_eq!(info.started_at.as_deref(), Some("2026-12-04T01:02:03Z"));
        assert_eq!(info.status.as_deref(), Some("ok"));
        assert_eq!(info.data_dir.as_deref(), Some("/home/user/.eva-runtime"));
    }

    #[test]
    fn foreign_copy_and_foreign_unit_are_not_touched() {
        let host = FakeHost::new("foreign-copy", Platform::Linux);
        let other_dir = host.home.join(".eva-other");
        let my_dir = host.home.join(".eva-mine");
        fs::create_dir_all(&my_dir).unwrap();

        // Foreign systemd unit pointing at other_dir
        let unit_path = systemd_unit_path(&host.home_dir());
        let unit_content =
            eva_setup::render_systemd_unit(Path::new("/usr/local/bin/eva-d"), &other_dir);
        host.write_file(&unit_path, &unit_content, false).unwrap();

        // Daemon answering on default port with other_dir
        let runtime = FakeRuntime::new(HealthStatus::Answering(HealthInfo {
            version: Some("0.9.6".into()),
            started_at: None,
            status: Some("ok".into()),
            data_dir: Some(other_dir.display().to_string()),
        }));
        let style = Style { color: false };

        for action in [
            ServiceAction::Start,
            ServiceAction::Stop,
            ServiceAction::Restart,
        ] {
            let code = run_service_with(
                &host,
                &runtime,
                &my_dir,
                Path::new("/usr/local/bin/eva-d"),
                action,
                false,
                &style,
            )
            .unwrap();
            assert_eq!(code, ExitCode::from(1));
        }
        assert!(host.recorded().is_empty());
        assert!(runtime.terminated.borrow().is_empty());
    }

    #[test]
    fn older_daemon_without_data_dir_and_no_local_config_is_other_copy_for_both_status_and_doctor() {
        let host = FakeHost::new("older-daemon-no-dir", Platform::Linux);
        let my_dir = host.home.join(".eva-mine");
        fs::create_dir_all(&my_dir).unwrap();
        // No eva.toml in my_dir, and an older daemon answers /api/health without data_dir.
        let runtime = FakeRuntime::new(HealthStatus::Answering(HealthInfo {
            version: Some("0.9.5".into()),
            started_at: None,
            status: Some("ok".into()),
            data_dir: None,
        }));

        let probe = probe_daemon_identity(&runtime, &my_dir).unwrap();
        assert_eq!(
            probe.identity,
            DaemonIdentity::OtherCopy { reported_dir: None }
        );
        let other = detect_other_running_copy_for(&runtime, &my_dir).unwrap();
        assert_eq!(other.url, probe.url);
        assert_eq!(other.reported_dir, None);
    }

    #[test]
    fn collect_lane_statuses_reports_vertex_key_lane_without_gcloud() {
        let host = FakeHost::new("vertex-key-status", Platform::Linux);
        let data_dir = host.home.join(".eva-runtime");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(
            data_dir.join("eva.toml"),
            "\
[[lanes]]
id = \"g-key\"
label = \"Vertex Key\"
kind = \"vertex\"
enabled = true
model = \"gemini-4-neon\"
api_key_env = \"DEMO_VERTEX_STATUS_KEY\"
",
        )
        .unwrap();
        let configured = crate::try_load_configured_lanes(&data_dir, false).unwrap();
        assert!(configured[0].key_spec.is_some());

        // Missing key: warns about missing API key (never asks gcloud).
        let missing = collect_lane_statuses(&data_dir, &configured, false, None);
        assert_eq!(missing[0].status, "warn");
        assert!(
            missing[0].note.as_deref().unwrap_or("").contains("API key missing"),
            "{:?}",
            missing[0].note
        );

        // Present in secrets.env: ok.
        fs::write(
            data_dir.join("secrets.env"),
            "DEMO_VERTEX_STATUS_KEY=demo-google-key-1\n",
        )
        .unwrap();
        let ready = collect_lane_statuses(&data_dir, &configured, false, None);
        assert_eq!(ready[0].status, "ok");
        assert_eq!(ready[0].note, None);
    }
}

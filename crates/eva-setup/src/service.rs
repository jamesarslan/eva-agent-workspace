//! System service-manager helpers behind [`SetupHost`] (systemd, launchd, Windows Task Scheduler).

use std::path::{Path, PathBuf};

use crate::host::{Platform, SetupHost};
use crate::units::{
    derived_launchd_label, derived_systemd_unit_name, derived_windows_task_name,
    launchd_plist_path, launchd_plist_path_for, parse_launchd_plist_target,
    parse_systemd_unit_target, parse_windows_task_target, paths_match, systemd_unit_path,
    systemd_unit_path_for, windows_end_task_args, windows_end_task_args_for,
    windows_query_task_args, windows_query_task_args_for, windows_query_task_verbose_args_for,
    windows_run_task_args, windows_run_task_args_for, UnitTarget, LAUNCHD_LABEL,
    SYSTEMD_UNIT_NAME, WINDOWS_TASK_NAME,
};

/// Ownership status of Eva's start-up unit with respect to a specific data folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutostartStatus {
    /// A start-up unit exists and explicitly points at this data folder.
    Owned {
        unit_name: String,
        unit_path: Option<PathBuf>,
        daemon_bin: Option<PathBuf>,
    },
    /// A start-up unit exists under the default name, but points at a different data folder.
    OtherCopy {
        unit_name: String,
        unit_path: Option<PathBuf>,
        other_data_dir: Option<PathBuf>,
    },
    /// No start-up unit is registered for this data folder.
    NotRegistered,
}

/// Query a named Windows scheduled task; returns `Some(UnitTarget)` if it exists, `None` if absent.
pub(crate) fn query_windows_task(host: &dyn SetupHost, task_name: &str) -> Option<UnitTarget> {
    let owned = windows_query_task_args_for(task_name);
    let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
    let out = host.run_command("schtasks", &refs).ok()?;
    if !out.success {
        return None;
    }
    if out.stdout.trim().is_empty() {
        return Some(UnitTarget::default());
    }
    let parsed = parse_windows_task_target(&out.stdout);
    if parsed.data_dir.is_some() || parsed.daemon_bin.is_some() {
        return Some(parsed);
    }
    let verbose = windows_query_task_verbose_args_for(task_name);
    let vrefs: Vec<&str> = verbose.iter().map(String::as_str).collect();
    if let Ok(vout) = host.run_command("schtasks", &vrefs) {
        if vout.success {
            return Some(parse_windows_task_target(&vout.stdout));
        }
    }
    Some(UnitTarget::default())
}

/// Inspect whether a start-up unit is registered for `data_dir`, belongs to another copy, or is absent.
pub fn autostart_status_for(host: &dyn SetupHost, data_dir: &Path) -> AutostartStatus {
    let home = host.home_dir();
    match host.platform() {
        Platform::Linux => {
            let default_path = systemd_unit_path_for(&home, SYSTEMD_UNIT_NAME);
            let mut default_other = None;
            if host.exists(&default_path) {
                let target = host
                    .read_to_string(&default_path)
                    .map(|raw| parse_systemd_unit_target(&raw))
                    .unwrap_or_default();
                if target.matches_data_dir(data_dir) {
                    return AutostartStatus::Owned {
                        unit_name: SYSTEMD_UNIT_NAME.to_string(),
                        unit_path: Some(default_path),
                        daemon_bin: target.daemon_bin,
                    };
                }
                default_other = Some(AutostartStatus::OtherCopy {
                    unit_name: SYSTEMD_UNIT_NAME.to_string(),
                    unit_path: Some(default_path),
                    other_data_dir: target.data_dir,
                });
            }
            let derived_name = derived_systemd_unit_name(data_dir);
            let derived_path = systemd_unit_path_for(&home, &derived_name);
            if host.exists(&derived_path) {
                let target = host
                    .read_to_string(&derived_path)
                    .map(|raw| parse_systemd_unit_target(&raw))
                    .unwrap_or_default();
                if target.matches_data_dir(data_dir) {
                    return AutostartStatus::Owned {
                        unit_name: derived_name,
                        unit_path: Some(derived_path),
                        daemon_bin: target.daemon_bin,
                    };
                }
            }
            default_other.unwrap_or(AutostartStatus::NotRegistered)
        }
        Platform::MacOs => {
            let default_path = launchd_plist_path_for(&home, LAUNCHD_LABEL);
            let mut default_other = None;
            if host.exists(&default_path) {
                let target = host
                    .read_to_string(&default_path)
                    .map(|raw| parse_launchd_plist_target(&raw))
                    .unwrap_or_default();
                if target.matches_data_dir(data_dir) {
                    return AutostartStatus::Owned {
                        unit_name: LAUNCHD_LABEL.to_string(),
                        unit_path: Some(default_path),
                        daemon_bin: target.daemon_bin,
                    };
                }
                default_other = Some(AutostartStatus::OtherCopy {
                    unit_name: LAUNCHD_LABEL.to_string(),
                    unit_path: Some(default_path),
                    other_data_dir: target.data_dir,
                });
            }
            let derived_label = derived_launchd_label(data_dir);
            let derived_path = launchd_plist_path_for(&home, &derived_label);
            if host.exists(&derived_path) {
                let target = host
                    .read_to_string(&derived_path)
                    .map(|raw| parse_launchd_plist_target(&raw))
                    .unwrap_or_default();
                if target.matches_data_dir(data_dir) {
                    return AutostartStatus::Owned {
                        unit_name: derived_label,
                        unit_path: Some(derived_path),
                        daemon_bin: target.daemon_bin,
                    };
                }
            }
            default_other.unwrap_or(AutostartStatus::NotRegistered)
        }
        Platform::Windows => {
            let mut default_other = None;
            if let Some(target) = query_windows_task(host, WINDOWS_TASK_NAME) {
                if target.matches_data_dir(data_dir) {
                    return AutostartStatus::Owned {
                        unit_name: WINDOWS_TASK_NAME.to_string(),
                        unit_path: None,
                        daemon_bin: target.daemon_bin,
                    };
                }
                default_other = Some(AutostartStatus::OtherCopy {
                    unit_name: WINDOWS_TASK_NAME.to_string(),
                    unit_path: None,
                    other_data_dir: target.data_dir,
                });
            }
            let derived_name = derived_windows_task_name(data_dir);
            if let Some(target) = query_windows_task(host, &derived_name) {
                if target.matches_data_dir(data_dir) {
                    return AutostartStatus::Owned {
                        unit_name: derived_name,
                        unit_path: None,
                        daemon_bin: target.daemon_bin,
                    };
                }
            }
            default_other.unwrap_or(AutostartStatus::NotRegistered)
        }
    }
}

/// The data folder of the Eva that this program belongs to: `--home`, then `EVA_HOME`, then the usual one.
pub fn own_data_dir(home: &Path) -> PathBuf {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let env = std::env::var("EVA_HOME").ok();
    data_dir_from(&args, env.as_deref(), home)
}

fn data_dir_from(args: &[String], env: Option<&str>, home: &Path) -> PathBuf {
    let given = args.iter().enumerate().find_map(|(i, arg)| {
        if arg == "--home" { args.get(i + 1).map(String::as_str) } else { arg.strip_prefix("--home=") }
    });
    given.or(env).map(str::trim).filter(|dir| !dir.is_empty()).map_or_else(|| home.join(".eva-runtime"), PathBuf::from)
}

/// Returns `true` only when a start-up unit exists and points at `data_dir`.
pub fn is_autostart_registered_for(host: &dyn SetupHost, data_dir: &Path) -> bool {
    matches!(
        autostart_status_for(host, data_dir),
        AutostartStatus::Owned { .. }
    )
}

fn resolve_owned_unit(
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: Option<&Path>,
    verb: &str,
) -> Result<(String, Option<PathBuf>), String> {
    match autostart_status_for(host, data_dir) {
        AutostartStatus::Owned {
            unit_name,
            unit_path,
            daemon_bin: unit_bin,
        } => {
            if let (Some(expected), Some(actual)) = (daemon_bin, unit_bin.as_deref()) {
                if !paths_match(actual, expected) {
                    return Err(format!(
                        "Start-up unit ({unit_name}) belongs to a different eva-d binary ({}) and will not be {verb}.",
                        actual.display()
                    ));
                }
            }
            Ok((unit_name, unit_path))
        }
        AutostartStatus::OtherCopy {
            unit_name,
            other_data_dir,
            ..
        } => {
            let suffix = other_data_dir
                .map(|p| format!(" ({})", p.display()))
                .unwrap_or_default();
            Err(format!(
                "Another copy of Eva owns the start-up unit ({unit_name}{suffix}); it will not be {verb}."
            ))
        }
        AutostartStatus::NotRegistered => Err(format!(
            "No start-up unit is registered for data folder {}.",
            data_dir.display()
        )),
    }
}

/// Start the start-up unit owned by `data_dir` (and `daemon_bin` when supplied).
pub fn system_service_start_for(
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: Option<&Path>,
) -> Result<String, String> {
    let (unit_name, unit_path) = resolve_owned_unit(host, data_dir, daemon_bin, "started")?;
    match host.platform() {
        Platform::Linux => {
            run_service_cmd(host, "systemctl", &["--user", "start", &unit_name])?;
            Ok(format!("Started {unit_name} via systemd."))
        }
        Platform::MacOs => {
            let plist = unit_path.unwrap_or_else(|| launchd_plist_path_for(&host.home_dir(), &unit_name));
            let path_str = plist.to_string_lossy().into_owned();
            run_service_cmd(host, "launchctl", &["load", "-w", &path_str])?;
            Ok(format!("Loaded launchd agent at {}.", plist.display()))
        }
        Platform::Windows => {
            let owned = windows_run_task_args_for(&unit_name);
            let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            run_service_cmd(host, "schtasks", &refs)?;
            Ok(format!("Started Windows scheduled task ({unit_name})."))
        }
    }
}

/// Stop the start-up unit owned by `data_dir` (and `daemon_bin` when supplied).
pub fn system_service_stop_for(
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: Option<&Path>,
) -> Result<String, String> {
    let (unit_name, unit_path) = resolve_owned_unit(host, data_dir, daemon_bin, "stopped")?;
    match host.platform() {
        Platform::Linux => {
            run_service_cmd(host, "systemctl", &["--user", "stop", &unit_name])?;
            Ok(format!("Stopped {unit_name} via systemd."))
        }
        Platform::MacOs => {
            let plist = unit_path.unwrap_or_else(|| launchd_plist_path_for(&host.home_dir(), &unit_name));
            let path_str = plist.to_string_lossy().into_owned();
            run_service_cmd(host, "launchctl", &["unload", &path_str])?;
            Ok(format!("Unloaded launchd agent at {}.", plist.display()))
        }
        Platform::Windows => {
            let owned = windows_end_task_args_for(&unit_name);
            let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            run_service_cmd(host, "schtasks", &refs)?;
            Ok(format!("Stopped Windows scheduled task ({unit_name})."))
        }
    }
}

/// Restart the start-up unit owned by `data_dir` (and `daemon_bin` when supplied).
pub fn system_service_restart_for(
    host: &dyn SetupHost,
    data_dir: &Path,
    daemon_bin: Option<&Path>,
) -> Result<String, String> {
    let (unit_name, unit_path) = resolve_owned_unit(host, data_dir, daemon_bin, "restarted")?;
    match host.platform() {
        Platform::Linux => {
            run_service_cmd(host, "systemctl", &["--user", "restart", &unit_name])?;
            Ok(format!("Restarted {unit_name} via systemd."))
        }
        Platform::MacOs => {
            let plist = unit_path.unwrap_or_else(|| launchd_plist_path_for(&host.home_dir(), &unit_name));
            let path_str = plist.to_string_lossy().into_owned();
            let _ = host.run_command("launchctl", &["unload", &path_str]);
            run_service_cmd(host, "launchctl", &["load", "-w", &path_str])?;
            Ok(format!("Restarted launchd agent at {}.", plist.display()))
        }
        Platform::Windows => {
            let end_owned = windows_end_task_args_for(&unit_name);
            let end_refs: Vec<&str> = end_owned.iter().map(String::as_str).collect();
            let _ = host.run_command("schtasks", &end_refs);
            let run_owned = windows_run_task_args_for(&unit_name);
            let run_refs: Vec<&str> = run_owned.iter().map(String::as_str).collect();
            run_service_cmd(host, "schtasks", &run_refs)?;
            Ok(format!("Restarted Windows scheduled task ({unit_name})."))
        }
    }
}

/// Read the last `lines` lines from the system log for the start-up unit owned by `data_dir`.
pub fn system_service_logs_for(
    host: &dyn SetupHost,
    data_dir: &Path,
    lines: usize,
) -> Result<String, String> {
    let (unit_name, _) = resolve_owned_unit(host, data_dir, None, "read")?;
    let lines_str = lines.to_string();
    match host.platform() {
        Platform::Linux => run_service_cmd_output(
            host,
            "journalctl",
            &[
                "--user",
                "-u",
                &unit_name,
                "-n",
                &lines_str,
                "--no-pager",
            ],
        ),
        Platform::MacOs => {
            let out = run_service_cmd_output(
                host,
                "log",
                &[
                    "show",
                    "--predicate",
                    "process == \"eva-d\"",
                    "--last",
                    "1h",
                    "--style",
                    "compact",
                ],
            )?;
            Ok(tail_lines(&out, lines))
        }
        Platform::Windows => {
            let query = format!("/q:*[System[Provider[@Name='{unit_name}']]]");
            let count = format!("/c:{lines}");
            run_service_cmd_output(
                host,
                "wevtutil",
                &["qe", "Application", &query, "/f:text", &count, "/rd:true"],
            )
        }
    }
}

/// Command and arguments used to stream live system logs for `--follow` on a specific unit name.
pub fn system_service_follow_command_for(
    platform: Platform,
    unit_name: Option<&str>,
    lines: usize,
) -> (&'static str, Vec<String>) {
    match platform {
        Platform::Linux => (
            "journalctl",
            vec![
                "--user".to_string(),
                "-u".to_string(),
                unit_name.unwrap_or(SYSTEMD_UNIT_NAME).to_string(),
                "-n".to_string(),
                lines.to_string(),
                "-f".to_string(),
                "--no-pager".to_string(),
            ],
        ),
        Platform::MacOs => (
            "log",
            vec![
                "stream".to_string(),
                "--predicate".to_string(),
                "process == \"eva-d\"".to_string(),
                "--style".to_string(),
                "compact".to_string(),
            ],
        ),
        Platform::Windows => (
            "wevtutil",
            vec![
                "qe".to_string(),
                "Application".to_string(),
                format!(
                    "/q:*[System[Provider[@Name='{}']]]",
                    unit_name.unwrap_or(WINDOWS_TASK_NAME)
                ),
                "/f:text".to_string(),
                format!("/c:{lines}"),
                "/rd:true".to_string(),
            ],
        ),
    }
}

/// Plain-English name of the OS start-up mechanism for `platform`.
pub fn autostart_kind(platform: Platform) -> &'static str {
    match platform {
        Platform::Linux => "systemd user service",
        Platform::MacOs => "launchd user agent",
        Platform::Windows => "Windows sign-in scheduled task",
    }
}

/// Returns `true` when Eva is registered to start automatically with the computer.
pub fn is_autostart_registered(host: &dyn SetupHost) -> bool {
    let home = host.home_dir();
    match host.platform() {
        Platform::Linux => host.exists(&systemd_unit_path(&home)),
        Platform::MacOs => host.exists(&launchd_plist_path(&home)),
        Platform::Windows => {
            let owned = windows_query_task_args();
            let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            host.run_command("schtasks", &refs)
                .map(|out| out.success)
                .unwrap_or(false)
        }
    }
}

/// Start Eva's background service through the operating system's service manager.
pub fn system_service_start(host: &dyn SetupHost) -> Result<String, String> {
    match host.platform() {
        Platform::Linux => {
            run_service_cmd(host, "systemctl", &["--user", "start", SYSTEMD_UNIT_NAME])?;
            Ok(format!("Started {SYSTEMD_UNIT_NAME} via systemd."))
        }
        Platform::MacOs => {
            let plist = launchd_plist_path(&host.home_dir());
            let path_str = plist.to_string_lossy().into_owned();
            run_service_cmd(host, "launchctl", &["load", "-w", &path_str])?;
            Ok(format!("Loaded launchd agent at {}.", plist.display()))
        }
        Platform::Windows => {
            let owned = windows_run_task_args();
            let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            run_service_cmd(host, "schtasks", &refs)?;
            Ok(format!(
                "Started Windows scheduled task ({WINDOWS_TASK_NAME})."
            ))
        }
    }
}

/// Stop Eva's background service through the operating system's service manager.
pub fn system_service_stop(host: &dyn SetupHost) -> Result<String, String> {
    match host.platform() {
        Platform::Linux => {
            run_service_cmd(host, "systemctl", &["--user", "stop", SYSTEMD_UNIT_NAME])?;
            Ok(format!("Stopped {SYSTEMD_UNIT_NAME} via systemd."))
        }
        Platform::MacOs => {
            let plist = launchd_plist_path(&host.home_dir());
            let path_str = plist.to_string_lossy().into_owned();
            run_service_cmd(host, "launchctl", &["unload", &path_str])?;
            Ok(format!("Unloaded launchd agent at {}.", plist.display()))
        }
        Platform::Windows => {
            let owned = windows_end_task_args();
            let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
            run_service_cmd(host, "schtasks", &refs)?;
            Ok(format!(
                "Stopped Windows scheduled task ({WINDOWS_TASK_NAME})."
            ))
        }
    }
}

/// Restart Eva's background service through the operating system's service manager.
pub fn system_service_restart(host: &dyn SetupHost) -> Result<String, String> {
    match host.platform() {
        Platform::Linux => {
            run_service_cmd(host, "systemctl", &["--user", "restart", SYSTEMD_UNIT_NAME])?;
            Ok(format!("Restarted {SYSTEMD_UNIT_NAME} via systemd."))
        }
        Platform::MacOs => {
            let plist = launchd_plist_path(&host.home_dir());
            let path_str = plist.to_string_lossy().into_owned();
            let _ = host.run_command("launchctl", &["unload", &path_str]);
            run_service_cmd(host, "launchctl", &["load", "-w", &path_str])?;
            Ok(format!("Restarted launchd agent at {}.", plist.display()))
        }
        Platform::Windows => {
            let end_owned = windows_end_task_args();
            let end_refs: Vec<&str> = end_owned.iter().map(String::as_str).collect();
            let _ = host.run_command("schtasks", &end_refs);
            let run_owned = windows_run_task_args();
            let run_refs: Vec<&str> = run_owned.iter().map(String::as_str).collect();
            run_service_cmd(host, "schtasks", &run_refs)?;
            Ok(format!(
                "Restarted Windows scheduled task ({WINDOWS_TASK_NAME})."
            ))
        }
    }
}

/// Read the last `lines` lines from the system log for Eva's background service.
pub fn system_service_logs(host: &dyn SetupHost, lines: usize) -> Result<String, String> {
    let lines_str = lines.to_string();
    match host.platform() {
        Platform::Linux => {
            let out = run_service_cmd_output(
                host,
                "journalctl",
                &[
                    "--user",
                    "-u",
                    SYSTEMD_UNIT_NAME,
                    "-n",
                    &lines_str,
                    "--no-pager",
                ],
            )?;
            Ok(out)
        }
        Platform::MacOs => {
            let out = run_service_cmd_output(
                host,
                "log",
                &[
                    "show",
                    "--predicate",
                    "process == \"eva-d\"",
                    "--last",
                    "1h",
                    "--style",
                    "compact",
                ],
            )?;
            Ok(tail_lines(&out, lines))
        }
        Platform::Windows => {
            let query = format!("/q:*[System[Provider[@Name='{WINDOWS_TASK_NAME}']]]");
            let count = format!("/c:{lines}");
            let out = run_service_cmd_output(
                host,
                "wevtutil",
                &["qe", "Application", &query, "/f:text", &count, "/rd:true"],
            )?;
            Ok(out)
        }
    }
}

/// Command and arguments used to stream live system logs for `--follow`.
pub fn system_service_follow_command(platform: Platform, lines: usize) -> (&'static str, Vec<String>) {
    match platform {
        Platform::Linux => (
            "journalctl",
            vec![
                "--user".to_string(),
                "-u".to_string(),
                SYSTEMD_UNIT_NAME.to_string(),
                "-n".to_string(),
                lines.to_string(),
                "-f".to_string(),
                "--no-pager".to_string(),
            ],
        ),
        Platform::MacOs => (
            "log",
            vec![
                "stream".to_string(),
                "--predicate".to_string(),
                "process == \"eva-d\"".to_string(),
                "--style".to_string(),
                "compact".to_string(),
            ],
        ),
        Platform::Windows => (
            "wevtutil",
            vec![
                "qe".to_string(),
                "Application".to_string(),
                format!("/q:*[System[Provider[@Name='{WINDOWS_TASK_NAME}']]]"),
                "/f:text".to_string(),
                format!("/c:{lines}"),
                "/rd:true".to_string(),
            ],
        ),
    }
}

fn tail_lines(text: &str, max_lines: usize) -> String {
    if max_lines == 0 {
        return String::new();
    }
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(max_lines);
    let mut joined = all[start..].join("\n");
    if !joined.is_empty() {
        joined.push('\n');
    }
    joined
}

fn run_service_cmd(host: &dyn SetupHost, program: &str, args: &[&str]) -> Result<(), String> {
    let _ = run_service_cmd_output(host, program, args)?;
    Ok(())
}

fn run_service_cmd_output(
    host: &dyn SetupHost,
    program: &str,
    args: &[&str],
) -> Result<String, String> {
    let out = host
        .run_command(program, args)
        .map_err(|e| format!("{program} could not be run: {e}"))?;
    if out.success {
        Ok(out.stdout)
    } else {
        let stderr = out.stderr.trim();
        let stdout = out.stdout.trim();
        if !stderr.is_empty() {
            Err(stderr.to_string())
        } else if !stdout.is_empty() {
            Err(stdout.to_string())
        } else {
            Err(format!(
                "{program} exited with status {:?}",
                out.status_code
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_knows_its_own_data_folder() {
        let at = |args: &[&str], env| {
            let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
            data_dir_from(&args, env, Path::new("/home/user"))
        };
        assert_eq!(at(&[], None), Path::new("/home/user/.eva-runtime"));
        assert_eq!(at(&[], Some("/srv/eva")), Path::new("/srv/eva"));
        assert_eq!(at(&["--home", "/srv/two"], Some("/srv/eva")), Path::new("/srv/two"));
        assert_eq!(at(&["--home=/srv/two"], None), Path::new("/srv/two"));
        assert_eq!(at(&["--home"], Some(" ")), Path::new("/home/user/.eva-runtime"));
    }
}

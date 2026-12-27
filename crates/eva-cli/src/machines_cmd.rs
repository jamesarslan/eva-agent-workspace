//! Subcommands for removing saved computers and managing loopback SSH forwards
//! (`eva machines remove`, `forward`, `forwards`, `unforward`).

use std::io::{self, BufRead, IsTerminal, Write};
use std::process::ExitCode;
use std::time::Duration;

#[cfg(test)]
use chrono::FixedOffset;
use chrono::{DateTime, Local};
use eva_machines::{
    shlex_quote, validate_port, ForwardEntry, MachineError, MachineHost, Machines, SystemHost,
    UnforwardOutcome,
};
use serde::Serialize;

use crate::{
    cli_machine_error, confirm_yes_no, eva_data_dir, format_unix_utc, resolve_saved_machine, Style,
};

const ASK_AGAIN_WAIT: Duration = Duration::from_secs(20);

#[derive(Serialize)]
struct MachineRemoveOutput {
    name: String,
    target: String,
    removed: bool,
    forwards_stopped: usize,
    stale_forwards_removed: usize,
    ssh_files_untouched: bool,
    /// What the owner still has to do.
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Serialize)]
struct MachineForwardDryRunOutput {
    dry_run: bool,
    name: String,
    target: String,
    remote_port: u16,
    local_port: u16,
    local_address: String,
    command: String,
    argv: Vec<String>,
}

#[derive(Serialize)]
struct MachineForwardOutput {
    name: String,
    target: String,
    remote_port: u16,
    local_port: u16,
    local_address: String,
    url: String,
    next_step: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    kex_algorithm: Option<String>,
    pq_kex: bool,
}

#[derive(Serialize)]
struct ForwardListItem {
    machine: String,
    target: String,
    remote_port: u16,
    local_port: u16,
    local_address: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    since_unix: Option<u64>,
    since: String,
    status: &'static str,
    running: bool,
}

#[derive(Serialize)]
struct ForwardsListOutput {
    forwards: Vec<ForwardListItem>,
}

#[derive(Serialize)]
struct MachineUnforwardOutput {
    name: String,
    target: String,
    remote_port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pid: Option<u32>,
    status: &'static str,
}

#[derive(Serialize)]
struct ErrorJson<'a> {
    error: &'a str,
}

fn write_json_out<T: Serialize>(out: &mut dyn Write, value: &T) -> io::Result<ExitCode> {
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| io::Error::other(format!("JSON serialization failed: {e}")))?;
    writeln!(out, "{text}")?;
    Ok(ExitCode::SUCCESS)
}

fn write_error(
    out: &mut dyn Write,
    err: &mut dyn Write,
    message: &str,
    json: bool,
    code: u8,
) -> io::Result<ExitCode> {
    if json {
        let text = serde_json::to_string_pretty(&ErrorJson { error: message })
            .map_err(|e| io::Error::other(format!("JSON serialization failed: {e}")))?;
        writeln!(out, "{text}")?;
    } else {
        writeln!(err, "{message}")?;
    }
    Ok(ExitCode::from(code))
}

fn format_command_line(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| shlex_quote(arg))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Format the elapsed age between `started` and `now` in plain words covering
/// seconds, minutes, hours, and days.
pub(crate) fn format_age_words(started: u64, now: u64) -> String {
    let elapsed = now.saturating_sub(started);
    if elapsed < 60 {
        if elapsed == 1 {
            "1 second ago".to_string()
        } else {
            format!("{elapsed} seconds ago")
        }
    } else if elapsed < 3_600 {
        let mins = elapsed / 60;
        if mins == 1 {
            "1 minute ago".to_string()
        } else {
            format!("{mins} minutes ago")
        }
    } else if elapsed < 86_400 {
        let hours = elapsed / 3_600;
        if hours == 1 {
            "1 hour ago".to_string()
        } else {
            format!("{hours} hours ago")
        }
    } else {
        let days = elapsed / 86_400;
        if days == 1 {
            "1 day ago".to_string()
        } else {
            format!("{days} days ago")
        }
    }
}

/// Format a forward's start time for plain list output using an explicit
/// timezone offset (for deterministic tests).
#[cfg(test)]
pub(crate) fn format_since_plain_with_offset(
    started: Option<u64>,
    now: u64,
    offset: FixedOffset,
) -> String {
    let Some(ts) = started else {
        return "since: not recorded".to_string();
    };
    let hh_mm = DateTime::from_timestamp(ts as i64, 0)
        .map(|dt| dt.with_timezone(&offset).format("%H:%M").to_string())
        .unwrap_or_else(|| format_unix_utc(ts));
    let age = format_age_words(ts, now);
    format!("since {hh_mm}, {age}")
}

/// Format a forward's start time for plain list output in the machine's local
/// timezone: `"since HH:MM, <age> ago"`, or `"since: not recorded"` when absent.
pub(crate) fn format_since_plain(started: Option<u64>, now: u64) -> String {
    let Some(ts) = started else {
        return "since: not recorded".to_string();
    };
    let hh_mm = DateTime::from_timestamp(ts as i64, 0)
        .map(|dt| dt.with_timezone(&Local).format("%H:%M").to_string())
        .unwrap_or_else(|| format_unix_utc(ts));
    let age = format_age_words(ts, now);
    format!("since {hh_mm}, {age}")
}

/// Format a Unix timestamp as local time first with UTC after it in brackets,
/// using an explicit timezone offset (for deterministic tests):
/// `"YYYY-MM-DD HH:MM (YYYY-MM-DD HH:MM UTC)"`.
#[cfg(test)]
pub(crate) fn format_unix_local_and_utc_with_offset(secs: u64, offset: FixedOffset) -> String {
    let utc = format_unix_utc(secs);
    let local = DateTime::from_timestamp(secs as i64, 0)
        .map(|dt| dt.with_timezone(&offset).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| utc.trim_end_matches(" UTC").to_string());
    format!("{local} ({utc})")
}

/// Format a Unix timestamp as local time first with UTC after it in brackets:
/// `"YYYY-MM-DD HH:MM (YYYY-MM-DD HH:MM UTC)"`.
pub(crate) fn format_unix_local_and_utc(secs: u64) -> String {
    let utc = format_unix_utc(secs);
    let local = DateTime::from_timestamp(secs as i64, 0)
        .map(|dt| dt.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| utc.trim_end_matches(" UTC").to_string());
    format!("{local} ({utc})")
}

/// Entry point for `eva machines remove NAME [--yes]`.
pub(crate) fn run_remove(name: String, yes: bool, json: bool) -> io::Result<ExitCode> {
    let machines = Machines::new(eva_data_dir(), SystemHost::new());
    let is_tty = io::stdin().is_terminal();
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    run_remove_with_io(
        &machines,
        &name,
        yes,
        is_tty,
        json,
        &mut stdin,
        &mut stdout,
        &mut stderr,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_remove_with_io<H: MachineHost, R: BufRead>(
    machines: &Machines<H>,
    name: &str,
    yes: bool,
    is_tty: bool,
    json: bool,
    reader: &mut R,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    let (label, target) = match resolve_saved_machine(machines, name) {
        Ok(pair) => pair,
        Err(msg) => return write_error(out, err, &msg, json, 1),
    };

    if !yes && !is_tty {
        return write_error(
            out,
            err,
            "This command needs an answer and there is no terminal; pass --yes to remove the saved computer without asking.",
            json,
            2,
        );
    }

    let forwards = machines.forwards_for(&target);
    if !yes {
        writeln!(out, "Will remove saved computer {label} ({target}).")?;
        if forwards.is_empty() {
            writeln!(out, "No Eva-started port forwards for this machine.")?;
        } else {
            writeln!(
                out,
                "Eva-started port forwards to end and remove first ({}):",
                forwards.len()
            )?;
            for fwd in &forwards {
                let state = if fwd.running { "running" } else { "ended" };
                writeln!(
                    out,
                    "  remote port {} -> 127.0.0.1:{} ({state})",
                    fwd.remote_port, fwd.local_port
                )?;
            }
        }
        writeln!(
            out,
            "Your own SSH settings, keys, and known_hosts stay untouched."
        )?;

        let prompt = format!("Remove saved computer {label} ({target})? [y/N]: ");
        match confirm_yes_no(&prompt, "remove the saved computer", is_tty, json, reader) {
            Ok(true) => {}
            Ok(false) => {
                if json {
                    return write_json_out(
                        out,
                        &MachineRemoveOutput {
                            name: label,
                            target,
                            removed: false,
                            forwards_stopped: 0,
                            stale_forwards_removed: 0,
                            ssh_files_untouched: true,
                            note: None,
                        },
                    );
                }
                writeln!(out, "Cancelled; {label} ({target}) was not removed.")?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(confirm_err) => {
                return write_error(
                    out,
                    err,
                    confirm_err.message(),
                    json,
                    confirm_err.exit_code(),
                );
            }
        }
    }

    // Agents that Eva started there without questions have to ask again, and later nobody can tell
    // that computer.
    let told = machines.free_work(&target).is_none() || machines.eva_asks_again(&target, ASK_AGAIN_WAIT);
    let free_work_note = (!told).then(|| {
        format!("{label} did not answer. Agents that Eva started there may go on without asking. To end that, run on it: eva machines free-work off")
    });
    match machines.remove_and_revoke(&target, true) {
        Ok((report, key_left)) => {
            let notes: Vec<String> = key_left
                .iter()
                .chain(free_work_note.iter())
                .cloned()
                .collect();
            let note = (!notes.is_empty()).then(|| notes.join(" "));
            if json {
                return write_json_out(
                    out,
                    &MachineRemoveOutput {
                        name: report.label,
                        target: report.target,
                        removed: true,
                        forwards_stopped: report.forwards_stopped,
                        stale_forwards_removed: report.stale_forwards_removed,
                        ssh_files_untouched: true,
                        note,
                    },
                );
            }
            writeln!(
                out,
                "Removed saved computer {} ({}).",
                report.label, report.target
            )?;
            if let Some(key_left) = key_left {
                writeln!(out, "{key_left}")?;
            }
            if let Some(free_work_note) = free_work_note {
                writeln!(out, "{free_work_note}")?;
            }
            if report.forwards_stopped > 0 {
                let noun = if report.forwards_stopped == 1 {
                    "forward"
                } else {
                    "forwards"
                };
                writeln!(
                    out,
                    "Ended {} Eva-started port {noun}.",
                    report.forwards_stopped
                )?;
            }
            if report.stale_forwards_removed > 0 {
                let noun = if report.stale_forwards_removed == 1 {
                    "record"
                } else {
                    "records"
                };
                writeln!(
                    out,
                    "Removed {} stale forward {noun}.",
                    report.stale_forwards_removed
                )?;
            }
            writeln!(
                out,
                "Your own SSH settings, keys, and known_hosts stay untouched."
            )?;
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => write_error(out, err, &cli_machine_error(&e.to_string(), &label), json, 1),
    }
}

/// Entry point for `eva machines forward NAME REMOTE_PORT [--local-port N] [--dry-run]`.
pub(crate) fn run_forward(
    name: String,
    remote_port: u16,
    local_port: Option<u16>,
    dry_run: bool,
    json: bool,
) -> io::Result<ExitCode> {
    let machines = Machines::new(eva_data_dir(), SystemHost::new());
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    run_forward_with_io(
        &machines,
        &name,
        remote_port,
        local_port,
        dry_run,
        json,
        &mut stdout,
        &mut stderr,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_forward_with_io<H: MachineHost>(
    machines: &Machines<H>,
    name: &str,
    remote_port: u16,
    local_port: Option<u16>,
    dry_run: bool,
    json: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    let (label, target) = match resolve_saved_machine(machines, name) {
        Ok(pair) => pair,
        Err(msg) => return write_error(out, err, &msg, json, 1),
    };

    if let Err(e) = validate_port(remote_port) {
        return write_error(out, err, e.message(), json, 2);
    }
    if let Some(req) = local_port {
        if req < 1024 {
            return write_error(
                out,
                err,
                "Choose a local port from 1024 to 65535.",
                json,
                2,
            );
        }
    }

    if dry_run {
        let preview_port = match local_port {
            Some(req) => req,
            None => match machines.free_port(None) {
                Ok(p) => p,
                Err(e) => return write_error(out, err, e.message(), json, 1),
            },
        };
        let argv = match machines.forward_argv(&target, remote_port, preview_port) {
            Ok(a) => a,
            Err(e) => return write_error(out, err, e.message(), json, 1),
        };
        let command = format_command_line(&argv);
        if json {
            return write_json_out(
                out,
                &MachineForwardDryRunOutput {
                    dry_run: true,
                    name: label,
                    target,
                    remote_port,
                    local_port: preview_port,
                    local_address: format!("127.0.0.1:{preview_port}"),
                    command,
                    argv,
                },
            );
        }
        writeln!(out, "{command}")?;
        return Ok(ExitCode::SUCCESS);
    }

    // Check the machine first, using the same check as `eva machines check`.
    let check = match machines.check(&target) {
        Ok(res) => res,
        Err(e) => {
            if e.is_unreachable() {
                return write_error(
                    out,
                    err,
                    &cli_machine_error(&e.to_string(), &label),
                    json,
                    1,
                );
            }
            return write_error(
                out,
                err,
                &format!(
                    "Refused to forward {label} ({target}): the machine check failed; run `eva machines check {label}` to see why."
                ),
                json,
                1,
            );
        }
    };

    if machines.require_pq_kex(&target) && !check.pq_kex {
        let detail = match check.kex_algorithm.as_deref() {
            Some(alg) => format!("negotiated classical key exchange ({alg})"),
            None => "did not report a post-quantum key exchange".to_string(),
        };
        return write_error(
            out,
            err,
            &format!(
                "Refused to forward {label} ({target}): post-quantum key exchange is required for this machine, but it {detail}."
            ),
            json,
            1,
        );
    }

    let bound_port = match machines.forward_with_local_port(&target, remote_port, local_port) {
        Ok(p) => p,
        Err(MachineError::PortClosed { remote_port, .. }) => {
            return write_error(
                out,
                err,
                &format!(
                    "Nothing answers on port {remote_port} of {label} ({target}); run `eva machines check {label}` to see what is running there."
                ),
                json,
                1,
            );
        }
        Err(e) => {
            return write_error(
                out,
                err,
                &cli_machine_error(&e.to_string(), &label),
                json,
                1,
            );
        }
    };

    let local_address = format!("127.0.0.1:{bound_port}");
    let url = format!("http://{local_address}");
    let next_step = format!("eva endpoints {url}");

    if json {
        return write_json_out(
            out,
            &MachineForwardOutput {
                name: label,
                target,
                remote_port,
                local_port: bound_port,
                local_address,
                url,
                next_step,
                kex_algorithm: check.kex_algorithm,
                pq_kex: check.pq_kex,
            },
        );
    }

    writeln!(
        out,
        "Forwarding {label} ({target}) port {remote_port} -> {url}"
    )?;
    writeln!(out, "Next step: {next_step}")?;
    Ok(ExitCode::SUCCESS)
}

/// Entry point for `eva machines forwards`.
pub(crate) fn run_forwards(json: bool, style: &Style) -> io::Result<ExitCode> {
    let machines = Machines::new(eva_data_dir(), SystemHost::new());
    let mut stdout = io::stdout().lock();
    run_forwards_with_io(&machines, json, style, &mut stdout)
}

pub(crate) fn run_forwards_with_io<H: MachineHost>(
    machines: &Machines<H>,
    json: bool,
    style: &Style,
    out: &mut dyn Write,
) -> io::Result<ExitCode> {
    let labels = machines.labels();
    let entries: Vec<ForwardEntry> = machines.list_forwards();
    let items: Vec<ForwardListItem> = entries
        .into_iter()
        .map(|e| {
            let machine = labels
                .get(&e.host)
                .cloned()
                .unwrap_or_else(|| e.host.clone());
            let since = e
                .born
                .map(format_unix_utc)
                .unwrap_or_else(|| "not recorded".to_string());
            let status = if e.running { "running" } else { "ended" };
            ForwardListItem {
                machine,
                target: e.host,
                remote_port: e.remote_port,
                local_port: e.local_port,
                local_address: format!("127.0.0.1:{}", e.local_port),
                pid: e.pid,
                since_unix: e.born,
                since,
                status,
                running: e.running,
            }
        })
        .collect();

    if json {
        return write_json_out(out, &ForwardsListOutput { forwards: items });
    }

    if items.is_empty() {
        writeln!(
            out,
            "No forwards started by Eva. Start one with: eva machines forward <name> <remote-port>"
        )?;
        return Ok(ExitCode::SUCCESS);
    }

    let now = machines.host().now_unix_secs();
    let name_w = items.iter().map(|i| i.machine.len()).max().unwrap_or(0);
    let addr_w = items
        .iter()
        .map(|i| i.local_address.len())
        .max()
        .unwrap_or(0);
    for item in &items {
        let status_label = if item.running {
            style.green(item.status)
        } else {
            style.dim(item.status)
        };
        let since_col = format_since_plain(item.since_unix, now);
        writeln!(
            out,
            "{:<name_w$}  remote: {:<5}  local: {:<addr_w$}  {}  status: {}",
            item.machine, item.remote_port, item.local_address, since_col, status_label
        )?;
    }
    Ok(ExitCode::SUCCESS)
}

/// Entry point for `eva machines unforward NAME REMOTE_PORT`.
pub(crate) fn run_unforward(
    name: String,
    remote_port: u16,
    json: bool,
) -> io::Result<ExitCode> {
    let machines = Machines::new(eva_data_dir(), SystemHost::new());
    let mut stdout = io::stdout().lock();
    let mut stderr = io::stderr().lock();
    run_unforward_with_io(
        &machines,
        &name,
        remote_port,
        json,
        &mut stdout,
        &mut stderr,
    )
}

pub(crate) fn run_unforward_with_io<H: MachineHost>(
    machines: &Machines<H>,
    name: &str,
    remote_port: u16,
    json: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> io::Result<ExitCode> {
    let (label, target) = match resolve_saved_machine(machines, name) {
        Ok(pair) => pair,
        Err(msg) => return write_error(out, err, &msg, json, 1),
    };

    if let Err(e) = validate_port(remote_port) {
        return write_error(out, err, e.message(), json, 2);
    }

    match machines.unforward(&target, remote_port) {
        Ok(UnforwardOutcome::Stopped { local_port, pid }) => {
            if json {
                return write_json_out(
                    out,
                    &MachineUnforwardOutput {
                        name: label,
                        target,
                        remote_port,
                        local_port: Some(local_port),
                        pid: Some(pid),
                        status: "stopped",
                    },
                );
            }
            writeln!(
                out,
                "Ended forward for {label} ({target}) port {remote_port} (was 127.0.0.1:{local_port}, pid {pid})."
            )?;
            Ok(ExitCode::SUCCESS)
        }
        Ok(UnforwardOutcome::RemovedStale { local_port }) => {
            if json {
                return write_json_out(
                    out,
                    &MachineUnforwardOutput {
                        name: label,
                        target,
                        remote_port,
                        local_port,
                        pid: None,
                        status: "removed_stale",
                    },
                );
            }
            writeln!(
                out,
                "Removed stale forward record for {label} ({target}) port {remote_port}; no Eva-owned SSH process was running."
            )?;
            Ok(ExitCode::SUCCESS)
        }
        Ok(UnforwardOutcome::NotFound) => write_error(
            out,
            err,
            &format!("No forward record for {label} ({target}) port {remote_port}."),
            json,
            1,
        ),
        Err(e) => write_error(out, err, &cli_machine_error(&e.to_string(), &label), json, 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::{HashMap, VecDeque};
    use std::io::Cursor;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::Duration;

    use eva_machines::{ChildHandle, CommandError, CommandOutput, ProcessInfo};
    use serde_json::Value;

    #[derive(Default)]
    struct StandInState {
        files: HashMap<PathBuf, Vec<u8>>,
        run_queue: VecDeque<Result<CommandOutput, CommandError>>,
        commands: Vec<(Vec<String>, Option<Vec<u8>>)>,
        spawns: Vec<Vec<String>>,
        next_child_id: u64,
        processes: HashMap<u32, ProcessInfo>,
        ended_pids: Vec<u32>,
        ended_children: Vec<u64>,
        listening_queue: VecDeque<Option<bool>>,
        probe_target_ok: bool,
        busy_ports: Vec<u16>,
        ephemeral_port: u16,
        now_secs: u64,
    }

    struct StandInHost {
        state: Mutex<StandInState>,
    }

    impl StandInHost {
        fn new() -> Self {
            Self {
                state: Mutex::new(StandInState {
                    ephemeral_port: 41000,
                    now_secs: 1_700_000_000,
                    probe_target_ok: true,
                    ..Default::default()
                }),
            }
        }

        fn with_state<R>(&self, f: impl FnOnce(&mut StandInState) -> R) -> R {
            f(&mut self.state.lock().unwrap())
        }

        fn push_check_ok(&self, kex_alg: &str) {
            let stderr = format!("debug1: kex: algorithm: {kex_alg}\n").into_bytes();
            self.with_state(|s| {
                // 1) detect POSIX
                s.run_queue.push_back(Ok(CommandOutput {
                    exit_code: 0,
                    stdout: b"%OS% :OS\n".to_vec(),
                    stderr: stderr.clone(),
                }));
                // 2) probe JSON
                s.run_queue.push_back(Ok(CommandOutput {
                    exit_code: 0,
                    stdout: b"{\"system\":\"Linux\",\"arch\":\"x86_64\"}\n".to_vec(),
                    stderr,
                }));
            });
        }
    }

    impl MachineHost for StandInHost {
        fn run_command(
            &self,
            argv: &[String],
            stdin: Option<&[u8]>,
            _timeout: Duration,
        ) -> Result<CommandOutput, CommandError> {
            let mut s = self.state.lock().unwrap();
            s.commands
                .push((argv.to_vec(), stdin.map(|b| b.to_vec())));
            s.run_queue
                .pop_front()
                .unwrap_or_else(|| panic!("unexpected run_command: {argv:?}"))
        }

        fn spawn_forward(
            &self,
            argv: &[String],
            _stderr_log: &Path,
        ) -> Result<ChildHandle, CommandError> {
            let mut s = self.state.lock().unwrap();
            s.spawns.push(argv.to_vec());
            s.next_child_id += 1;
            let id = s.next_child_id;
            Ok(ChildHandle {
                id,
                pid: 10_000 + id as u32,
            })
        }

        fn poll_child(&self, _child: &ChildHandle) -> Option<i32> {
            None
        }

        fn end_child(&self, child: &ChildHandle, _grace: Duration) {
            self.state.lock().unwrap().ended_children.push(child.id);
        }

        fn inspect_process(&self, pid: u32) -> Option<ProcessInfo> {
            self.state.lock().unwrap().processes.get(&pid).cloned()
        }

        fn end_pid(&self, pid: u32, _grace: Duration) {
            self.state.lock().unwrap().ended_pids.push(pid);
        }

        fn bind_free_port(&self, preferred: Option<u16>) -> Result<u16, String> {
            let mut s = self.state.lock().unwrap();
            if let Some(p) = preferred {
                if p >= 1024 && !s.busy_ports.contains(&p) {
                    return Ok(p);
                }
            }
            loop {
                let c = s.ephemeral_port;
                s.ephemeral_port = s.ephemeral_port.saturating_add(1);
                if !s.busy_ports.contains(&c) {
                    return Ok(c);
                }
            }
        }

        fn pid_listening_on_port(&self, _pid: u32, _port: u16) -> Option<bool> {
            self.state
                .lock()
                .unwrap()
                .listening_queue
                .pop_front()
                .unwrap_or(Some(true))
        }

        fn port_accepts(&self, _port: u16) -> bool {
            true
        }

        fn probe_forward_target(&self, _local_port: u16, _stderr_log: &Path) -> bool {
            self.state.lock().unwrap().probe_target_ok
        }

        fn read_file(&self, path: &Path) -> Result<Vec<u8>, io::Error> {
            self.state
                .lock()
                .unwrap()
                .files
                .get(path)
                .cloned()
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not found"))
        }

        fn write_file_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), io::Error> {
            self.state
                .lock()
                .unwrap()
                .files
                .insert(path.to_path_buf(), bytes.to_vec());
            Ok(())
        }

        fn remove_file(&self, path: &Path) -> Result<(), io::Error> {
            self.state.lock().unwrap().files.remove(path);
            Ok(())
        }

        fn ensure_private_dir(&self, _path: &Path) -> Result<(), io::Error> {
            Ok(())
        }

        fn file_exists(&self, path: &Path) -> bool {
            self.state.lock().unwrap().files.contains_key(path)
        }

        fn list_tunnel_files(&self, dir: &Path) -> Result<Vec<PathBuf>, io::Error> {
            let mut out: Vec<PathBuf> = self
                .state
                .lock()
                .unwrap()
                .files
                .keys()
                .filter(|p| {
                    p.parent() == Some(dir)
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.starts_with("tunnel") && n.ends_with(".json"))
                            .unwrap_or(false)
                })
                .cloned()
                .collect();
            out.sort();
            Ok(out)
        }

        fn now_unix_secs(&self) -> u64 {
            self.state.lock().unwrap().now_secs
        }

        fn sleep_ms(&self, _millis: u64) {}
    }

    fn make_machines() -> Machines<StandInHost> {
        Machines::new("/tmp/eva-test-data", StandInHost::new())
    }

    fn plain_style() -> Style {
        Style::plain()
    }

    #[test]
    fn remove_no_terminal_without_yes_refuses_with_one_sentence() {
        let m = make_machines();
        m.save("demo-box", "user@192.0.2.10").unwrap();
        let mut reader = Cursor::new(Vec::<u8>::new());
        let mut out = Vec::new();
        let mut err = Vec::new();

        let code = run_remove_with_io(
            &m,
            "demo-box",
            false,
            false,
            false,
            &mut reader,
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_ne!(code, ExitCode::SUCCESS);
        assert!(out.is_empty());
        let err_text = String::from_utf8(err).unwrap();
        assert_eq!(err_text.lines().count(), 1);
        assert!(err_text.contains("--yes"), "stderr: {err_text}");
        // Entry was not removed.
        assert!(m.labels().contains_key("user@192.0.2.10"));
    }

    #[test]
    fn a_computer_hears_that_free_work_ends_before_it_is_removed() {
        let words = "Agents that Eva started there may go on without asking.";
        for (answer, told) in [("{\"ok\":true}\n", true), ("", false)] {
            let m = make_machines();
            m.save("demo-box", "user@192.0.2.10").unwrap();
            m.set_free_work("user@192.0.2.10", "one").unwrap();
            let there = CommandOutput { exit_code: 0, stdout: answer.into(), stderr: Vec::new() };
            m.host().with_state(|s| s.run_queue.push_back(Ok(there)));
            let mut out = Vec::new();
            let code = run_remove_with_io(&m, "demo-box", true, false, false, &mut Cursor::new(Vec::<u8>::new()), &mut out, &mut Vec::new()).unwrap();
            assert_eq!(code, ExitCode::SUCCESS);
            let sent = m.host().with_state(|s| s.commands.remove(0).1.unwrap());
            assert_eq!(String::from_utf8(sent).unwrap(), r#"{"do":"ask_again"}"#);
            let text = String::from_utf8(out).unwrap();
            assert_eq!(text.contains(words), !told, "{text}");
            assert!(m.labels().is_empty());
        }
    }

    #[test]
    fn remove_without_forwards_with_yes_says_ssh_files_stay() {
        let m = make_machines();
        m.save("demo-box", "user@192.0.2.10").unwrap();
        let mut reader = Cursor::new(Vec::<u8>::new());
        let mut out = Vec::new();
        let mut err = Vec::new();

        let code = run_remove_with_io(
            &m,
            "demo-box",
            true,
            false,
            false,
            &mut reader,
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_eq!(code, ExitCode::SUCCESS);
        assert!(err.is_empty());
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Removed saved computer demo-box"));
        assert!(text.contains("known_hosts"));
        assert!(m.labels().is_empty());
    }

    #[test]
    fn remove_with_forwards_shows_forwards_ends_them_and_removes_entry() {
        let m = make_machines();
        m.save("gpu-box", "user@192.0.2.10").unwrap();
        m.host().with_state(|s| {
            s.processes.insert(
                10_001,
                ProcessInfo {
                    pid: 10_001,
                    name: "ssh".to_string(),
                    create_time_secs: 1_700_000_010.0,
                    is_zombie: false,
                },
            );
        });
        m.forward_with_local_port("user@192.0.2.10", 11434, None)
            .unwrap();

        let mut reader = Cursor::new(b"y\n".to_vec());
        let mut out = Vec::new();
        let mut err = Vec::new();

        let code = run_remove_with_io(
            &m,
            "gpu-box",
            false,
            true,
            false,
            &mut reader,
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_eq!(code, ExitCode::SUCCESS);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("remote port 11434 -> 127.0.0.1:41000"));
        assert!(text.contains("Ended 1 Eva-started port forward."));
        assert!(text.contains("known_hosts"));
        assert!(m.labels().is_empty());
        assert_eq!(m.host().with_state(|s| s.ended_pids.clone()), vec![10_001]);
    }

    #[test]
    fn remove_revokes_eva_key_when_reachable_and_names_key_tail_when_offline() {
        // 1) Reachable computer with an Eva key: removes the key remotely and prints no left-key note.
        let m = make_machines();
        m.save("gpu-box", "user@192.0.2.10").unwrap();
        let key = m.identity("user@192.0.2.10").unwrap();
        let pub_online = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOnlineKeyTail123456 eva-0123456789abcdef";
        m.host().with_state(|s| {
            s.files.insert(key.clone(), b"priv".to_vec());
            s.files.insert(key.with_extension("pub"), format!("{pub_online}\n").into_bytes());
            s.run_queue.push_back(Ok(CommandOutput {
                exit_code: 0,
                stdout: Vec::new(),
                stderr: Vec::new(),
            }));
        });
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_remove_with_io(
            &m,
            "gpu-box",
            true,
            false,
            false,
            &mut Cursor::new(Vec::<u8>::new()),
            &mut out,
            &mut err,
        )
        .unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let cmds = m.host().with_state(|s| s.commands.clone());
        assert_eq!(cmds.len(), 1, "expected remote revoke ssh command: {cmds:?}");
        assert!(
            cmds[0].0.last().unwrap().contains("AAAAC3NzaC1lZDI1NTE5AAAAIOnlineKeyTail123456"),
            "{:?}",
            cmds[0].0
        );
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("could not take its key off"), "{text}");
        assert!(m.labels().is_empty());

        // 2) Offline computer with an Eva key: removes locally and prints one line naming the key tail.
        let m2 = make_machines();
        m2.save("offline-box", "user@192.0.2.11").unwrap();
        let id2 = eva_machines::identifier("user@192.0.2.11").unwrap();
        let key2 = m2.identity("user@192.0.2.11").unwrap();
        let pub_offline = format!("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOfflineTail98765432 eva-{id2}");
        m2.host().with_state(|s| {
            s.files.insert(key2.clone(), b"priv".to_vec());
            s.files.insert(key2.with_extension("pub"), format!("{pub_offline}\n").into_bytes());
            s.run_queue.push_back(Ok(CommandOutput {
                exit_code: 255,
                stdout: Vec::new(),
                stderr: b"ssh: connect to host 192.0.2.11 port 22: Connection timed out".to_vec(),
            }));
        });
        let mut out2 = Vec::new();
        let mut err2 = Vec::new();
        let code2 = run_remove_with_io(
            &m2,
            "offline-box",
            true,
            false,
            false,
            &mut Cursor::new(Vec::<u8>::new()),
            &mut out2,
            &mut err2,
        )
        .unwrap();
        assert_eq!(code2, ExitCode::SUCCESS);
        let text2 = String::from_utf8(out2).unwrap();
        let key_lines: Vec<&str> = text2
            .lines()
            .filter(|l| l.contains("could not take its key off"))
            .collect();
        assert_eq!(key_lines.len(), 1, "expected one line about the key left behind:\n{text2}");
        assert!(key_lines[0].contains("Tail98765432"), "{}", key_lines[0]);
        assert!(!key_lines[0].contains(&format!("eva-{id2}")), "{}", key_lines[0]);
        assert!(m2.labels().is_empty());
    }

    #[test]
    fn forward_picks_free_port_and_prints_next_step() {
        let m = make_machines();
        m.save("gpu-box", "user@192.0.2.10").unwrap();
        m.host().push_check_ok("mlkem768x25519-sha256");
        m.host().with_state(|s| {
            s.processes.insert(
                10_001,
                ProcessInfo {
                    pid: 10_001,
                    name: "ssh".to_string(),
                    create_time_secs: 1_700_000_010.0,
                    is_zombie: false,
                },
            );
        });

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_forward_with_io(
            &m,
            "gpu-box",
            11434,
            None,
            false,
            false,
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_eq!(code, ExitCode::SUCCESS);
        assert!(err.is_empty());
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("http://127.0.0.1:41000"));
        assert!(text.contains("eva endpoints http://127.0.0.1:41000"));
    }

    #[test]
    fn forward_runs_posix_sh_check_with_default_scripts_and_no_python() {
        let m = make_machines();
        m.save("gpu-box", "user@192.0.2.10").unwrap();
        m.host().push_check_ok("mlkem768x25519-sha256");
        m.host().with_state(|s| {
            s.processes.insert(
                10_001,
                ProcessInfo {
                    pid: 10_001,
                    name: "ssh".to_string(),
                    create_time_secs: 1_700_000_010.0,
                    is_zombie: false,
                },
            );
        });

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_forward_with_io(
            &m,
            "gpu-box",
            8081,
            None,
            false,
            false,
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_eq!(code, ExitCode::SUCCESS);
        assert!(err.is_empty());
        let cmds = m.host().with_state(|s| s.commands.clone());
        assert_eq!(cmds.len(), 2);
        let (check_argv, check_stdin) = &cmds[1];
        assert!(check_stdin.is_none());
        let remote_cmd = check_argv.last().unwrap();
        assert!(remote_cmd.starts_with("sh -c '"), "remote_cmd: {remote_cmd}");
        assert!(!remote_cmd.contains("python"), "remote_cmd: {remote_cmd}");
    }

    #[test]
    fn forward_refuses_when_check_fails_and_points_to_machines_check() {
        let m = make_machines();
        m.save("gpu-box", "user@192.0.2.10").unwrap();
        m.host().with_state(|s| {
            s.run_queue.push_back(Ok(CommandOutput {
                exit_code: 0,
                stdout: b"%OS% :OS\n".to_vec(),
                stderr: b"debug1: kex: algorithm: mlkem768x25519-sha256\n".to_vec(),
            }));
            s.run_queue.push_back(Ok(CommandOutput {
                exit_code: 0,
                stdout: b"shell startup banner only\n".to_vec(),
                stderr: b"debug1: kex: algorithm: mlkem768x25519-sha256\n".to_vec(),
            }));
        });

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_forward_with_io(
            &m,
            "gpu-box",
            8081,
            None,
            false,
            false,
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_ne!(code, ExitCode::SUCCESS);
        assert!(out.is_empty());
        let err_text = String::from_utf8(err).unwrap();
        assert!(
            err_text.contains("eva machines check gpu-box"),
            "stderr: {err_text}"
        );
        assert!(m.host().with_state(|s| s.spawns.is_empty()));
    }

    #[test]
    fn forward_reports_unreachable_error_when_check_cannot_reach_host() {
        let m = make_machines();
        m.save("gpu-box", "user@192.0.2.10").unwrap();
        m.host().with_state(|s| {
            s.run_queue.push_back(Ok(CommandOutput {
                exit_code: 255,
                stdout: Vec::new(),
                stderr: b"ssh: connect to host 192.0.2.10 port 22: Connection refused\n".to_vec(),
            }));
        });

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_forward_with_io(
            &m,
            "gpu-box",
            8081,
            None,
            false,
            false,
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_ne!(code, ExitCode::SUCCESS);
        let err_text = String::from_utf8(err).unwrap();
        assert!(
            !err_text.contains("run `eva machines check gpu-box` to see why"),
            "stderr: {err_text}"
        );
        assert!(m.host().with_state(|s| s.spawns.is_empty()));
    }

    #[test]
    fn forward_refuses_taken_local_port() {
        let m = make_machines();
        m.save("gpu-box", "user@192.0.2.10").unwrap();
        m.host().push_check_ok("mlkem768x25519-sha256");
        m.host().with_state(|s| s.busy_ports.push(18080));

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_forward_with_io(
            &m,
            "gpu-box",
            11434,
            Some(18080),
            false,
            false,
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_ne!(code, ExitCode::SUCCESS);
        let err_text = String::from_utf8(err).unwrap();
        assert!(err_text.contains("18080"));
        assert!(err_text.contains("already in use"));
        assert!(m.host().with_state(|s| s.spawns.is_empty()));
    }

    #[test]
    fn forward_refuses_classic_kex_when_require_pq_is_on() {
        let m = make_machines();
        m.save("gpu-box", "user@192.0.2.10").unwrap();
        m.set_require_pq_kex("user@192.0.2.10", true).unwrap();
        m.host().push_check_ok("curve25519-sha256");

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_forward_with_io(
            &m,
            "gpu-box",
            11434,
            None,
            false,
            false,
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_ne!(code, ExitCode::SUCCESS);
        let err_text = String::from_utf8(err).unwrap();
        assert!(err_text.contains("post-quantum key exchange is required"));
        assert!(err_text.contains("curve25519-sha256"));
        assert!(m.host().with_state(|s| s.spawns.is_empty()));
    }

    #[test]
    fn forward_dry_run_prints_ssh_command_and_starts_nothing() {
        let m = make_machines();
        m.save_with_port("gpu-box", "user@192.0.2.10", Some(2222))
            .unwrap();
        m.set_require_pq_kex("user@192.0.2.10", true).unwrap();

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_forward_with_io(
            &m,
            "gpu-box",
            11434,
            Some(18080),
            true,
            false,
            &mut out,
            &mut err,
        )
        .unwrap();

        assert_eq!(code, ExitCode::SUCCESS);
        assert!(err.is_empty());
        let line = String::from_utf8(out).unwrap();
        assert!(line.starts_with("ssh "));
        assert!(line.contains("-L 127.0.0.1:18080:127.0.0.1:11434"));
        assert!(line.contains("-p 2222"));
        assert!(line.contains("KexAlgorithms="));
        assert!(line.trim_end().ends_with("user@192.0.2.10"));
        assert!(m.host().with_state(|s| s.spawns.is_empty()));
    }

    #[test]
    fn forwards_list_plain_and_json_and_unforward_live_stale_and_reused_pid() {
        let m = make_machines();
        m.save("gpu-box", "user@192.0.2.10").unwrap();
        let folder = m
            .identity("user@192.0.2.10")
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();

        // Live forward on 11434.
        m.host().with_state(|s| {
            s.processes.insert(
                10_001,
                ProcessInfo {
                    pid: 10_001,
                    name: "ssh".to_string(),
                    create_time_secs: 1_700_000_010.0,
                    is_zombie: false,
                },
            );
        });
        m.forward_with_local_port("user@192.0.2.10", 11434, None)
            .unwrap();

        // Stale record on 8000 whose PID now belongs to another program.
        let other_pid = 33_333u32;
        m.host().with_state(|s| {
            s.files.insert(
                folder.join("tunnel-8000.json"),
                format!(
                    r#"{{"port":42001,"remote":8000,"pid":{other_pid},"born":1700000000.0}}"#
                )
                .into_bytes(),
            );
            s.processes.insert(
                other_pid,
                ProcessInfo {
                    pid: other_pid,
                    name: "node".to_string(),
                    create_time_secs: 1_700_000_555.0,
                    is_zombie: false,
                },
            );
        });

        // Plain list
        let mut out = Vec::new();
        let code = run_forwards_with_io(&m, false, &plain_style(), &mut out).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let plain = String::from_utf8(out).unwrap();
        assert!(plain.contains("gpu-box"));
        assert!(plain.contains("127.0.0.1:41000"));
        assert!(plain.contains("running"));
        assert!(plain.contains("127.0.0.1:42001"));
        assert!(plain.contains("ended"));

        // JSON list
        let mut out = Vec::new();
        let code = run_forwards_with_io(&m, true, &plain_style(), &mut out).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let doc: Value = serde_json::from_slice(&out).unwrap();
        let rows = doc["forwards"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["remote_port"], 8000);
        assert_eq!(rows[0]["status"], "ended");
        assert_eq!(rows[1]["remote_port"], 11434);
        assert_eq!(rows[1]["status"], "running");

        // Unforward stale record with reused PID: removes record, does NOT kill other_pid.
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_unforward_with_io(&m, "gpu-box", 8000, false, &mut out, &mut err).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Removed stale forward record"));
        assert!(m.host().with_state(|s| s.ended_pids.is_empty()));

        // Unforward live record: ends PID 10_001.
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_unforward_with_io(&m, "gpu-box", 11434, false, &mut out, &mut err).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("Ended forward for gpu-box"));
        assert_eq!(m.host().with_state(|s| s.ended_pids.clone()), vec![10_001]);
    }

    #[test]
    fn forward_start_time_written_and_read_back_plain_and_json() {
        let m = make_machines();
        m.save("server", "user@192.0.2.10").unwrap();
        // Fixed clock: 2026-12-04 11:58:00 UTC (1_796_385_480).
        let start_ts: u64 = 1_796_385_480;
        m.host().with_state(|s| s.now_secs = start_ts);
        m.host().push_check_ok("mlkem768x25519-sha256");
        // Even when inspect_process reports create_time_secs == 0.0 (as on older
        // macOS builds or platforms without procfs), started_at is recorded.
        m.host().with_state(|s| {
            s.processes.insert(
                10_001,
                ProcessInfo {
                    pid: 10_001,
                    name: "ssh".to_string(),
                    create_time_secs: 0.0,
                    is_zombie: false,
                },
            );
        });

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code =
            run_forward_with_io(&m, "server", 8081, None, false, false, &mut out, &mut err)
                .unwrap();
        assert_eq!(code, ExitCode::SUCCESS, "stderr: {}", String::from_utf8_lossy(&err));

        // Advance clock by 3 minutes (180 seconds).
        m.host().with_state(|s| s.now_secs = start_ts + 180);

        // Plain output shows local HH:MM and "3 minutes ago", never "unknown".
        let mut out = Vec::new();
        let code = run_forwards_with_io(&m, false, &plain_style(), &mut out).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let plain = String::from_utf8(out).unwrap();
        assert!(plain.contains("since "), "plain:\n{plain}");
        assert!(plain.contains("3 minutes ago"), "plain:\n{plain}");
        assert!(plain.contains("status: running"), "plain:\n{plain}");
        assert!(!plain.contains("unknown"), "plain:\n{plain}");

        // JSON output uses the canonical UTC form ("YYYY-MM-DD HH:MM UTC"), never "unknown".
        let mut out = Vec::new();
        let code = run_forwards_with_io(&m, true, &plain_style(), &mut out).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let doc: Value = serde_json::from_slice(&out).unwrap();
        let rows = doc["forwards"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["since_unix"], start_ts);
        assert_eq!(rows[0]["since"], "2026-12-04 11:58 UTC");
        assert_ne!(rows[0]["since"], "unknown");
        assert_eq!(rows[0]["status"], "running");
    }

    #[test]
    fn forwards_old_record_without_time_shows_not_recorded() {
        let m = make_machines();
        m.save("server", "user@192.0.2.10").unwrap();
        let id = eva_machines::identifier("user@192.0.2.10").unwrap();
        let folder = m.data_dir().join("ssh").join(id);
        // Legacy tunnel record with no started_at and born: 0.0 (or absent).
        m.host().with_state(|s| {
            s.files.insert(
                folder.join("tunnel-8081.json"),
                br#"{"port":41500,"remote":8081,"pid":99999,"born":0.0}"#.to_vec(),
            );
            s.files.insert(
                folder.join("tunnel-8082.json"),
                br#"{"port":41501,"remote":8082,"pid":99998}"#.to_vec(),
            );
        });

        let mut out = Vec::new();
        let code = run_forwards_with_io(&m, false, &plain_style(), &mut out).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let plain = String::from_utf8(out).unwrap();
        assert_eq!(plain.matches("since: not recorded").count(), 2, "plain:\n{plain}");
        assert!(!plain.contains("unknown"), "plain:\n{plain}");

        let mut out = Vec::new();
        let code = run_forwards_with_io(&m, true, &plain_style(), &mut out).unwrap();
        assert_eq!(code, ExitCode::SUCCESS);
        let doc: Value = serde_json::from_slice(&out).unwrap();
        let rows = doc["forwards"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["since"], "not recorded");
        assert!(rows[0]["since_unix"].is_null());
        assert_eq!(rows[1]["since"], "not recorded");
        assert!(rows[1]["since_unix"].is_null());
    }

    #[test]
    fn age_words_cover_seconds_minutes_hours_and_days() {
        let base: u64 = 1_796_385_480;
        assert_eq!(format_age_words(base, base), "0 seconds ago");
        assert_eq!(format_age_words(base, base + 1), "1 second ago");
        assert_eq!(format_age_words(base, base + 42), "42 seconds ago");
        assert_eq!(format_age_words(base, base + 60), "1 minute ago");
        assert_eq!(format_age_words(base, base + 3 * 60 + 25), "3 minutes ago");
        assert_eq!(format_age_words(base, base + 3_600), "1 hour ago");
        assert_eq!(format_age_words(base, base + 5 * 3_600 + 120), "5 hours ago");
        assert_eq!(format_age_words(base, base + 86_400), "1 day ago");
        assert_eq!(format_age_words(base, base + 4 * 86_400 + 3_600), "4 days ago");

        // Fixed-offset plain "since HH:MM, <age>" check: UTC+2 -> 13:58.
        let plus_two = FixedOffset::east_opt(2 * 3_600).unwrap();
        assert_eq!(
            format_since_plain_with_offset(Some(base), base + 180, plus_two),
            "since 13:58, 3 minutes ago"
        );
        assert_eq!(
            format_since_plain_with_offset(None, base + 180, plus_two),
            "since: not recorded"
        );
    }

    #[test]
    fn check_line_shows_local_time_then_utc_in_brackets_with_fixed_clock() {
        // Fixed clock: 2026-12-04 11:58:00 UTC.
        let ts: u64 = 1_796_385_480;
        let plus_one = FixedOffset::east_opt(3_600).unwrap();
        assert_eq!(
            format_unix_local_and_utc_with_offset(ts, plus_one),
            "2026-12-04 12:58 (2026-12-04 11:58 UTC)"
        );

        let minus_five = FixedOffset::west_opt(5 * 3_600).unwrap();
        assert_eq!(
            format_unix_local_and_utc_with_offset(ts, minus_five),
            "2026-12-04 06:58 (2026-12-04 11:58 UTC)"
        );

        // Also exercise format_last_check_plain directly to confirm the check line format.
        let lc = crate::LastCheckOutput {
            reachable: true,
            kex_algorithm: Some("mlkem768x25519-sha256".to_string()),
            pq_kex: true,
            kex_plain: "post-quantum (mlkem768x25519-sha256)".to_string(),
            error: None,
            checked: ts,
            checked_when: format_unix_utc(ts),
        };
        let line = crate::format_last_check_plain(Some(&lc), &plain_style());
        let expected_stamp = format_unix_local_and_utc(ts);
        assert!(
            line.contains(&format!("checked {expected_stamp}")),
            "line:\n{line}"
        );
        assert!(
            line.ends_with("(2026-12-04 11:58 UTC)"),
            "line:\n{line}"
        );
    }

    #[test]
    fn forward_to_closed_remote_port_ends_child_and_reports_plain_sentence() {
        let m = make_machines();
        m.save("server", "user@192.0.2.10").unwrap();
        m.host().push_check_ok("mlkem768x25519-sha256");
        m.host().with_state(|s| s.probe_target_ok = false);

        let mut out = Vec::new();
        let mut err = Vec::new();
        let code =
            run_forward_with_io(&m, "server", 8081, None, false, false, &mut out, &mut err)
                .unwrap();
        assert_eq!(code, ExitCode::from(1));
        assert!(out.is_empty(), "stdout should be empty");
        let msg = String::from_utf8(err).unwrap();
        assert!(
            msg.contains("Nothing answers on port 8081 of server"),
            "stderr:\n{msg}"
        );
        assert!(
            msg.contains("eva machines check server"),
            "stderr:\n{msg}"
        );
        // Single plain sentence (one line).
        assert_eq!(msg.trim().lines().count(), 1, "stderr:\n{msg}");
        // Spawned child was ended and no tunnel or link record was left behind.
        assert_eq!(m.host().with_state(|s| s.ended_children.clone()), vec![1]);
        assert!(m.list_forwards().is_empty());
        assert!(m.links().is_empty());

        // Same failure under --json returns exit code 1 with error field.
        m.host().push_check_ok("mlkem768x25519-sha256");
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code =
            run_forward_with_io(&m, "server", 8081, None, false, true, &mut out, &mut err)
                .unwrap();
        assert_eq!(code, ExitCode::from(1));
        let doc: Value = serde_json::from_slice(&out).unwrap();
        let err_str = doc["error"].as_str().unwrap();
        assert!(err_str.contains("Nothing answers on port 8081 of server"));
        assert!(err_str.contains("eva machines check server"));
        assert_eq!(m.host().with_state(|s| s.ended_children.clone()), vec![1, 2]);
    }
}

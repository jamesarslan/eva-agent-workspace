//! Windows forwards outlive the invoking CLI. Keep SSH isolated from the
//! caller's redirected streams and verify the process before stopping it.
use super::{CommandError, ProcessInfo};
use std::io;
use std::path::Path;
use std::time::Duration;
use winsafe::{co, guard::CloseHandlePiGuard, prelude::*, HPROCESS, STARTUPINFO};

pub(super) type Child = CloseHandlePiGuard;

pub(super) fn spawn(argv: &[String], log: &Path) -> Result<Child, CommandError> {
    let Some((program, args)) = argv.split_first() else {
        return Err(CommandError::NotFound);
    };
    if program != "ssh" || !args.iter().any(|a| a == "-NT") {
        return Err(CommandError::Io("Expected an SSH port forward.".into()));
    }
    let binary = which::which("ssh.exe").map_err(|_| CommandError::NotFound)?;
    let binary = binary.to_str().ok_or(CommandError::NotFound)?;
    let log = log
        .to_str()
        .ok_or_else(|| CommandError::Io("Invalid SSH log path.".into()))?;
    launch(
        binary,
        ["-E", log]
            .into_iter()
            .chain(args.iter().map(String::as_str)),
    )
}

fn launch<'a>(binary: &'a str, args: impl Iterator<Item = &'a str>) -> Result<Child, CommandError> {
    // No shell. Eva generates these switches, filenames and destinations.
    // Quote each argument, rejecting anything that could end its quotes.
    let mut line = String::new();
    for arg in std::iter::once(binary).chain(args) {
        if arg.contains(['"', '\0', '\n', '\r']) || arg.ends_with('\\') {
            return Err(CommandError::Io("Invalid SSH forward argument.".into()));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push('"');
        line.push_str(arg);
        line.push('"');
    }
    // With handle inheritance enabled, even SSH's unused copies of the CLI's
    // output pipes keep a caller waiting for EOF until disconnect.
    HPROCESS::CreateProcess(
        Some(binary),
        Some(&line),
        None,
        None,
        false,
        co::CREATE::NO_WINDOW,
        None,
        None,
        &mut STARTUPINFO::default(),
    )
    .map_err(|e| CommandError::Io(e.to_string()))
}

pub(super) fn poll(child: &Child) -> Option<i32> {
    match child.hProcess.WaitForSingleObject(Some(0)) {
        Ok(co::WAIT::TIMEOUT) => None,
        _ => Some(child.hProcess.GetExitCodeProcess().unwrap_or(1) as i32),
    }
}

fn describe(process: &HPROCESS, pid: u32) -> Option<ProcessInfo> {
    let path = process
        .QueryFullProcessImageName(co::PROCESS_NAME::WIN32)
        .ok()?;
    let mut birth = winsafe::FILETIME::default();
    process
        .GetProcessTimes(
            &mut birth,
            &mut Default::default(),
            &mut Default::default(),
            &mut Default::default(),
        )
        .ok()?;
    let ticks = ((birth.dwHighDateTime as u64) << 32) | u64::from(birth.dwLowDateTime);
    let unix_ticks = ticks.checked_sub(116_444_736_000_000_000)?;
    Some(ProcessInfo {
        pid,
        name: Path::new(&path).file_name()?.to_str()?.to_owned(),
        create_time_secs: unix_ticks as f64 / 10_000_000.0,
        is_zombie: process.WaitForSingleObject(Some(0)).ok()? != co::WAIT::TIMEOUT,
    })
}

const QUERY: co::PROCESS = co::PROCESS::QUERY_LIMITED_INFORMATION;

pub(super) fn inspect(pid: u32) -> Option<ProcessInfo> {
    let process = HPROCESS::OpenProcess(QUERY | co::PROCESS::SYNCHRONIZE, false, pid).ok()?;
    describe(&process, pid)
}

pub(super) fn terminate(process: &HPROCESS, grace: Duration) -> io::Result<()> {
    if process.WaitForSingleObject(Some(0)) == Ok(co::WAIT::OBJECT_0) {
        return Ok(());
    }
    process.TerminateProcess(1).map_err(io::Error::other)?;
    let timeout = grace.as_millis().min(u32::MAX as u128) as u32;
    if process.WaitForSingleObject(Some(timeout)) == Ok(co::WAIT::OBJECT_0) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "SSH is still running.",
        ))
    }
}

pub(super) fn stop(expected: &ProcessInfo, grace: Duration) -> io::Result<()> {
    // Recheck identity and stop using one handle. A PID can be reused
    // between listing a saved forward and the user clicking Disconnect.
    let process = HPROCESS::OpenProcess(
        QUERY | co::PROCESS::SYNCHRONIZE | co::PROCESS::TERMINATE,
        false,
        expected.pid,
    )
    .map_err(io::Error::other)?;
    let current = describe(&process, expected.pid)
        .ok_or_else(|| io::Error::other("Could not verify the SSH process."))?;
    if current.create_time_secs != expected.create_time_secs
        || !current.name.eq_ignore_ascii_case("ssh.exe")
    {
        return Err(io::Error::other("The SSH process has changed."));
    }
    terminate(&process, grace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MachineHost, Machines, SystemHost, TunnelRecord};
    use std::{env, fs, process, thread};

    #[test]
    fn redirected_parent_exits_and_only_its_original_forward_can_be_stopped() {
        // Use the test binary as a silent, short-lived ssh.exe. No SSH
        // installation, remote credentials or network are needed.
        let exe = env::current_exe().unwrap();
        let name = "host::windows_forward::tests::redirected_parent_exits_and_only_its_original_forward_can_be_stopped";
        let args = ["--exact", name, "--nocapture"];
        if exe.file_name().unwrap() == "ssh.exe" {
            thread::sleep(Duration::from_secs(12));
            return;
        }
        let runner = "forward-parent.exe";
        if exe.file_name().unwrap() == runner {
            let bin = env::current_dir().unwrap().join("ssh.exe");
            let child = launch(bin.to_str().unwrap(), args.into_iter()).unwrap();
            assert!(poll(&child).is_none());
            println!("FORWARD_PID={}", child.dwProcessId);
            return;
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("eva forward test {} {stamp}", process::id()));
        fs::create_dir(&dir).unwrap();
        let fixture = dir.join("ssh.exe");
        fs::copy(&exe, &fixture).unwrap();
        let parent = dir.join(runner);
        fs::copy(&exe, &parent).unwrap();
        let output = process::Command::new(&parent)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let pid = stdout
            .split_once("FORWARD_PID=")
            .unwrap()
            .1
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        // An inherited output handle would block output() until SSH exited.
        let info = inspect(pid)
            .filter(|p| !p.is_zombie)
            .expect("SSH should still be running");
        let process = HPROCESS::OpenProcess(QUERY | co::PROCESS::SYNCHRONIZE, false, pid).unwrap();
        let image = process
            .QueryFullProcessImageName(co::PROCESS_NAME::WIN32)
            .unwrap();
        assert_eq!(
            fs::canonicalize(image).unwrap(),
            fs::canonicalize(&fixture).unwrap()
        );
        let manager = Machines::new(&dir, SystemHost::new());
        let saved = TunnelRecord {
            pid: Some(pid),
            born: Some(info.create_time_secs),
            ..Default::default()
        };
        let json = serde_json::to_string(&saved).unwrap();
        let owned = manager
            .owned_tunnel(&serde_json::from_str(&json).unwrap())
            .unwrap();
        let mut recent = saved.clone();
        recent.born = Some(owned.create_time_secs - 0.001);
        assert!(manager.owned_tunnel(&recent).is_none());
        let mut stale = owned.clone();
        stale.create_time_secs -= 1.0;
        let grace = Duration::from_secs(3);
        assert!(manager.host().stop_forward(&stale, grace).is_err());
        assert_eq!(process.WaitForSingleObject(Some(0)), Ok(co::WAIT::TIMEOUT));
        manager.host().stop_forward(&owned, grace).unwrap();
        assert_eq!(process.WaitForSingleObject(Some(0)), Ok(co::WAIT::OBJECT_0));
        drop(process);
        fs::remove_file(parent).unwrap();
        fs::remove_file(fixture).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}

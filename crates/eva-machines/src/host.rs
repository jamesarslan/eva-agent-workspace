use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::process::Child;
use std::process::{Command, Stdio};
#[cfg(windows)]
mod windows_forward;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
#[cfg(windows)]
use windows_forward::Child;

/// Result of running a subprocess to completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub exit_code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Failure modes when invoking a subprocess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    NotFound,
    Timeout,
    Io(String),
}

/// Minimal metadata for an OS process used to verify forward ownership.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
    pub create_time_secs: f64,
    pub is_zombie: bool,
}

/// Opaque handle to a background SSH forward child process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChildHandle {
    pub id: u64,
    pub pid: u32,
}

/// Abstraction over SSH, subprocess, port, filesystem, and clock operations so
/// unit tests can inject a deterministic in-memory fake.
pub trait MachineHost {
    fn run_command(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<CommandOutput, CommandError>;

    fn spawn_forward(
        &self,
        argv: &[String],
        stderr_log: &Path,
    ) -> Result<ChildHandle, CommandError>;

    fn poll_child(&self, child: &ChildHandle) -> Option<i32>;

    fn end_child(&self, child: &ChildHandle, grace: Duration);

    fn inspect_process(&self, pid: u32) -> Option<ProcessInfo>;

    fn end_pid(&self, pid: u32, grace: Duration);

    /// Keep the record if a verified forward cannot be stopped.
    fn stop_forward(&self, expected: &ProcessInfo, grace: Duration) -> io::Result<()> {
        self.end_pid(expected.pid, grace);
        Ok(())
    }

    fn bind_free_port(&self, preferred: Option<u16>) -> Result<u16, String>;

    fn pid_listening_on_port(&self, pid: u32, port: u16) -> Option<bool>;

    fn port_accepts(&self, port: u16) -> bool;

    /// Probe a newly opened local forward port to verify that something answers
    /// on the remote side (returning `false` if the remote side immediately
    /// refuses or closes the connection).
    fn probe_forward_target(&self, _local_port: u16, _stderr_log: &Path) -> bool {
        true
    }

    fn read_file(&self, path: &Path) -> Result<Vec<u8>, io::Error>;

    fn write_file_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), io::Error>;

    fn remove_file(&self, path: &Path) -> Result<(), io::Error>;

    fn ensure_private_dir(&self, path: &Path) -> Result<(), io::Error>;

    fn file_exists(&self, path: &Path) -> bool;

    fn list_tunnel_files(&self, dir: &Path) -> Result<Vec<PathBuf>, io::Error>;

    fn now_unix_secs(&self) -> u64;

    fn sleep_ms(&self, millis: u64);
}

/// Production host backed by the local operating system (Linux, macOS, Windows).
pub struct SystemHost {
    next_id: AtomicU64,
    children: Mutex<HashMap<u64, Child>>,
}

impl Default for SystemHost {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemHost {
    pub fn new() -> Self {
        Self {
            next_id: AtomicU64::new(1),
            children: Mutex::new(HashMap::new()),
        }
    }
}

impl MachineHost for SystemHost {
    fn run_command(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<CommandOutput, CommandError> {
        let Some((program, args)) = argv.split_first() else {
            return Err(CommandError::Io("empty command".to_string()));
        };
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|err| {
            if err.kind() == io::ErrorKind::NotFound {
                CommandError::NotFound
            } else {
                CommandError::Io(err.to_string())
            }
        })?;

        let stdin_thread = if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let owned = bytes.to_vec();
            Some(thread::spawn(move || {
                let _ = pipe.write_all(&owned);
            }))
        } else {
            None
        };

        let mut stdout_pipe = child.stdout.take();
        let stdout_thread = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(p) = &mut stdout_pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        });

        let mut stderr_pipe = child.stderr.take();
        let stderr_thread = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(p) = &mut stderr_pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        });

        let deadline = Instant::now() + timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        if let Some(t) = stdin_thread {
                            let _ = t.join();
                        }
                        let _ = stdout_thread.join();
                        let _ = stderr_thread.join();
                        return Err(CommandError::Timeout);
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(CommandError::Io(err.to_string()));
                }
            }
        };

        if let Some(t) = stdin_thread {
            let _ = t.join();
        }
        let stdout = stdout_thread.join().unwrap_or_default();
        let stderr = stderr_thread.join().unwrap_or_default();

        Ok(CommandOutput {
            exit_code: status.code().unwrap_or(-1),
            stdout,
            stderr,
        })
    }

    fn spawn_forward(
        &self,
        argv: &[String],
        stderr_log: &Path,
    ) -> Result<ChildHandle, CommandError> {
        if let Some(parent) = stderr_log.parent() {
            fs::create_dir_all(parent).map_err(|e| CommandError::Io(e.to_string()))?;
        }
        let log_file = File::create(stderr_log).map_err(|e| CommandError::Io(e.to_string()))?;
        #[cfg(windows)]
        let (child, pid) = {
            drop(log_file);
            let child = windows_forward::spawn(argv, stderr_log)?;
            let pid = child.dwProcessId;
            (child, pid)
        };
        #[cfg(not(windows))]
        let (child, pid) = {
            let Some((program, args)) = argv.split_first() else {
                return Err(CommandError::Io("empty command".to_string()));
            };
            let mut cmd = Command::new(program);
            cmd.args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::from(log_file));
            let child = cmd.spawn().map_err(|err| {
                if err.kind() == io::ErrorKind::NotFound {
                    CommandError::NotFound
                } else {
                    CommandError::Io(err.to_string())
                }
            })?;
            let pid = child.id();
            (child, pid)
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = self.children.lock() {
            #[cfg(windows)]
            guard.retain(|_, previous| windows_forward::poll(previous).is_none());
            guard.insert(id, child);
        }
        Ok(ChildHandle { id, pid })
    }

    fn poll_child(&self, child: &ChildHandle) -> Option<i32> {
        let mut guard = self.children.lock().ok()?;
        let proc = guard.get_mut(&child.id)?;
        #[cfg(windows)]
        return windows_forward::poll(proc);
        #[cfg(not(windows))]
        match proc.try_wait() {
            Ok(Some(status)) => Some(status.code().unwrap_or(-1)),
            Ok(None) | Err(_) => None,
        }
    }

    fn end_child(&self, child: &ChildHandle, grace: Duration) {
        let maybe_proc = self
            .children
            .lock()
            .ok()
            .and_then(|mut g| g.remove(&child.id));
        #[cfg(windows)]
        if let Some(proc) = maybe_proc {
            let _ = windows_forward::terminate(&proc.hProcess, grace);
        }
        #[cfg(not(windows))]
        if let Some(mut proc) = maybe_proc {
            send_terminate(proc.id());
            let deadline = Instant::now() + grace;
            loop {
                match proc.try_wait() {
                    Ok(Some(_)) => return,
                    Ok(None) if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    _ => break,
                }
            }
            let _ = proc.kill();
            let _ = proc.wait();
        }
    }

    fn inspect_process(&self, pid: u32) -> Option<ProcessInfo> {
        inspect_os_process(pid)
    }

    #[cfg(windows)]
    fn stop_forward(&self, expected: &ProcessInfo, grace: Duration) -> io::Result<()> {
        windows_forward::stop(expected, grace)?;
        if let Ok(mut children) = self.children.lock() {
            children.retain(|_, child| child.dwProcessId != expected.pid);
        }
        Ok(())
    }

    #[cfg(windows)]
    fn end_pid(&self, pid: u32, grace: Duration) {
        // Without a saved creation time only a child we still hold is safe.
        if let Ok(mut children) = self.children.lock() {
            children.retain(|_, child| {
                child.dwProcessId != pid
                    || windows_forward::terminate(&child.hProcess, grace).is_err()
            });
        }
    }

    #[cfg(not(windows))]
    fn end_pid(&self, pid: u32, grace: Duration) {
        send_terminate(pid);
        let deadline = Instant::now() + grace;
        while Instant::now() < deadline {
            match inspect_os_process(pid) {
                None => return,
                Some(info) if info.is_zombie => return,
                Some(_) => thread::sleep(Duration::from_millis(25)),
            }
        }
        send_kill(pid);
    }

    fn bind_free_port(&self, preferred: Option<u16>) -> Result<u16, String> {
        let mut candidates = Vec::with_capacity(2);
        if let Some(p) = preferred {
            if p >= 1024 {
                candidates.push(p);
            }
        }
        candidates.push(0);
        for candidate in candidates {
            if let Ok(listener) = TcpListener::bind(("127.0.0.1", candidate)) {
                if let Ok(addr) = listener.local_addr() {
                    return Ok(addr.port());
                }
            }
        }
        Err("This computer has no free loopback port; close some programs, then retry.".to_string())
    }

    fn pid_listening_on_port(&self, pid: u32, port: u16) -> Option<bool> {
        os_pid_listening_on_port(pid, port)
    }

    fn port_accepts(&self, port: u16) -> bool {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        TcpStream::connect_timeout(&addr, Duration::from_millis(500)).is_ok()
    }

    fn probe_forward_target(&self, local_port: u16, stderr_log: &Path) -> bool {
        let addr = SocketAddr::from(([127, 0, 0, 1], local_port));
        let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let mut buf = [0u8; 1];
        match stream.read(&mut buf) {
            Ok(0) => false,
            Ok(_) => true,
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if let Ok(log) = fs::read_to_string(stderr_log) {
                    let lower = log.to_ascii_lowercase();
                    if lower.contains("open failed")
                        || lower.contains("connect failed")
                        || lower.contains("administratively prohibited")
                    {
                        return false;
                    }
                }
                true
            }
            Err(_) => false,
        }
    }

    fn read_file(&self, path: &Path) -> Result<Vec<u8>, io::Error> {
        fs::read(path)
    }

    fn write_file_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), io::Error> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let stamp = self.next_id.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), stamp));
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> Result<(), io::Error> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }

    fn ensure_private_dir(&self, path: &Path) -> Result<(), io::Error> {
        fs::create_dir_all(path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    fn file_exists(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn list_tunnel_files(&self, dir: &Path) -> Result<Vec<PathBuf>, io::Error> {
        let mut out = Vec::new();
        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(err) => return Err(err),
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if name.starts_with("tunnel") && name.ends_with(".json") {
                    out.push(path);
                }
            }
        }
        out.sort();
        Ok(out)
    }

    fn now_unix_secs(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn sleep_ms(&self, millis: u64) {
        thread::sleep(Duration::from_millis(millis));
    }
}

#[cfg(not(windows))]
fn send_terminate(pid: u32) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(not(windows))]
fn send_kill(pid: u32) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(target_os = "linux")]
fn inspect_os_process(pid: u32) -> Option<ProcessInfo> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let name = stat[open + 1..close].to_string();
    let rest: Vec<&str> = stat[close + 2..].split_whitespace().collect();
    let state = *rest.first()?;
    let starttime_ticks: u64 = rest.get(19)?.parse().ok()?;
    let btime = linux_boot_time_secs()?;
    // Linux USER_HZ is 100 on all supported x86_64/aarch64 kernels.
    let create_time_secs = btime as f64 + (starttime_ticks as f64 / 100.0);
    Some(ProcessInfo {
        pid,
        name,
        create_time_secs,
        is_zombie: state == "Z",
    })
}

#[cfg(target_os = "linux")]
fn linux_boot_time_secs() -> Option<u64> {
    let text = fs::read_to_string("/proc/stat").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("btime ") {
            if let Ok(val) = rest.trim().parse::<u64>() {
                return Some(val);
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn inspect_os_process(pid: u32) -> Option<ProcessInfo> {
    let output = Command::new("ps")
        .env("TZ", "UTC")
        .env("LC_ALL", "C")
        .args(["-p", &pid.to_string(), "-o", "lstart=,state=,comm="])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().next()?;
    parse_macos_ps_line(pid, line)
}

/// Parse one output line of `TZ=UTC LC_ALL=C ps -p <pid> -o lstart=,state=,comm=`
/// (e.g. `Fri Dec  4 11:58:02 2026 Ss /usr/bin/ssh`) into a `ProcessInfo`.
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub(crate) fn parse_macos_ps_line(pid: u32, line: &str) -> Option<ProcessInfo> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut tokens = trimmed.split_whitespace();
    let _weekday = tokens.next()?;
    let month_str = tokens.next()?;
    let day_str = tokens.next()?;
    let time_str = tokens.next()?;
    let year_str = tokens.next()?;
    let state = tokens.next()?;
    let comm_parts: Vec<&str> = tokens.collect();
    if comm_parts.is_empty() {
        return None;
    }
    let comm = comm_parts.join(" ");
    let create_time_secs = parse_utc_lstart_secs(month_str, day_str, time_str, year_str)? as f64;
    let name = Path::new(&comm)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&comm)
        .to_string();
    Some(ProcessInfo {
        pid,
        name,
        create_time_secs,
        is_zombie: state.starts_with('Z'),
    })
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn parse_utc_lstart_secs(
    month_str: &str,
    day_str: &str,
    time_str: &str,
    year_str: &str,
) -> Option<u64> {
    let month: u64 = match month_str {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let day: u64 = day_str.parse().ok()?;
    let year: i64 = year_str.parse().ok()?;
    if !(1..=31).contains(&day) || year < 1970 {
        return None;
    }
    let mut hms = time_str.split(':');
    let hour: u64 = hms.next()?.parse().ok()?;
    let minute: u64 = hms.next()?.parse().ok()?;
    let second: u64 = hms.next()?.parse().ok()?;
    if hms.next().is_some() || hour >= 24 || minute >= 60 || second > 60 {
        return None;
    }
    // Days since 1970-01-01 (Howard Hinnant's civil-from-days inverse).
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    if days < 0 {
        return None;
    }
    Some(days as u64 * 86_400 + hour * 3_600 + minute * 60 + second)
}

#[cfg(windows)]
use windows_forward::inspect as inspect_os_process;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn inspect_os_process(_pid: u32) -> Option<ProcessInfo> {
    None
}

#[cfg(target_os = "linux")]
fn os_pid_listening_on_port(pid: u32, port: u16) -> Option<bool> {
    let mut inodes = Vec::new();
    let tcp = fs::read_to_string("/proc/net/tcp").ok()?;
    for line in tcp.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 10 {
            continue;
        }
        // State 0A = TCP_LISTEN.
        if cols[3] != "0A" {
            continue;
        }
        if let Some((_, hex_port)) = cols[1].split_once(':') {
            if u16::from_str_radix(hex_port, 16).ok() == Some(port) {
                inodes.push(format!("socket:[{}]", cols[9]));
            }
        }
    }
    if inodes.is_empty() {
        return Some(false);
    }
    let fds = fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
    for entry in fds.flatten() {
        if let Ok(target) = fs::read_link(entry.path()) {
            if let Some(s) = target.to_str() {
                if inodes.iter().any(|inode| inode == s) {
                    return Some(true);
                }
            }
        }
    }
    Some(false)
}

#[cfg(not(target_os = "linux"))]
fn os_pid_listening_on_port(_pid: u32, _port: u16) -> Option<bool> {
    None
}

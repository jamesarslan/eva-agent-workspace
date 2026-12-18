//! Host-machine abstraction trait ([`EngineHost`]) and real-machine implementation ([`RealHost`]).

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use eva_catalog::{CancelToken, DiskSpace, HttpClient, SystemDiskSpace, UreqHttpClient};
use serde::{Deserialize, Serialize};

use crate::error::EngineError;

/// Path checked for `nvidia-smi` inside WSL2 when not on `PATH`.
pub const WSL_NVIDIA_SMI: &str = "/usr/lib/wsl/lib/nvidia-smi";

/// Standard Linux Vulkan loader paths checked before falling back to `ldconfig`.
pub const VULKAN_PATHS: [&str; 3] = [
    "/usr/lib/x86_64-linux-gnu/libvulkan.so.1",
    "/usr/lib64/libvulkan.so.1",
    "/usr/lib/libvulkan.so.1",
];

/// Windows registry key listing display adapters.
pub const DISPLAY_CLASS: &str =
    r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}";

/// Operating system family recognized by the engine installer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum System {
    Windows,
    Linux,
    Macos,
}

impl System {
    /// Lowercase OS name matching the Python reference (`"windows"`, `"linux"`, `"macos"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Macos => "macos",
        }
    }

    /// Detect the current host OS at compile time.
    pub fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::Linux
        }
    }
}

impl fmt::Display for System {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for System {
    type Err = EngineError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "windows" => Ok(Self::Windows),
            "linux" => Ok(Self::Linux),
            "macos" => Ok(Self::Macos),
            other => Err(EngineError::InvalidArgument(format!(
                "Unsupported operating system: {other}."
            ))),
        }
    }
}

/// GPU vendor recognized during hardware detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Vendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
}

impl Vendor {
    /// Lowercase vendor name (`"nvidia"`, `"amd"`, `"intel"`, `"apple"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nvidia => "nvidia",
            Self::Amd => "amd",
            Self::Intel => "intel",
            Self::Apple => "apple",
        }
    }
}

impl fmt::Display for Vendor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Engine compute backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Cuda,
    Vulkan,
    Cpu,
    Metal,
}

impl Backend {
    /// Lowercase backend identifier (`"cuda"`, `"vulkan"`, `"cpu"`, `"metal"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cuda => "cuda",
            Self::Vulkan => "vulkan",
            Self::Cpu => "cpu",
            Self::Metal => "metal",
        }
    }

    /// Human-readable label (`"CUDA"`, `"Vulkan"`, `"CPU"`, `"Metal"`).
    pub fn label(self) -> &'static str {
        match self {
            Self::Cuda => "CUDA",
            Self::Vulkan => "Vulkan",
            Self::Cpu => "CPU",
            Self::Metal => "Metal",
        }
    }
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Backend {
    type Err = EngineError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "cuda" => Ok(Self::Cuda),
            "vulkan" => Ok(Self::Vulkan),
            "cpu" => Ok(Self::Cpu),
            "metal" => Ok(Self::Metal),
            _ => Err(EngineError::InvalidArgument(
                "Choose auto, cuda, vulkan or cpu for the engine build.".to_string(),
            )),
        }
    }
}

/// Release channel for `llama.cpp` builds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseChannel {
    Mainline,
    Unsloth,
}

impl ReleaseChannel {
    /// Lowercase channel name (`"mainline"` or `"unsloth"`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mainline => "mainline",
            Self::Unsloth => "unsloth",
        }
    }
}

impl FromStr for ReleaseChannel {
    type Err = EngineError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "" | "mainline" => Ok(Self::Mainline),
            "unsloth" => Ok(Self::Unsloth),
            _ => Err(EngineError::InvalidArgument(
                "Choose mainline or unsloth for the llama.cpp release.".to_string(),
            )),
        }
    }
}

/// Captured output of a short-lived external command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Identity and cheap resource snapshot of a live OS process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    /// Operating-system process identifier.
    pub pid: u32,
    /// Platform-stable start-time token (Linux `/proc/<pid>/stat` start ticks,
    /// macOS `ps lstart`, or Windows `CreationDate`).
    pub start_id: String,
    /// Executable path or command name associated with the process.
    pub program: String,
    /// Resident set size in bytes, when cheaply readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rss_bytes: Option<u64>,
}

/// Small host abstraction so every machine probe, external command, filesystem move/clear,
/// disk-space check, and HTTP request can be faked in unit tests.
pub trait EngineHost {
    /// Host operating system family.
    fn system(&self) -> System;

    /// Host CPU architecture string (e.g., `"x86_64"`, `"amd64"`, `"arm64"`, `"aarch64"`).
    fn arch(&self) -> String;

    /// Locate an executable on `PATH`.
    fn which(&self, program: &str) -> Option<PathBuf>;

    /// Return `true` if `path` exists as a regular file.
    fn file_exists(&self, path: &Path) -> bool;

    /// Return `true` if `path` exists on disk (file, symlink, or directory).
    fn path_exists(&self, path: &Path) -> bool {
        self.file_exists(path)
    }

    /// Look up an environment variable.
    fn env_var(&self, key: &str) -> Option<String>;

    /// Run a short external command with `stdin` closed and a wall-clock timeout.
    fn run_command(
        &self,
        program: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        timeout: Duration,
    ) -> io::Result<CommandOutput>;

    /// Run an external command (such as `git clone`) while polling `cancel`.
    fn run_command_cancellable(
        &self,
        program: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        cancel: Option<&CancelToken>,
    ) -> Result<i32, EngineError>;

    /// Path to `/sys/class/drm` on Linux.
    fn linux_drm_root(&self) -> PathBuf {
        PathBuf::from("/sys/class/drm")
    }

    /// Fallback Linux Vulkan loader probe (equivalent to `ctypes.util.find_library("vulkan")`).
    fn linux_find_vulkan_library(&self) -> bool;

    /// Windows display adapter `(MatchingDeviceId, DriverDesc)` pairs.
    fn windows_display_adapters(&self) -> Vec<(String, String)>;

    /// Whether a managed model server process is currently running.
    fn server_running(&self) -> bool {
        false
    }

    /// Locate the named runtime executable under `data_dir/runtime/<target>`.
    fn runtime_binary_path(&self, data_dir: &Path, target: &str, exe: &str) -> Option<PathBuf> {
        find_runtime_binary_path(self.system(), data_dir, target, exe)
    }

    /// Whether the named runtime executable is present under `data_dir/runtime/<target>`.
    fn runtime_binary_exists(&self, data_dir: &Path, target: &str, exe: &str) -> bool {
        self.runtime_binary_path(data_dir, target, exe).is_some()
    }

    /// Whether a Strata Flash Next preset file is present on this machine.
    fn flash_config_exists(&self, _data_dir: &Path) -> bool {
        false
    }

    /// Free bytes available on the drive holding `path`.
    fn free_space(&self, path: &Path) -> io::Result<u64>;

    /// HTTP client used for asset downloads and GitHub release lookups.
    fn http_client(&self) -> &dyn HttpClient;

    /// Cancellable pause used for retries and polling.
    fn sleep(&self, duration: Duration, cancel: Option<&CancelToken>) {
        if let Some(token) = cancel {
            token.wait(duration);
        } else if !duration.is_zero() {
            thread::sleep(duration);
        }
    }

    /// Retry wait base duration for `eva_catalog::fetch` (1s in production, 0ms in unit tests).
    fn fetch_retry_wait(&self) -> Duration {
        eva_catalog::RETRY_WAIT
    }

    /// Atomically move `src` into `dst`.
    fn replace_path(&self, src: &Path, dst: &Path) -> io::Result<()> {
        fs::rename(src, dst)
    }

    /// Recursively delete `path`.
    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::remove_dir_all(path)
    }

    /// Current wall-clock time as seconds since the Unix epoch.
    fn now_unix_secs(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }

    /// Return `true` when something is accepting TCP connections on `127.0.0.1:<port>`.
    fn port_listening(&self, _port: u16) -> bool {
        false
    }

    /// Return `true` when `GET http://127.0.0.1:<port>/health` answers with HTTP 200.
    fn health_ok(&self, _port: u16) -> bool {
        false
    }

    /// Return `true` when `GET http://127.0.0.1:<port>/health` answers with HTTP 200,
    /// sending `Authorization: Bearer <key>` when `api_key` is `Some`.
    fn health_ok_with_key(&self, port: u16, api_key: Option<&str>) -> bool {
        let _ = api_key;
        self.health_ok(port)
    }

    /// Fill `buf` with cryptographically secure random bytes from the operating system.
    fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String> {
        getrandom::getrandom(buf)
            .map_err(|e| format!("Could not read random bytes from the system: {e}"))
    }

    /// Spawn a detached background process with stdout and stderr redirected to `log_path`.
    fn spawn_detached(
        &self,
        _program: &Path,
        _args: &[String],
        _env: &[(String, String)],
        _log_path: &Path,
    ) -> io::Result<u32> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "spawn_detached is not supported on this host",
        ))
    }

    /// Inspect a live process by PID, returning `None` if it does not exist or is a zombie.
    fn process_identity(&self, _pid: u32) -> Option<ProcessIdentity> {
        None
    }

    /// Request a graceful stop (SIGTERM on Unix, taskkill on Windows) for `pid`.
    fn terminate_process(&self, _pid: u32) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "terminate_process is not supported on this host",
        ))
    }

    /// Force-kill (SIGKILL on Unix, `taskkill /F` on Windows) `pid`.
    fn kill_process(&self, _pid: u32) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "kill_process is not supported on this host",
        ))
    }
}

/// Recursively search `data_dir/runtime/<target>` for `exe` (stripping `.exe` off Windows)
/// and return its path if found.
pub fn find_runtime_binary_path(
    system: System,
    data_dir: &Path,
    target: &str,
    exe: &str,
) -> Option<PathBuf> {
    let wanted = if system == System::Windows {
        exe
    } else {
        exe.strip_suffix(".exe").unwrap_or(exe)
    };
    let root = data_dir.join("runtime").join(target);
    if !root.is_dir() {
        return None;
    }
    let direct = root.join(wanted);
    if direct.is_file() {
        return Some(direct);
    }
    find_file_named(&root, wanted)
}

/// Recursively search `data_dir/runtime/<target>` for `exe` (stripping `.exe` off Windows).
pub fn find_runtime_binary(system: System, data_dir: &Path, target: &str, exe: &str) -> bool {
    find_runtime_binary_path(system, data_dir, target, exe).is_some()
}

/// Recursively locate a regular file named `wanted` inside `root`.
pub(crate) fn find_file_named(root: &Path, wanted: &str) -> Option<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return None;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_file() {
            if path.file_name().and_then(|n| n.to_str()) == Some(wanted) {
                return Some(path);
            }
        } else if meta.is_dir() {
            if let Some(found) = find_file_named(&path, wanted) {
                return Some(found);
            }
        }
    }
    None
}

/// Recursively check whether any regular file named `wanted` exists inside `root`.
pub(crate) fn contains_file_named(root: &Path, wanted: &str) -> bool {
    find_file_named(root, wanted).is_some()
}

/// Parse Linux `/proc/<pid>/stat` returning `(state, start_ticks)` if valid.
///
/// Handles process names containing spaces or parentheses by anchoring on the last `')'`.
pub fn parse_linux_proc_stat(stat: &str) -> Option<(char, String)> {
    let rparen = stat.rfind(')')?;
    let rest = stat.get(rparen + 1..)?.trim_start();
    let mut fields = rest.split_whitespace();
    // Field 3 (index 0 after `)`): process state character.
    let state = fields.next()?.chars().next()?;
    // Field 22 (index 19 after `)`): starttime in clock ticks since boot.
    let starttime = fields.nth(18)?;
    if starttime.is_empty() || !starttime.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((state, starttime.to_string()))
}

/// Parse `VmRSS:` in bytes from Linux `/proc/<pid>/status`.
pub fn parse_linux_vm_rss_bytes(status: &str) -> Option<u64> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb_str = rest.split_whitespace().next()?;
            let kb: u64 = kb_str.parse().ok()?;
            return kb.checked_mul(1024);
        }
    }
    None
}

/// Parse `reg query` output for Windows display adapter `(MatchingDeviceId, DriverDesc)` rows.
///
/// Only four-digit subkeys (`0000`, `0001`, ...) up to 64 keys are considered, matching the
/// reference `winreg` scan.
pub fn parse_windows_reg_query(output: &str) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    let mut current_valid = false;
    let mut seen_subkeys = 0usize;
    let mut device: Option<String> = None;
    let mut desc = String::new();

    let flush = |rows: &mut Vec<(String, String)>,
                 device: &mut Option<String>,
                 desc: &mut String| {
        if let Some(dev) = device.take() {
            rows.push((dev, std::mem::take(desc)));
        } else {
            desc.clear();
        }
    };

    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("HKEY_") {
            flush(&mut rows, &mut device, &mut desc);
            let subkey = line.rsplit('\\').next().unwrap_or("");
            let is_four_digits = subkey.len() == 4 && subkey.bytes().all(|b| b.is_ascii_digit());
            if is_four_digits && seen_subkeys < 64 {
                seen_subkeys += 1;
                current_valid = true;
            } else {
                current_valid = false;
            }
            continue;
        }
        if !current_valid {
            continue;
        }
        if let Some(val) = parse_reg_value(line, "MatchingDeviceId") {
            device = Some(val.to_string());
        } else if let Some(val) = parse_reg_value(line, "DriverDesc") {
            desc = val.to_string();
        }
    }
    flush(&mut rows, &mut device, &mut desc);
    rows
}

fn parse_reg_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(key)?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    // Skip REG_SZ / REG_EXPAND_SZ / etc.
    let (_reg_type, value) = rest.split_once(char::is_whitespace)?;
    Some(value.trim())
}

/// Real-machine [`EngineHost`] implementation.
#[derive(Debug, Default)]
pub struct RealHost {
    http: UreqHttpClient,
    disk: SystemDiskSpace,
}

impl RealHost {
    /// Create a [`RealHost`] with the default `ureq` HTTP client.
    pub fn new() -> Self {
        Self {
            http: UreqHttpClient::new(),
            disk: SystemDiskSpace,
        }
    }
}

impl EngineHost for RealHost {
    fn system(&self) -> System {
        System::current()
    }

    fn arch(&self) -> String {
        std::env::consts::ARCH.to_ascii_lowercase()
    }

    fn which(&self, program: &str) -> Option<PathBuf> {
        let path_var = std::env::var_os("PATH")?;
        let exts: Vec<String> = if cfg!(windows) {
            std::env::var("PATHEXT")
                .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
                .split(';')
                .filter(|e| !e.is_empty())
                .map(|e| e.to_ascii_lowercase())
                .collect()
        } else {
            vec![String::new()]
        };

        for dir in std::env::split_paths(&path_var) {
            for ext in &exts {
                let candidate = if ext.is_empty()
                    || program.to_ascii_lowercase().ends_with(ext.as_str())
                {
                    dir.join(program)
                } else {
                    dir.join(format!("{program}{ext}"))
                };
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    fn file_exists(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn path_exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn env_var(&self, key: &str) -> Option<String> {
        std::env::var(key).ok()
    }

    fn run_command(
        &self,
        program: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        timeout: Duration,
    ) -> io::Result<CommandOutput> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn()?;
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let stdout_handle = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut pipe) = stdout_pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        });
        let stderr_handle = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut pipe) = stderr_pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        });
        let deadline = Instant::now() + timeout;
        loop {
            match child.try_wait()? {
                Some(status) => {
                    let stdout = stdout_handle.join().unwrap_or_default();
                    let stderr = stderr_handle.join().unwrap_or_default();
                    return Ok(CommandOutput {
                        status: status.code().unwrap_or(-1),
                        stdout: String::from_utf8_lossy(&stdout).into_owned(),
                        stderr: String::from_utf8_lossy(&stderr).into_owned(),
                    });
                }
                None => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = stdout_handle.join();
                        let _ = stderr_handle.join();
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "command timed out",
                        ));
                    }
                    thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }

    fn run_command_cancellable(
        &self,
        program: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        cancel: Option<&CancelToken>,
    ) -> Result<i32, EngineError> {
        let failed = || {
            EngineError::Git(
                "Git could not fetch the Strata source; check your connection and run engine setup again.".to_string(),
            )
        };
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().map_err(|_| failed())?;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Ok(status.code().unwrap_or(-1)),
                Ok(None) => {
                    if cancel.is_some_and(CancelToken::is_cancelled) {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(EngineError::Cancelled);
                    }
                    self.sleep(Duration::from_millis(250), cancel);
                }
                Err(_) => return Err(failed()),
            }
        }
    }

    fn linux_find_vulkan_library(&self) -> bool {
        let Some(ldconfig) = self
            .which("ldconfig")
            .or_else(|| {
                let p = PathBuf::from("/sbin/ldconfig");
                p.is_file().then_some(p)
            })
        else {
            return false;
        };
        match self.run_command(&ldconfig, &["-p"], &[], Duration::from_secs(2)) {
            Ok(out) if out.status == 0 => out.stdout.contains("libvulkan.so"),
            _ => false,
        }
    }

    fn windows_display_adapters(&self) -> Vec<(String, String)> {
        if !cfg!(windows) {
            return Vec::new();
        }
        let key = format!(r"HKLM\{DISPLAY_CLASS}");
        // Enumerate direct 4-digit adapter subkeys without `/s` (recursive `/s` walks huge
        // vendor driver trees and stalls on modern GPUs), then query each adapter key directly.
        let Ok(top) = self.run_command(Path::new("reg"), &["query", &key], &[], Duration::from_secs(3)) else {
            return Vec::new();
        };
        if top.status != 0 {
            return Vec::new();
        }
        let mut combined = String::new();
        let mut count = 0usize;
        for line in top.stdout.lines() {
            let sub = line.trim();
            let Some(tail) = sub.rsplit('\\').next() else { continue };
            if tail.len() == 4 && tail.bytes().all(|b| b.is_ascii_digit()) {
                if count >= 16 {
                    break;
                }
                count += 1;
                if let Ok(sub_out) = self.run_command(Path::new("reg"), &["query", sub], &[], Duration::from_secs(2)) {
                    if sub_out.status == 0 {
                        combined.push_str(&sub_out.stdout);
                        combined.push('\n');
                    }
                }
            }
        }
        parse_windows_reg_query(&combined)
    }

    fn free_space(&self, path: &Path) -> io::Result<u64> {
        self.disk.free_bytes(path)
    }

    fn http_client(&self) -> &dyn HttpClient {
        &self.http
    }

    fn port_listening(&self, port: u16) -> bool {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok()
    }

    fn health_ok(&self, port: u16) -> bool {
        self.health_ok_with_key(port, None)
    }

    fn health_ok_with_key(&self, port: u16, api_key: Option<&str>) -> bool {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
            return false;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        let auth_header = match api_key.map(str::trim).filter(|k| !k.is_empty()) {
            Some(key) => format!("Authorization: Bearer {key}\r\n"),
            None => String::new(),
        };
        let req = format!(
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth_header}Connection: close\r\n\r\n"
        );
        if stream.write_all(req.as_bytes()).is_err() {
            return false;
        }
        let mut buf = [0u8; 256];
        let Ok(n) = stream.read(&mut buf) else {
            return false;
        };
        if n == 0 {
            return false;
        }
        let head = String::from_utf8_lossy(&buf[..n]);
        let first_line = head.lines().next().unwrap_or("");
        let mut parts = first_line.split_whitespace();
        let _proto = parts.next();
        matches!(parts.next(), Some("200"))
    }

    fn spawn_detached(
        &self,
        program: &Path,
        args: &[String],
        env: &[(String, String)],
        log_path: &Path,
    ) -> io::Result<u32> {
        if let Some(parent) = log_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let stdout_file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(log_path)?;
        let stderr_file = stdout_file.try_clone()?;

        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file));
        for (k, v) in env {
            cmd.env(k, v);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let child = cmd.spawn()?;
        Ok(child.id())
    }

    fn process_identity(&self, pid: u32) -> Option<ProcessIdentity> {
        #[cfg(target_os = "linux")]
        {
            let proc_dir = PathBuf::from(format!("/proc/{pid}"));
            let stat = fs::read_to_string(proc_dir.join("stat")).ok()?;
            let (state, start_id) = parse_linux_proc_stat(&stat)?;
            if matches!(state, 'Z' | 'X' | 'x') {
                return None;
            }
            let program = fs::read_link(proc_dir.join("exe"))
                .ok()
                .map(|p| {
                    let s = p.to_string_lossy().into_owned();
                    s.strip_suffix(" (deleted)").unwrap_or(&s).to_string()
                })
                .or_else(|| {
                    let raw = fs::read(proc_dir.join("cmdline")).ok()?;
                    let first = raw.split(|&b| b == 0).next()?;
                    if first.is_empty() {
                        None
                    } else {
                        Some(String::from_utf8_lossy(first).into_owned())
                    }
                })
                .unwrap_or_default();
            let rss_bytes = fs::read_to_string(proc_dir.join("status"))
                .ok()
                .and_then(|s| parse_linux_vm_rss_bytes(&s));
            Some(ProcessIdentity {
                pid,
                start_id,
                program,
                rss_bytes,
            })
        }
        #[cfg(all(unix, not(target_os = "linux")))]
        {
            let pid_str = pid.to_string();
            let out = self
                .run_command(
                    Path::new("ps"),
                    &["-o", "state=,rss=,lstart=,comm=", "-p", &pid_str],
                    &[],
                    Duration::from_secs(2),
                )
                .ok()?;
            if out.status != 0 {
                return None;
            }
            let line = out.stdout.lines().find(|l| !l.trim().is_empty())?.trim();
            let mut tokens = line.split_whitespace();
            let state = tokens.next()?;
            if state.starts_with('Z') || state.starts_with('X') {
                return None;
            }
            let rss_kb: Option<u64> = tokens.next().and_then(|s| s.parse().ok());
            // lstart is 5 whitespace-separated tokens: Dow Mon DD HH:MM:SS YYYY
            let mut lstart_parts = Vec::with_capacity(5);
            for _ in 0..5 {
                lstart_parts.push(tokens.next()?);
            }
            let start_id = lstart_parts.join(" ");
            let program = tokens.collect::<Vec<_>>().join(" ");
            Some(ProcessIdentity {
                pid,
                start_id,
                program,
                rss_bytes: rss_kb.and_then(|kb| kb.checked_mul(1024)),
            })
        }
        #[cfg(windows)]
        {
            let script = format!(
                "$p = Get-CimInstance Win32_Process -Filter 'ProcessId={pid}' -ErrorAction SilentlyContinue; \
                 if ($null -ne $p) {{ Write-Output \"$($p.CreationDate.ToFileTimeUtc())|$($p.WorkingSetSize)|$($p.ExecutablePath)\" }}"
            );
            let out = self
                .run_command(
                    Path::new("powershell"),
                    &["-NoProfile", "-NonInteractive", "-Command", &script],
                    &[],
                    Duration::from_secs(3),
                )
                .ok()?;
            if out.status != 0 {
                return None;
            }
            let line = out.stdout.lines().find(|l| !l.trim().is_empty())?.trim();
            let mut parts = line.splitn(3, '|');
            let start_id = parts.next()?.trim().to_string();
            if start_id.is_empty() {
                return None;
            }
            let rss_bytes = parts.next().and_then(|s| s.trim().parse::<u64>().ok());
            let program = parts.next().unwrap_or("").trim().to_string();
            Some(ProcessIdentity {
                pid,
                start_id,
                program,
                rss_bytes,
            })
        }
    }

    fn terminate_process(&self, pid: u32) -> io::Result<()> {
        #[cfg(unix)]
        {
            let status = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("kill -TERM {pid} exited with {status}")))
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let status = Command::new("taskkill")
                .args(["/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status()?;
            if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("taskkill /PID {pid} exited with {status}")))
            }
        }
    }

    fn kill_process(&self, pid: u32) -> io::Result<()> {
        #[cfg(unix)]
        {
            let status = Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("kill -KILL {pid} exited with {status}")))
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let status = Command::new("taskkill")
                .args(["/F", "/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .status()?;
            if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!("taskkill /F /PID {pid} exited with {status}")))
            }
        }
    }
}

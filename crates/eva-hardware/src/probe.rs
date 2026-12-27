use std::env;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};

use crate::pci::{linux_gpus, DEFAULT_PCI_IDS};
use crate::types::{GpuInfo, OsKind, RegistryRow};

/// Result of running a bounded external command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    /// Exit status code, or `None` when the command was not found, timed out, or
    /// was terminated by a signal.
    pub status: Option<i32>,
    /// Decoded UTF-8 (lossy) stdout captured before exit.
    pub stdout: String,
    /// `true` when the executable did not exist on the system.
    pub not_found: bool,
}

impl CommandOutput {
    pub fn ok(stdout: impl Into<String>) -> Self {
        Self {
            status: Some(0),
            stdout: stdout.into(),
            not_found: false,
        }
    }

    pub fn not_found() -> Self {
        Self {
            status: None,
            stdout: String::new(),
            not_found: true,
        }
    }

    pub fn failed(code: Option<i32>) -> Self {
        Self {
            status: code,
            stdout: String::new(),
            not_found: false,
        }
    }
}

/// Normalise raw architecture names (`AMD64` -> `x86_64`, `aarch64` -> `arm64`).
pub fn normalise_arch(machine: &str) -> String {
    let lower = machine.to_ascii_lowercase();
    match lower.as_str() {
        "amd64" => "x86_64".to_string(),
        "aarch64" => "arm64".to_string(),
        _ => lower,
    }
}

/// Return `true` when the platform is Apple Silicon with unified memory.
pub fn is_unified_memory(os: OsKind, arch: &str) -> bool {
    os == OsKind::Macos && normalise_arch(arch) == "arm64"
}

/// Parse the CPU model name from Linux `/proc/cpuinfo` text.
pub fn parse_proc_cpuinfo(content: &str) -> String {
    for line in content.lines() {
        if line.starts_with("model name") {
            if let Some((_, value)) = line.split_once(':') {
                return value.trim().to_string();
            }
        }
    }
    String::new()
}

/// Parse macOS `sysctl -n iogpu.wired_limit_mb` output into bytes.
/// Returns `None` when the value is missing, non-numeric, or zero.
pub fn parse_sysctl_wired_limit_mb(output: &str) -> Option<u64> {
    let mb: u64 = output.trim().parse().ok()?;
    if mb == 0 {
        return None;
    }
    mb.checked_mul(1024 * 1024)
}

/// Run a command directly (no shell) with stdin and stderr closed, stdout
/// captured with lossy UTF-8 decoding, and a hard timeout.
///
/// A missing command returns [`CommandOutput::not_found`] rather than an error.
pub fn run_command(argv: &[&str], timeout: Duration) -> CommandOutput {
    let Some((program, args)) = argv.split_first() else {
        return CommandOutput::not_found();
    };
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(err) if err.kind() == ErrorKind::NotFound => return CommandOutput::not_found(),
        Err(_) => return CommandOutput::failed(None),
    };

    let stdout_pipe = child.stdout.take();
    let out_handle = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut pipe) = stdout_pipe {
            let _ = pipe.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_handle.join();
                    return CommandOutput::failed(None);
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_handle.join();
                return CommandOutput::failed(None);
            }
        }
    };

    let raw = out_handle.join().unwrap_or_default();
    let stdout = String::from_utf8_lossy(&raw).into_owned();
    CommandOutput {
        status: status.and_then(|s| s.code()),
        stdout,
        not_found: false,
    }
}

/// Host abstraction so all detection logic stays pure and testable.
pub trait SystemProbe {
    fn os(&self) -> OsKind;
    fn arch(&self) -> String;
    /// Return `(total_ram_bytes, available_ram_bytes)`.
    fn ram_bytes(&self) -> Option<(u64, u64)>;
    fn cpu_name(&self) -> String;
    fn cpu_cores(&self) -> usize;
    fn which(&self, name: &str) -> Option<String>;
    fn is_file(&self, path: &Path) -> bool;
    fn env_var(&self, key: &str) -> Option<String>;
    fn run_command(&self, argv: &[&str], timeout: Duration) -> CommandOutput;

    fn linux_drm_root(&self) -> PathBuf {
        PathBuf::from("/sys/class/drm")
    }

    fn pci_id_files(&self) -> Vec<PathBuf> {
        DEFAULT_PCI_IDS.iter().map(PathBuf::from).collect()
    }

    fn linux_gpus(&self) -> Vec<GpuInfo> {
        let root = self.linux_drm_root();
        let files = self.pci_id_files();
        linux_gpus(&root, &files)
    }

    fn registry_rows(&self) -> Vec<RegistryRow> {
        Vec::new()
    }

    fn metal_working_set_bytes(&self) -> Option<u64> {
        None
    }
}

/// Bytes in a whole-number percentage of `total`. `None` for anything that is not 0 to 100.
#[cfg(any(target_os = "macos", test))]
fn share_of(total: u64, percent: &str) -> Option<u64> {
    let percent = percent.trim().parse::<u64>().ok().filter(|p| *p <= 100)?;
    Some(total / 100 * percent)
}

/// Thin host probe backed by the real operating system and `sysinfo`.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealProbe;

impl SystemProbe for RealProbe {
    fn os(&self) -> OsKind {
        #[cfg(target_os = "linux")]
        {
            OsKind::Linux
        }
        #[cfg(target_os = "windows")]
        {
            OsKind::Windows
        }
        #[cfg(target_os = "macos")]
        {
            OsKind::Macos
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        {
            OsKind::Other
        }
    }

    fn arch(&self) -> String {
        normalise_arch(env::consts::ARCH)
    }

    fn ram_bytes(&self) -> Option<(u64, u64)> {
        let sys = System::new_with_specifics(
            RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
        );
        let (total, available) = (sys.total_memory(), sys.available_memory());
        // On a Mac with a loaded model, counting pages reports nothing free although macOS can
        // still hand out memory. Use the share that macOS itself reports.
        #[cfg(target_os = "macos")]
        {
            let out = run_command(&["/usr/sbin/sysctl", "-n", "kern.memorystatus_level"], Duration::from_secs(2));
            if let Some(bytes) = share_of(total, &out.stdout).filter(|_| out.status == Some(0)) {
                return Some((total, bytes));
            }
        }
        Some((total, available))
    }

    fn cpu_name(&self) -> String {
        #[cfg(target_os = "macos")]
        {
            let out = run_command(
                &["/usr/sbin/sysctl", "-n", "machdep.cpu.brand_string"],
                Duration::from_secs(2),
            );
            let trimmed = out.stdout.trim();
            if out.status == Some(0) && !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }

        #[cfg(target_os = "windows")]
        {
            let key = format!(r"HKLM\{}", crate::registry::CPU_KEY);
            let out = run_command(
                &["reg.exe", "query", &key, "/v", "ProcessorNameString"],
                Duration::from_secs(2),
            );
            if out.status == Some(0) {
                let parsed = crate::registry::parse_reg_query_cpu_name(&out.stdout);
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }

        #[cfg(target_os = "linux")]
        {
            if let Ok(bytes) = std::fs::read("/proc/cpuinfo") {
                let text = String::from_utf8_lossy(&bytes);
                let parsed = parse_proc_cpuinfo(&text);
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }

        let sys = System::new_with_specifics(
            RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing()),
        );
        sys.cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .unwrap_or_default()
    }

    fn cpu_cores(&self) -> usize {
        thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or_else(|_| {
                let sys = System::new_with_specifics(
                    RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing()),
                );
                sys.cpus().len()
            })
    }

    fn which(&self, name: &str) -> Option<String> {
        which_in_path(name)
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn env_var(&self, key: &str) -> Option<String> {
        env::var(key).ok()
    }

    fn run_command(&self, argv: &[&str], timeout: Duration) -> CommandOutput {
        run_command(argv, timeout)
    }

    fn registry_rows(&self) -> Vec<RegistryRow> {
        #[cfg(target_os = "windows")]
        {
            let key = format!(r"HKLM\{}", crate::registry::DISPLAY_CLASS);
            let top = run_command(&["reg.exe", "query", &key], Duration::from_secs(3));
            if top.status != Some(0) {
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
                    let sub_out = run_command(&["reg.exe", "query", sub], Duration::from_secs(2));
                    if sub_out.status == Some(0) {
                        combined.push_str(&sub_out.stdout);
                        combined.push('\n');
                    }
                }
            }
            crate::registry::parse_reg_query_display_class(&combined)
        }
        #[cfg(not(target_os = "windows"))]
        {
            Vec::new()
        }
    }

    fn metal_working_set_bytes(&self) -> Option<u64> {
        #[cfg(target_os = "macos")]
        {
            let out = run_command(
                &["/usr/sbin/sysctl", "-n", "iogpu.wired_limit_mb"],
                Duration::from_secs(2),
            );
            if out.status == Some(0) {
                return parse_sysctl_wired_limit_mb(&out.stdout);
            }
            None
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }
}

fn which_in_path(name: &str) -> Option<String> {
    if name.is_empty() {
        return None;
    }
    let path_var = env::var_os("PATH")?;

    #[cfg(windows)]
    let extensions: Vec<String> = {
        let pathext = env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_string());
        let mut exts = vec![String::new()];
        for ext in pathext.split(';') {
            let trimmed = ext.trim();
            if !trimmed.is_empty() {
                exts.push(trimmed.to_string());
            }
        }
        exts
    };
    #[cfg(not(windows))]
    let extensions = [String::new()];

    for dir in env::split_paths(&path_var) {
        for ext in &extensions {
            let candidate = dir.join(format!("{name}{ext}"));
            if is_executable(&candidate) {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_memory_follows_the_share_macos_reports() {
        assert_eq!(share_of(48 << 30, "21\n"), Some((48u64 << 30) / 100 * 21));
        assert_eq!(share_of(100, "0"), Some(0));
        for odd in ["", "-1", "101", "a lot"] {
            assert_eq!(share_of(100, odd), None, "{odd}");
        }
        #[cfg(target_os = "macos")]
        {
            let (total, free) = RealProbe.ram_bytes().unwrap();
            assert!(total > 0 && free <= total);
        }
    }
}

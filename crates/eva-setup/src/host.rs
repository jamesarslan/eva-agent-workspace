//! Host abstraction for filesystem, permissions, commands, randomness, endpoints, and doctor.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

/// Operating system family that drives path, permission, and start-up unit rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
}

impl Platform {
    /// Detect the platform this binary was compiled for.
    pub fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Platform::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Platform::Windows
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            Platform::Linux
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Platform::Linux => "linux",
            Platform::MacOs => "macos",
            Platform::Windows => "windows",
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Captured result of running a host command (such as `systemctl` or `launchctl`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandOutput {
    pub success: bool,
    pub status_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn ok() -> Self {
        Self {
            success: true,
            status_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}

/// Everything first-time setup needs from the machine, behind a trait so tests use fakes.
pub trait SetupHost {
    fn platform(&self) -> Platform;
    fn home_dir(&self) -> PathBuf;
    fn exists(&self, path: &Path) -> bool;
    fn is_dir(&self, path: &Path) -> bool;
    fn read_to_string(&self, path: &Path) -> io::Result<String>;
    fn create_dir_all(&self, path: &Path, owner_only: bool) -> io::Result<()>;
    fn write_file(&self, path: &Path, content: &str, owner_only: bool) -> io::Result<()>;
    fn remove_file(&self, path: &Path) -> io::Result<()>;
    fn remove_dir_all(&self, path: &Path) -> io::Result<()>;
    /// Unix permission bits (`mode & 0o777`), or `None` on platforms without POSIX modes (Windows).
    fn path_mode(&self, path: &Path) -> io::Result<Option<u32>>;
    fn set_mode(&self, path: &Path, mode: u32) -> io::Result<()>;
    fn run_command(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput>;
    fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String>;
    fn is_port_free(&self, host: &str, port: u16) -> bool;
    fn scan_endpoints(&self) -> eva_endpoints::ScanResult;
    fn run_doctor(&self) -> Result<Vec<eva_doctor::Row>, eva_doctor::DoctorError>;
}

/// Production [`SetupHost`] backed by the real local operating system.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealHost;

impl RealHost {
    pub fn new() -> Self {
        Self
    }
}

impl SetupHost for RealHost {
    fn platform(&self) -> Platform {
        Platform::current()
    }

    fn home_dir(&self) -> PathBuf {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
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
        if owner_only {
            self.set_mode(path, 0o700)?;
        }
        Ok(())
    }

    fn write_file(&self, path: &Path, content: &str, owner_only: bool) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            if owner_only {
                opts.mode(0o600);
            }
            let mut file = opts.open(path)?;
            file.write_all(content.as_bytes())?;
            file.flush()?;
            if owner_only {
                fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = owner_only;
            let mut file = fs::File::create(path)?;
            file.write_all(content.as_bytes())?;
            file.flush()
        }
    }

    fn remove_file(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }

    fn remove_dir_all(&self, path: &Path) -> io::Result<()> {
        fs::remove_dir_all(path)
    }

    fn path_mode(&self, path: &Path) -> io::Result<Option<u32>> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = fs::metadata(path)?;
            Ok(Some(meta.permissions().mode() & 0o777))
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            Ok(None)
        }
    }

    fn set_mode(&self, path: &Path, mode: u32) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(mode))
        }
        #[cfg(not(unix))]
        {
            let _ = (path, mode);
            Ok(())
        }
    }

    fn run_command(&self, program: &str, args: &[&str]) -> io::Result<CommandOutput> {
        let out = Command::new(program).args(args).output()?;
        Ok(CommandOutput {
            success: out.status.success(),
            status_code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String> {
        getrandom::getrandom(buf).map_err(|e| format!("OS random source failed: {e}"))
    }

    fn is_port_free(&self, host: &str, port: u16) -> bool {
        std::net::TcpListener::bind((host, port)).is_ok()
    }

    fn scan_endpoints(&self) -> eva_endpoints::ScanResult {
        eva_endpoints::scan(None)
    }

    fn run_doctor(&self) -> Result<Vec<eva_doctor::Row>, eva_doctor::DoctorError> {
        eva_doctor::run_local(None, false)
    }
}

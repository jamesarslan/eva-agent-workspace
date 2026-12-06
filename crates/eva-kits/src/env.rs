use std::env;
use std::path::{Path, PathBuf};

use crate::paths::is_local_path;

/// Machine environment abstraction so tests never touch a real install.
pub trait HostEnv {
    /// Platform name matching Python's `sys.platform`: `"darwin"`, `"linux"`, `"win32"`, etc.
    fn platform(&self) -> &str;

    /// True on Windows (`platform() == "win32"`).
    fn is_windows(&self) -> bool {
        self.platform() == "win32"
    }

    /// Look up an environment variable.
    fn env_var(&self, name: &str) -> Option<String>;

    /// Current user's home directory, for expanding `~/`.
    fn home_dir(&self) -> Option<PathBuf>;

    /// True when `path` refers to a regular file on this computer.
    fn is_file(&self, path: &str) -> bool;

    /// True when `program` is found on `PATH`.
    fn which(&self, program: &str) -> bool;
}

/// Production host environment backed by `std::env` and `std::fs`.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealEnv;

impl HostEnv for RealEnv {
    fn platform(&self) -> &str {
        #[cfg(target_os = "macos")]
        {
            "darwin"
        }
        #[cfg(target_os = "windows")]
        {
            "win32"
        }
        #[cfg(target_os = "linux")]
        {
            "linux"
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            env::consts::OS
        }
    }

    fn env_var(&self, name: &str) -> Option<String> {
        env::var(name).ok()
    }

    fn home_dir(&self) -> Option<PathBuf> {
        env::var_os("HOME")
            .or_else(|| env::var_os("USERPROFILE"))
            .map(PathBuf::from)
    }

    fn is_file(&self, path: &str) -> bool {
        Path::new(path).is_file()
    }

    fn which(&self, program: &str) -> bool {
        let Some(path_var) = env::var_os("PATH") else {
            return false;
        };
        for dir in env::split_paths(&path_var) {
            let candidate = dir.join(program);
            if is_executable(&candidate) {
                return true;
            }
            #[cfg(windows)]
            {
                let pathext = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
                for ext in pathext.split(';') {
                    if ext.is_empty() {
                        continue;
                    }
                    let with_ext = dir.join(format!("{program}{ext}"));
                    if is_executable(&with_ext) {
                        return true;
                    }
                }
            }
        }
        false
    }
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

/// Expand `~/` or `%LOCALAPPDATA%\`/`%APPDATA%\`/`%USERPROFILE%\` without invoking a shell.
/// Returns `None` if the path is invalid or the referenced variable is unset or unsafe.
pub fn local_path(value: &str, env: &dyn HostEnv) -> Option<String> {
    if !is_local_path(value) {
        return None;
    }
    if let Some(rest) = value.strip_prefix("~/") {
        let home = env.home_dir()?;
        let base = home.to_string_lossy();
        let trimmed = base.trim_end_matches(['/', '\\']);
        return Some(format!("{trimmed}/{rest}"));
    }
    if let Some(after_pct) = value.strip_prefix('%') {
        if let Some(end) = after_pct.find("%\\") {
            let var = &after_pct[..end];
            if !var.is_empty() && var.bytes().all(|b| b.is_ascii_uppercase()) {
                let base = env.env_var(var)?;
                if base.is_empty()
                    || base
                        .bytes()
                        .any(|b| matches!(b, b'\0' | b'\r' | b'\n' | b'%' | b'"'))
                {
                    return None;
                }
                let trimmed = base.trim_end_matches('\\');
                // `after_pct[end + 1..]` begins with `\`.
                return Some(format!("{trimmed}{}", &after_pct[end + 1..]));
            }
        }
    }
    Some(value.to_string())
}

//! Single seam for resolving external programs (browsers, openers, clipboard tools, service tools).
//!
//! Tests set `EVA_NO_FIXED_PATHS=1` (or pass `--no-fixed-program-paths`) so fixed-place OS paths
//! such as `/Applications/Google Chrome.app/...` are never resolved outside the test's `PATH`.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Environment variable that disables fixed-place external program lookups.
pub(crate) const NO_FIXED_PATHS_ENV: &str = "EVA_NO_FIXED_PATHS";

static FIXED_PATHS_DISABLED: AtomicBool = AtomicBool::new(false);

/// Disable fixed-place external program lookups for the remainder of this process.
pub(crate) fn disable_fixed_paths() {
    FIXED_PATHS_DISABLED.store(true, Ordering::SeqCst);
}

/// Returns `true` when fixed-place external program lookups are turned off.
pub(crate) fn fixed_paths_disabled() -> bool {
    if FIXED_PATHS_DISABLED.load(Ordering::SeqCst) {
        return true;
    }
    match env::var(NO_FIXED_PATHS_ENV) {
        Ok(val) => matches!(
            val.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => false,
    }
}

/// Trait seam for finding external programs so unit tests can inject fakes.
pub(crate) trait ProgramLookup {
    fn find_program(&self, program: &str) -> Option<PathBuf>;
}

/// Default lookup over `PATH`, optionally allowing fixed-place paths (paths with separators).
pub(crate) struct SystemProgramLookup {
    allow_fixed_paths: bool,
}

impl SystemProgramLookup {
    pub(crate) fn from_env() -> Self {
        Self {
            allow_fixed_paths: !fixed_paths_disabled(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_fixed_paths(allow_fixed_paths: bool) -> Self {
        Self { allow_fixed_paths }
    }
}

impl ProgramLookup for SystemProgramLookup {
    fn find_program(&self, program: &str) -> Option<PathBuf> {
        let direct = Path::new(program);
        if direct.components().count() > 1 {
            if !self.allow_fixed_paths {
                return None;
            }
            return if direct.is_file() {
                Some(direct.to_path_buf())
            } else {
                None
            };
        }

        let path_var = env::var_os("PATH")?;
        for dir in env::split_paths(&path_var) {
            if let Some(found) = find_in_dir(&dir, program) {
                return Some(found);
            }
        }
        None
    }
}

/// Finds the program of a vendor in which a person may be signed in.
///
/// Unit tests (`cfg!(test)`) never touch the host `PATH`; they inject a fake lookup instead.
/// When `EVA_NO_FIXED_PATHS=1` is set (integration/demo tests on Unix and Windows), only `PATH`
/// entries before the first standard system directory that live inside `std::env::temp_dir()` are
/// searched, so tests never inspect real vendor programs while temp-dir test fakes still work.
pub(crate) fn find_agent(program: &str) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    if !fixed_paths_disabled() {
        return find_program(program);
    }
    let path_var = env::var_os("PATH")?;
    find_isolated_program_in_path(program, &path_var, false)
}

/// Resolve an external program through the shared lookup seam.
pub(crate) fn find_program(program: &str) -> Option<PathBuf> {
    SystemProgramLookup::from_env().find_program(program)
}

#[cfg(feature = "full")]
/// Resolve a clipboard program.
///
/// When `EVA_NO_FIXED_PATHS=1` is set (tests), only search `PATH` entries that
/// appear before the first standard system directory and live inside
/// `std::env::temp_dir()`. This prevents a test that forgets a clipboard
/// stand-in from falling through to the host's real clipboard binary.
pub(crate) fn find_clipboard_program(program: &str) -> Option<PathBuf> {
    if !fixed_paths_disabled() {
        return find_program(program);
    }
    let path_var = env::var_os("PATH")?;
    find_isolated_program_in_path(program, &path_var, false)
}

fn find_isolated_program_in_path(
    program: &str,
    path_var: &OsStr,
    allow_fixed_paths: bool,
) -> Option<PathBuf> {
    let direct = Path::new(program);
    if direct.components().count() > 1 {
        if !allow_fixed_paths {
            return None;
        }
        return if direct.is_file() {
            Some(direct.to_path_buf())
        } else {
            None
        };
    }

    if allow_fixed_paths {
        for dir in env::split_paths(path_var) {
            if let Some(found) = find_in_dir(&dir, program) {
                return Some(found);
            }
        }
        return None;
    }

    let temp_dir = env::temp_dir();
    let temp_dir_canon = fs::canonicalize(&temp_dir).ok();
    for dir in env::split_paths(path_var) {
        if is_standard_system_dir(&dir) {
            break;
        }
        if !is_inside_temp_dir(&dir, &temp_dir, temp_dir_canon.as_deref()) {
            continue;
        }
        if let Some(found) = find_in_dir(&dir, program) {
            return Some(found);
        }
    }
    None
}

fn find_in_dir(dir: &Path, program: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if Path::new(program).extension().is_none() {
            for ext in ["exe", "com", "cmd", "bat"] {
                let with_ext = dir.join(format!("{program}.{ext}"));
                if with_ext.is_file() {
                    return Some(with_ext);
                }
            }
        }
    }
    let candidate = dir.join(program);
    if candidate.is_file() {
        return Some(candidate);
    }
    None
}

fn is_inside_temp_dir(dir: &Path, temp_dir: &Path, temp_dir_canon: Option<&Path>) -> bool {
    if dir.starts_with(temp_dir) {
        return true;
    }
    if let Some(canon_temp) = temp_dir_canon {
        if dir.starts_with(canon_temp) {
            return true;
        }
        if let Ok(canon_dir) = fs::canonicalize(dir) {
            if canon_dir.starts_with(canon_temp) {
                return true;
            }
        }
    }
    false
}

#[cfg(unix)]
fn is_standard_system_dir(dir: &Path) -> bool {
    const SYSTEM_DIRS: &[&str] = &[
        "/bin",
        "/usr/bin",
        "/usr/local/bin",
        "/sbin",
        "/usr/sbin",
        "/usr/local/sbin",
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/opt/local/bin",
        "/run/current-system/sw/bin",
        "/snap/bin",
    ];
    if SYSTEM_DIRS.iter().any(|sys| dir == Path::new(sys)) {
        return true;
    }
    dir == Path::new("/nix") || dir.starts_with("/nix/")
}

#[cfg(windows)]
fn is_standard_system_dir(dir: &Path) -> bool {
    let dir_lower = dir.to_string_lossy().to_ascii_lowercase();
    for var in ["SystemRoot", "WINDIR"] {
        if let Ok(root) = env::var(var) {
            let root_lower = root.to_ascii_lowercase();
            if !root_lower.is_empty() && dir_lower.starts_with(&root_lower) {
                return true;
            }
        }
    }
    dir_lower.starts_with(r"c:\windows")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn fixed_paths_are_rejected_when_disabled() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "eva-prog-lookup-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let fake_bin = dir.join("fake-browser");
        fs::write(&fake_bin, "#!/bin/sh\n").unwrap();

        let allowed = SystemProgramLookup::with_fixed_paths(true);
        assert_eq!(
            allowed.find_program(&fake_bin.to_string_lossy()),
            Some(fake_bin.clone())
        );

        let blocked = SystemProgramLookup::with_fixed_paths(false);
        assert_eq!(blocked.find_program(&fake_bin.to_string_lossy()), None);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn isolated_lookup_stops_at_system_dir_and_allows_temp_dir_fakes() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = env::temp_dir().join(format!(
            "eva-clip-lookup-{}-{nanos}",
            std::process::id()
        ));
        let before_dir = root.join("before");
        let after_dir = root.join("after");
        fs::create_dir_all(&before_dir).unwrap();
        fs::create_dir_all(&after_dir).unwrap();

        let tool = "eva-test-clipboard";
        let after_bin = after_dir.join(tool);
        fs::write(&after_bin, "#!/bin/sh\n").unwrap();

        #[cfg(unix)]
        let sys_dir = PathBuf::from("/usr/bin");
        #[cfg(windows)]
        let sys_dir = PathBuf::from(r"C:\Windows\System32");

        let path_after_sys = env::join_paths([&before_dir, &sys_dir, &after_dir]).unwrap();
        assert_eq!(
            find_isolated_program_in_path(tool, &path_after_sys, false),
            None,
            "must not search past system directory when fixed paths are disabled"
        );
        assert_eq!(
            find_isolated_program_in_path(tool, &path_after_sys, true),
            Some(after_bin.clone()),
            "normal mode keeps scanning PATH"
        );

        let before_bin = before_dir.join(tool);
        fs::write(&before_bin, "#!/bin/sh\n").unwrap();
        assert_eq!(
            find_isolated_program_in_path(tool, &path_after_sys, false),
            Some(before_bin.clone()),
            "test stand-in inside temp_dir before system dir must be found"
        );

        // Fixed paths and directories outside temp_dir are rejected when isolated.
        assert_eq!(
            find_isolated_program_in_path(&before_bin.to_string_lossy(), &path_after_sys, false),
            None,
            "direct paths must be rejected when fixed paths are disabled"
        );
        assert_eq!(find_agent(tool), None, "unit tests never find host vendor programs");

        let _ = fs::remove_dir_all(&root);
    }
}

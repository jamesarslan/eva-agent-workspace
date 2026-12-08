//! OS-level sandboxing for coding harness commands (`bwrap` on Linux, `sandbox-exec` Seatbelt on macOS).
//!
//! When a project enables `sandbox_enabled`, Eva wraps the harness subprocess before launch so it
//! can write only inside the project directory and private temporary space, while hiding sensitive
//! home folders (`~/.ssh`, `~/.aws`, `~/.gnupg`) and keeping vendor sign-in directories read-only.
//! Always fails closed when the OS backend is unavailable — never silently runs unsandboxed.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

/// Exact refusal returned on native Windows where neither Bubblewrap nor Seatbelt exists.
pub const WINDOWS_UNAVAILABLE_REASON: &str =
    "OS sandbox is not available on native Windows; use WSL2 or Linux";

/// Default Bubblewrap binary path on Linux.
pub const LINUX_BWRAP_PATH: &str = "/usr/bin/bwrap";

/// Default Seatbelt launcher path on macOS.
pub const MACOS_SANDBOX_EXEC_PATH: &str = "/usr/bin/sandbox-exec";

/// Sensitive home subdirectories hidden inside the sandbox when present.
const HIDDEN_HOME_DIRS: [&str; 3] = [".ssh", ".aws", ".gnupg"];

/// Operating-system sandbox backend detected on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxBackend {
    Bubblewrap,
    Seatbelt,
    Unavailable,
}

impl SandboxBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bubblewrap => "bubblewrap",
            Self::Seatbelt => "seatbelt",
            Self::Unavailable => "unavailable",
        }
    }
}

/// Live OS sandbox capability status for this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxStatus {
    pub available: bool,
    pub backend: SandboxBackend,
    pub reason: String,
}

/// Detect the OS sandbox backend available on this machine.
pub fn detect_sandbox_backend() -> SandboxStatus {
    let bwrap = resolve_linux_bwrap(|p| p.is_file());
    let seatbelt = Path::new(MACOS_SANDBOX_EXEC_PATH).is_file();
    detect_sandbox_backend_for(std::env::consts::OS, bwrap.is_some(), seatbelt)
}

/// Pure OS-detection helper used by [`detect_sandbox_backend`] and cross-platform unit tests.
pub fn detect_sandbox_backend_for(
    os: &str,
    bwrap_available: bool,
    seatbelt_available: bool,
) -> SandboxStatus {
    match os {
        "linux" => {
            if bwrap_available {
                SandboxStatus {
                    available: true,
                    backend: SandboxBackend::Bubblewrap,
                    reason: "Linux Bubblewrap (bwrap) is available.".to_string(),
                }
            } else {
                SandboxStatus {
                    available: false,
                    backend: SandboxBackend::Unavailable,
                    reason: "Bubblewrap (/usr/bin/bwrap) is not installed on this Linux computer. Install bubblewrap or turn off the project sandbox.".to_string(),
                }
            }
        }
        "macos" => {
            if seatbelt_available {
                SandboxStatus {
                    available: true,
                    backend: SandboxBackend::Seatbelt,
                    reason: "macOS Seatbelt (sandbox-exec) is available.".to_string(),
                }
            } else {
                SandboxStatus {
                    available: false,
                    backend: SandboxBackend::Unavailable,
                    reason: "macOS sandbox-exec (/usr/bin/sandbox-exec) is not available on this computer.".to_string(),
                }
            }
        }
        "windows" => SandboxStatus {
            available: false,
            backend: SandboxBackend::Unavailable,
            reason: WINDOWS_UNAVAILABLE_REASON.to_string(),
        },
        other => SandboxStatus {
            available: false,
            backend: SandboxBackend::Unavailable,
            reason: format!("OS sandbox is not supported on platform '{other}'."),
        },
    }
}

/// Wrap `cmd` in the platform's OS sandbox so the child can write only inside `project_dir` and
/// private temporary space.
///
/// Fails closed with a plain-English error if the platform has no supported sandbox backend or if
/// the backend binary is missing. Call this BEFORE attaching `stdin`/`stdout`/`stderr` handles
/// because `std::process::Command` does not expose configured stdio pipes for copying.
pub fn wrap_command_in_sandbox(
    cmd: &mut Command,
    project_dir: &Path,
    harness: &str,
) -> Result<(), String> {
    let home = crate::default_home_dir();
    let bwrap_path = resolve_linux_bwrap(|p| p.is_file());
    let seatbelt_path = Path::new(MACOS_SANDBOX_EXEC_PATH)
        .is_file()
        .then(|| PathBuf::from(MACOS_SANDBOX_EXEC_PATH));
    wrap_command_in_sandbox_for(
        cmd,
        std::env::consts::OS,
        project_dir,
        harness,
        home.as_deref(),
        bwrap_path.as_deref(),
        seatbelt_path.as_deref(),
        &|p| p.exists(),
    )
}

/// Non-secret runtime subdirectories that a harness needs writable even while its config and
/// vendor credentials stay mounted read-only (AGENTS.md rule 3).
fn harness_writable_runtime_dirs(home: &Path, harness: &str) -> Vec<PathBuf> {
    match harness.trim().to_ascii_lowercase().as_str() {
        "omp" => vec![
            home.join(".omp").join("run"),
            home.join(".omp").join("logs"),
            home.join(".omp").join("debug"),
            home.join(".omp").join("cache"),
            home.join(".omp").join("agent").join("sessions"),
            home.join(".omp").join("agent").join("tmp"),
            home.join(".omp").join("agent").join("blobs"),
            home.join(".omp").join("agent").join("attachments"),
            home.join(".omp").join("agent").join("cache"),
            home.join(".omp").join("agent").join("terminal-sessions"),
        ],
        "freehand" => vec![
            home.join(".freehand").join("sessions"),
            home.join(".freehand").join("trace"),
            home.join(".freehand").join("snapshots"),
        ],
        "claude" => vec![
            home.join(".claude").join("projects"),
            home.join(".claude").join("todos"),
            home.join(".claude").join("debug"),
        ],
        "codex" => vec![
            home.join(".codex").join("sessions"),
            home.join(".codex").join("tmp"),
        ],
        _ => Vec::new(),
    }
}

fn resolve_linux_bwrap(is_file: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let default = PathBuf::from(LINUX_BWRAP_PATH);
    if is_file(&default) {
        return Some(default);
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("bwrap");
            if is_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn validate_project_dir(project_dir: &Path, home: Option<&Path>) -> Result<(), String> {
    if project_dir.as_os_str().is_empty() {
        return Err("Project folder is empty; refusing to launch sandboxed command.".to_string());
    }
    if let Some(home) = home {
        for hidden in HIDDEN_HOME_DIRS {
            let blocked = home.join(hidden);
            if project_dir == blocked || project_dir.starts_with(&blocked) {
                return Err(format!(
                    "Refusing to sandbox sensitive folder '{}'.",
                    project_dir.display()
                ));
            }
        }
    }
    Ok(())
}

/// Pure sandbox argv builder used by [`wrap_command_in_sandbox`] and cross-platform unit tests.
#[allow(clippy::too_many_arguments)]
pub fn build_sandbox_argv(
    os: &str,
    program: &OsStr,
    args: &[OsString],
    project_dir: &Path,
    harness: &str,
    home: Option<&Path>,
    bwrap_bin: Option<&Path>,
    seatbelt_bin: Option<&Path>,
    path_exists: &dyn Fn(&Path) -> bool,
) -> Result<(OsString, Vec<OsString>), String> {
    validate_project_dir(project_dir, home)?;

    match os {
        "linux" => {
            let Some(bwrap) = bwrap_bin else {
                return Err(
                    "Bubblewrap (/usr/bin/bwrap) is not installed; refusing to run unsandboxed."
                        .to_string(),
                );
            };
            let mut out: Vec<OsString> = Vec::new();
            let push_pair = |v: &mut Vec<OsString>, flag: &str, val: &OsStr| {
                v.push(OsString::from(flag));
                v.push(val.to_os_string());
            };

            // Root filesystem read-only, plus clean /dev, /proc, private /tmp.
            out.push(OsString::from("--ro-bind"));
            out.push(OsString::from("/"));
            out.push(OsString::from("/"));

            push_pair(&mut out, "--dev", OsStr::new("/dev"));
            push_pair(&mut out, "--proc", OsStr::new("/proc"));
            push_pair(&mut out, "--tmpfs", OsStr::new("/tmp"));

            // Hide sensitive credential directories by mounting empty tmpfs over them when present.
            if let Some(home) = home {
                for name in HIDDEN_HOME_DIRS {
                    let hidden = home.join(name);
                    if path_exists(&hidden) {
                        push_pair(&mut out, "--tmpfs", hidden.as_os_str());
                    }
                }
                // Bind only non-secret harness runtime subdirs (e.g. session history), leaving
                // vendor credentials and config files read-only via `--ro-bind / /`.
                for runtime_dir in harness_writable_runtime_dirs(home, harness) {
                    if path_exists(&runtime_dir) {
                        out.push(OsString::from("--bind"));
                        out.push(runtime_dir.as_os_str().to_os_string());
                        out.push(runtime_dir.as_os_str().to_os_string());
                    }
                }
            }

            // Project workspace writable, and start inside it.
            out.push(OsString::from("--bind"));
            out.push(project_dir.as_os_str().to_os_string());
            out.push(project_dir.as_os_str().to_os_string());

            push_pair(&mut out, "--chdir", project_dir.as_os_str());
            out.push(OsString::from("--unshare-pid"));
            out.push(OsString::from("--die-with-parent"));
            out.push(OsString::from("--"));
            out.push(program.to_os_string());
            out.extend(args.iter().cloned());

            Ok((bwrap.as_os_str().to_os_string(), out))
        }
        "macos" => {
            let Some(seatbelt) = seatbelt_bin else {
                return Err(
                    "macOS sandbox-exec (/usr/bin/sandbox-exec) is not available; refusing to run unsandboxed."
                        .to_string(),
                );
            };
            let profile = build_seatbelt_profile(project_dir, harness, home, path_exists);
            let mut out: Vec<OsString> = Vec::with_capacity(args.len() + 3);
            out.push(OsString::from("-p"));
            out.push(OsString::from(profile));
            out.push(program.to_os_string());
            out.extend(args.iter().cloned());
            Ok((seatbelt.as_os_str().to_os_string(), out))
        }
        "windows" => Err(WINDOWS_UNAVAILABLE_REASON.to_string()),
        other => Err(format!(
            "OS sandbox is not supported on platform '{other}'; refusing to run unsandboxed."
        )),
    }
}

/// Escape a path string for inclusion inside an Apple Seatbelt (SBPL) double-quoted literal.
fn escape_sbpl(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' => {}
            other => out.push(other),
        }
    }
    out
}

/// Build an Apple Seatbelt (SBPL) profile allowing writes only to `project_dir`, private temp,
/// and existing non-secret harness runtime subdirs while denying reads of SSH/AWS/GPG folders.
pub fn build_seatbelt_profile(
    project_dir: &Path,
    harness: &str,
    home: Option<&Path>,
    path_exists: &dyn Fn(&Path) -> bool,
) -> String {
    let mut profile = String::from(
        "(version 1)\n\
         (allow default)\n\
         (deny file-write*)\n\
         (allow file-write*\n",
    );
    profile.push_str(&format!("  (subpath \"{}\")\n", escape_sbpl(project_dir)));
    profile.push_str("  (subpath \"/tmp\")\n");
    profile.push_str("  (subpath \"/private/tmp\")\n");
    profile.push_str("  (subpath \"/var/folders\")\n");
    profile.push_str("  (subpath \"/private/var/folders\")\n");
    profile.push_str("  (literal \"/dev/null\")\n");
    profile.push_str("  (literal \"/dev/tty\")\n");
    if let Some(home) = home {
        for runtime_dir in harness_writable_runtime_dirs(home, harness) {
            if path_exists(&runtime_dir) {
                profile.push_str(&format!("  (subpath \"{}\")\n", escape_sbpl(&runtime_dir)));
            }
        }
    }
    profile.push_str(")\n");

    if let Some(home) = home {
        let mut hidden_clauses = Vec::new();
        for name in HIDDEN_HOME_DIRS {
            let hidden = home.join(name);
            if path_exists(&hidden) {
                hidden_clauses.push(format!("  (subpath \"{}\")\n", escape_sbpl(&hidden)));
            }
        }
        if !hidden_clauses.is_empty() {
            profile.push_str("(deny file-read*\n");
            for clause in hidden_clauses {
                profile.push_str(&clause);
            }
            profile.push_str(")\n");
        }
    }
    profile
}

/// Testable core of [`wrap_command_in_sandbox`].
#[allow(clippy::too_many_arguments)]
pub fn wrap_command_in_sandbox_for(
    cmd: &mut Command,
    os: &str,
    project_dir: &Path,
    harness: &str,
    home: Option<&Path>,
    bwrap_bin: Option<&Path>,
    seatbelt_bin: Option<&Path>,
    path_exists: &dyn Fn(&Path) -> bool,
) -> Result<(), String> {
    let orig_program = cmd.get_program().to_os_string();
    let orig_args: Vec<OsString> = cmd.get_args().map(OsStr::to_os_string).collect();
    let (wrapper_program, wrapper_args) = build_sandbox_argv(
        os,
        &orig_program,
        &orig_args,
        project_dir,
        harness,
        home,
        bwrap_bin,
        seatbelt_bin,
        path_exists,
    )?;

    let mut wrapped = Command::new(wrapper_program);
    wrapped.args(wrapper_args);
    if let Some(dir) = cmd.get_current_dir() {
        wrapped.current_dir(dir);
    }
    for (k, v) in cmd.get_envs() {
        match v {
            Some(val) => {
                wrapped.env(k, val);
            }
            None => {
                wrapped.env_remove(k);
            }
        }
    }
    *cmd = wrapped;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn arg_strings(cmd: &Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn detect_backend_across_platforms() {
        let linux_ok = detect_sandbox_backend_for("linux", true, false);
        assert!(linux_ok.available);
        assert_eq!(linux_ok.backend, SandboxBackend::Bubblewrap);

        let linux_missing = detect_sandbox_backend_for("linux", false, false);
        assert!(!linux_missing.available);
        assert_eq!(linux_missing.backend, SandboxBackend::Unavailable);
        assert!(linux_missing.reason.contains("bwrap"));

        let mac_ok = detect_sandbox_backend_for("macos", false, true);
        assert!(mac_ok.available);
        assert_eq!(mac_ok.backend, SandboxBackend::Seatbelt);

        let mac_missing = detect_sandbox_backend_for("macos", false, false);
        assert!(!mac_missing.available);
        assert_eq!(mac_missing.backend, SandboxBackend::Unavailable);

        let win = detect_sandbox_backend_for("windows", false, false);
        assert!(!win.available);
        assert_eq!(win.backend, SandboxBackend::Unavailable);
        assert_eq!(win.reason, WINDOWS_UNAVAILABLE_REASON);
    }

    #[test]
    fn linux_bwrap_wraps_command_hides_secrets_and_binds_project_and_runtime() {
        let home = PathBuf::from("/home/user");
        let project = PathBuf::from("/home/user/demo-repo");
        let existing: HashSet<PathBuf> = [
            home.join(".ssh"),
            home.join(".aws"),
            home.join(".omp").join("run"),
            home.join(".omp").join("logs"),
            home.join(".omp").join("agent").join("sessions"),
        ]
        .into_iter()
        .collect();

        let mut cmd = Command::new("omp");
        cmd.args(["--mode", "rpc-ui", "--approval-mode", "always-ask"])
            .current_dir(&project)
            .env("EVA_WORK_LEVEL", "balanced");

        wrap_command_in_sandbox_for(
            &mut cmd,
            "linux",
            &project,
            "omp",
            Some(&home),
            Some(Path::new(LINUX_BWRAP_PATH)),
            None,
            &|p| existing.contains(p),
        )
        .expect("bwrap wrap should succeed");

        assert_eq!(cmd.get_program().to_string_lossy(), LINUX_BWRAP_PATH);
        let args = arg_strings(&cmd);
        assert_eq!(&args[0..3], &["--ro-bind", "/", "/"]);
        assert!(args.windows(2).any(|w| w == ["--dev", "/dev"]));
        assert!(args.windows(2).any(|w| w == ["--proc", "/proc"]));
        assert!(args.windows(2).any(|w| w == ["--tmpfs", "/tmp"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--tmpfs", home.join(".ssh").to_string_lossy().as_ref()]));
        assert!(args
            .windows(2)
            .any(|w| w == ["--tmpfs", home.join(".aws").to_string_lossy().as_ref()]));
        // .gnupg did not exist in fixture so it is not mounted.
        assert!(!args
            .iter()
            .any(|a| a.contains(".gnupg")));
        // Non-secret runtime dirs bound writable, while ~/.omp/agent/config.yml & credentials stay read-only.
        for runtime in [
            home.join(".omp").join("run"),
            home.join(".omp").join("logs"),
            home.join(".omp").join("agent").join("sessions"),
        ] {
            let runtime_s = runtime.to_string_lossy().into_owned();
            assert!(args
                .windows(3)
                .any(|w| w == ["--bind", runtime_s.as_str(), runtime_s.as_str()]));
        }
        // Project dir bound writable.
        let proj_s = project.to_string_lossy().into_owned();
        assert!(args
            .windows(3)
            .any(|w| w == ["--bind", proj_s.as_str(), proj_s.as_str()]));
        assert!(args.contains(&"--unshare-pid".to_string()));
        assert!(args.contains(&"--die-with-parent".to_string()));
        let sep = args.iter().position(|a| a == "--").expect("separator --");
        assert_eq!(
            &args[sep + 1..],
            &["omp", "--mode", "rpc-ui", "--approval-mode", "always-ask"]
        );
        // Preserves current_dir and env vars.
        assert_eq!(cmd.get_current_dir(), Some(project.as_path()));
        assert!(cmd
            .get_envs()
            .any(|(k, v)| k == "EVA_WORK_LEVEL" && v == Some(OsStr::new("balanced"))));
    }

    #[test]
    fn linux_fails_closed_when_bwrap_missing() {
        let mut cmd = Command::new("omp");
        let err = wrap_command_in_sandbox_for(
            &mut cmd,
            "linux",
            Path::new("/home/user/demo-repo"),
            "omp",
            Some(Path::new("/home/user")),
            None,
            None,
            &|_| false,
        )
        .unwrap_err();
        assert!(err.contains("bwrap"), "{err}");
        assert!(err.contains("refusing"), "{err}");
        // Original command left untouched on error.
        assert_eq!(cmd.get_program().to_string_lossy(), "omp");
    }

    #[test]
    fn macos_seatbelt_generates_tight_profile_and_fails_closed_when_missing() {
        let home = PathBuf::from("/Users/user");
        let project = PathBuf::from("/Users/user/demo-repo");
        let existing: HashSet<PathBuf> = [
            home.join(".ssh"),
            home.join(".gnupg"),
            home.join(".freehand").join("sessions"),
        ]
        .into_iter()
        .collect();

        let mut cmd = Command::new("freehand");
        cmd.arg("acp");
        wrap_command_in_sandbox_for(
            &mut cmd,
            "macos",
            &project,
            "freehand",
            Some(&home),
            None,
            Some(Path::new(MACOS_SANDBOX_EXEC_PATH)),
            &|p| existing.contains(p),
        )
        .expect("seatbelt wrap should succeed");

        assert_eq!(cmd.get_program().to_string_lossy(), MACOS_SANDBOX_EXEC_PATH);
        let args = arg_strings(&cmd);
        assert_eq!(args[0], "-p");
        let profile = &args[1];
        assert!(profile.contains("(deny file-write*)"), "{profile}");
        assert!(profile.contains(&escape_sbpl(&project)), "{profile}");
        assert!(profile.contains("(subpath \"/private/tmp\")"), "{profile}");
        assert!(profile.contains("(deny file-read*"), "{profile}");
        assert!(profile.contains(".ssh"), "{profile}");
        assert!(profile.contains(".gnupg"), "{profile}");
        assert!(profile.contains("sessions"), "{profile}");
        assert_eq!(&args[2..], &["freehand", "acp"]);

        let mut cmd2 = Command::new("freehand");
        let err = wrap_command_in_sandbox_for(
            &mut cmd2,
            "macos",
            &project,
            "freehand",
            Some(&home),
            None,
            None,
            &|_| false,
        )
        .unwrap_err();
        assert!(err.contains("sandbox-exec"), "{err}");
    }

    #[test]
    fn windows_returns_clear_fail_closed_error() {
        let mut cmd = Command::new("omp");
        let err = wrap_command_in_sandbox_for(
            &mut cmd,
            "windows",
            Path::new("C:/Users/user/demo-repo"),
            "omp",
            Some(Path::new("C:/Users/user")),
            None,
            None,
            &|_| false,
        )
        .unwrap_err();
        assert_eq!(err, WINDOWS_UNAVAILABLE_REASON);
    }

    #[test]
    fn refuses_sensitive_home_dir_as_project_dir() {
        let home = PathBuf::from("/home/user");
        let mut cmd = Command::new("omp");
        let err = wrap_command_in_sandbox_for(
            &mut cmd,
            "linux",
            &home.join(".ssh"),
            "omp",
            Some(&home),
            Some(Path::new(LINUX_BWRAP_PATH)),
            None,
            &|_| true,
        )
        .unwrap_err();
        assert!(err.contains("sensitive folder"), "{err}");
    }
}

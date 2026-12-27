//! OS-level sandboxing for coding harness commands (`bwrap` on Linux, `sandbox-exec` Seatbelt on macOS).
//!
//! When a project enables `sandbox_enabled`, Eva wraps the harness subprocess before launch so it
//! can write only inside the project directory, private temporary space and the harness's own
//! runtime folders, while hiding sensitive home folders (`~/.ssh`, `~/.aws`, `~/.gnupg`) and Eva's
//! own private folders (its data folder with `secrets.env`, `eva.db` and the `eva.sock` control
//! socket, the workbench's key store, the gates' private-names list). Everything else, including
//! vendor sign-in files outside those runtime folders, stays read-only. The network stays
//! reachable: models need it.
//! Always fails closed when the OS backend is unavailable — never silently runs unsandboxed.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs;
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

/// Sensitive home subdirectories hidden inside the sandbox when present. A project folder may
/// never be one of them or lie inside one.
const HIDDEN_HOME_DIRS: [&str; 3] = [".ssh", ".aws", ".gnupg"];

/// Eva's own private folders under the home folder, hidden inside the sandbox when present:
/// Eva's default data folder and its older name, the workbench's data folder (with its key store
/// `secrets.json`), and the private-names list used by the release gates.
const HIDDEN_EVA_HOME_DIRS: [&[&str]; 4] = [
    &[".eva-runtime"],
    &[".eva"],
    &[".workbench-cli"],
    &[".config", "eva-gates"],
];

/// Folder in Eva's data folder with the settings file Eva gives an OMP session. It holds tool
/// rules and no secrets. A sandboxed OMP may read it, but not change it.
pub const OMP_SETTINGS_DIR: &str = "omp-settings";

/// Name of the pointer file Eva's daemon writes in `<EVA_HOME>/run/` when its control socket had
/// to move to a shorter folder (see `eva-daemon`'s `local_socket.rs`).
const SOCKET_POINTER_FILE: &str = "eva.sock.path";

/// Prefix of the short folder the daemon moves its control socket to (`eva-<hash>`).
const RELOCATED_SOCKET_DIR_PREFIX: &str = "eva-";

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

/// Wrap `cmd` in the platform's OS sandbox so the child can write only inside `project_dir`,
/// private temporary space and its harness's runtime folders, and cannot see the credential
/// folders or Eva's own private folders (data folder, control socket, key stores).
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
    let eva_dirs = eva_private_dirs(std::env::var_os("EVA_HOME").as_deref(), home.as_deref());
    // Seatbelt matches resolved paths only, so a project reached through a link is named by its
    // real path; Bubblewrap accepts either.
    let project_dir = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let bwrap_path = resolve_linux_bwrap(|p| p.is_file());
    let seatbelt_path = Path::new(MACOS_SANDBOX_EXEC_PATH)
        .is_file()
        .then(|| PathBuf::from(MACOS_SANDBOX_EXEC_PATH));
    wrap_command_in_sandbox_for(
        cmd,
        std::env::consts::OS,
        &project_dir,
        harness,
        home.as_deref(),
        &eva_dirs,
        bwrap_path.as_deref(),
        seatbelt_path.as_deref(),
        &|p| p.exists(),
    )
}

/// Eva's private folders on this computer that are not fixed names under the home folder:
/// `eva_home` (the value of `EVA_HOME`, the daemon's data folder when set), and the short folder
/// the control socket was moved to when its usual path was too long. Each also in its
/// link-resolved spelling when that differs, including the fixed folders under home, because
/// Seatbelt matches resolved paths only.
fn eva_private_dirs(eva_home: Option<&OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let eva_home = eva_home
        .filter(|v| !v.to_string_lossy().trim().is_empty())
        .map(|raw| {
            let dir = PathBuf::from(raw);
            if dir.is_absolute() {
                dir
            } else {
                std::env::current_dir().map(|cwd| cwd.join(&dir)).unwrap_or(dir)
            }
        });
    let mut data_dirs: Vec<PathBuf> = eva_home.iter().cloned().collect();
    let mut fixed: Vec<PathBuf> = Vec::new();
    if let Some(home) = home {
        // Eva's default data folder and its older name, where the daemon's socket pointer lives.
        data_dirs.push(home.join(".eva-runtime"));
        data_dirs.push(home.join(".eva"));
        fixed.extend(credential_home_dirs(home));
        fixed.extend(eva_home_dirs(home));
    }
    let mut out: Vec<PathBuf> = eva_home.into_iter().collect();
    for dir in &data_dirs {
        let pointer = dir.join("run").join(SOCKET_POINTER_FILE);
        if let Some(socket_dir) = fs::read_to_string(&pointer)
            .ok()
            .and_then(|text| relocated_socket_dir(&text))
        {
            if !out.contains(&socket_dir) {
                out.push(socket_dir);
            }
        }
    }
    let resolved: Vec<PathBuf> = out
        .iter()
        .chain(fixed.iter())
        .filter_map(|p| fs::canonicalize(p).ok())
        .collect();
    for path in resolved {
        if !out.contains(&path) && !fixed.contains(&path) {
            out.push(path);
        }
    }
    out
}

fn credential_home_dirs(home: &Path) -> Vec<PathBuf> {
    HIDDEN_HOME_DIRS.iter().map(|name| home.join(name)).collect()
}

fn eva_home_dirs(home: &Path) -> Vec<PathBuf> {
    HIDDEN_EVA_HOME_DIRS
        .iter()
        .map(|parts| parts.iter().fold(home.to_path_buf(), |acc, part| acc.join(part)))
        .collect()
}

/// The folder named by the daemon's socket pointer file (`<EVA_HOME>/run/eva.sock.path`), when it
/// is one of the daemon's own short socket folders (`.../eva-<hash>/eva.sock`).
fn relocated_socket_dir(pointer_text: &str) -> Option<PathBuf> {
    let socket = Path::new(pointer_text.trim());
    let dir = socket.parent()?;
    let name = dir.file_name()?.to_str()?;
    (name.starts_with(RELOCATED_SOCKET_DIR_PREFIX) && name.len() > RELOCATED_SOCKET_DIR_PREFIX.len())
        .then(|| dir.to_path_buf())
}

/// Folders hidden inside the sandbox, in a fixed order and only when they exist: the credential
/// folders under home, Eva's private folders under home, and `eva_dirs`, without duplicates.
fn hidden_paths(
    home: Option<&Path>,
    eva_dirs: &[PathBuf],
    path_exists: &dyn Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = Vec::new();
    if let Some(home) = home {
        all.extend(credential_home_dirs(home));
        all.extend(eva_home_dirs(home));
    }
    all.extend(eva_dirs.iter().cloned());
    let mut seen = HashSet::new();
    all.retain(|p| !p.as_os_str().is_empty() && path_exists(p) && seen.insert(p.clone()));
    all
}

/// The folders with OMP's session settings inside the hidden folders, for an OMP command only.
fn shown_settings(
    hidden: &[PathBuf],
    harness: &str,
    path_exists: &dyn Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    if !harness.trim().eq_ignore_ascii_case("omp") {
        return Vec::new();
    }
    hidden.iter().map(|h| h.join(OMP_SETTINGS_DIR)).filter(|p| path_exists(p)).collect()
}

/// Writable runtime folders a harness needs. Everything else under the harness's home folder
/// stays read-only.
fn harness_writable_runtime_dirs(home: &Path, harness: &str) -> Vec<PathBuf> {
    match harness.trim().to_ascii_lowercase().as_str() {
        // omp keeps its databases, sessions and settings in `~/.omp/agent`; it cannot start or
        // resume a session without writing there.
        "omp" => vec![
            home.join(".omp").join("run"),
            home.join(".omp").join("logs"),
            home.join(".omp").join("debug"),
            home.join(".omp").join("cache"),
            home.join(".omp").join("agent"),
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

fn validate_project_dir(
    project_dir: &Path,
    home: Option<&Path>,
    hidden: &[PathBuf],
) -> Result<(), String> {
    if project_dir.as_os_str().is_empty() {
        return Err("Project folder is empty; refusing to launch sandboxed command.".to_string());
    }
    if let Some(home) = home {
        for blocked in credential_home_dirs(home) {
            if project_dir == blocked || project_dir.starts_with(&blocked) {
                return Err(format!(
                    "Refusing to sandbox sensitive folder '{}'.",
                    project_dir.display()
                ));
            }
        }
    }
    // A project inside one of Eva's private folders is allowed (a work copy lives in
    // `<EVA_HOME>/worktrees/<id>`), but never the private folder itself.
    if hidden.iter().any(|h| project_dir == h) {
        return Err(format!(
            "Refusing to sandbox Eva's private folder '{}'.",
            project_dir.display()
        ));
    }
    Ok(())
}

/// Hidden folders inside `project_dir`: a later writable bind of the project would show them
/// again, so they are hidden once more after it.
fn hidden_inside_project<'a>(
    hidden: &'a [PathBuf],
    project_dir: &'a Path,
) -> impl Iterator<Item = &'a PathBuf> + 'a {
    hidden
        .iter()
        .filter(move |h| h.as_path() != project_dir && h.starts_with(project_dir))
}

/// Pure sandbox argv builder used by [`wrap_command_in_sandbox`] and cross-platform unit tests.
///
/// `eva_dirs` are Eva's private folders that are not fixed names under `home` (`$EVA_HOME`, a
/// moved control-socket folder, link-resolved spellings); they are hidden like `~/.ssh`.
#[allow(clippy::too_many_arguments)]
pub fn build_sandbox_argv(
    os: &str,
    program: &OsStr,
    args: &[OsString],
    project_dir: &Path,
    harness: &str,
    home: Option<&Path>,
    eva_dirs: &[PathBuf],
    bwrap_bin: Option<&Path>,
    seatbelt_bin: Option<&Path>,
    path_exists: &dyn Fn(&Path) -> bool,
) -> Result<(OsString, Vec<OsString>), String> {
    let hidden = hidden_paths(home, eva_dirs, path_exists);
    validate_project_dir(project_dir, home, &hidden)?;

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
            let push_bind = |v: &mut Vec<OsString>, dir: &Path| {
                v.push(OsString::from("--bind"));
                v.push(dir.as_os_str().to_os_string());
                v.push(dir.as_os_str().to_os_string());
            };

            // Root filesystem read-only, plus clean /dev, /proc, private /tmp.
            out.push(OsString::from("--ro-bind"));
            out.push(OsString::from("/"));
            out.push(OsString::from("/"));

            push_pair(&mut out, "--dev", OsStr::new("/dev"));
            push_pair(&mut out, "--proc", OsStr::new("/proc"));
            push_pair(&mut out, "--tmpfs", OsStr::new("/tmp"));

            // Project workspace writable.
            push_bind(&mut out, project_dir);

            // Bind only the harness's runtime folders writable, leaving vendor credentials and
            // config files elsewhere read-only via `--ro-bind / /`.
            if let Some(home) = home {
                for runtime_dir in harness_writable_runtime_dirs(home, harness) {
                    if path_exists(&runtime_dir) {
                        push_bind(&mut out, &runtime_dir);
                    }
                }
            }

            // Hide credential folders and Eva's private folders behind empty tmpfs mounts. This
            // comes after the writable binds so a bind of a folder that contains one of them
            // cannot show it again.
            for dir in &hidden {
                push_pair(&mut out, "--tmpfs", dir.as_os_str());
            }
            for dir in shown_settings(&hidden, harness, path_exists) {
                out.push(OsString::from("--ro-bind"));
                out.push(dir.as_os_str().to_os_string());
                out.push(dir.into_os_string());
            }

            // A project inside a hidden folder (an Eva work copy in `<EVA_HOME>/worktrees/`) is
            // bound again on top of the empty mount.
            if hidden.iter().any(|h| project_dir.starts_with(h)) {
                push_bind(&mut out, project_dir);
                for dir in hidden_inside_project(&hidden, project_dir) {
                    push_pair(&mut out, "--tmpfs", dir.as_os_str());
                }
            }

            // Start inside the project. The network is not unshared: models need it.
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
            let profile = build_seatbelt_profile(project_dir, harness, home, eva_dirs, path_exists);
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

/// Append `(deny file-read* file-write* …)` and `(deny network-outbound (remote unix-socket …))`
/// for `dirs`: Seatbelt checks connecting to a Unix socket (Eva's `eva.sock`) as network access,
/// not as reading or writing the socket file.
fn push_seatbelt_hide(profile: &mut String, dirs: &[&PathBuf]) {
    if dirs.is_empty() {
        return;
    }
    let clauses: String = dirs
        .iter()
        .map(|d| format!("  (subpath \"{}\")\n", escape_sbpl(d)))
        .collect();
    profile.push_str("(deny file-read* file-write*\n");
    profile.push_str(&clauses);
    profile.push_str(")\n");
    let sockets: String = dirs
        .iter()
        .map(|d| format!("  (remote unix-socket (subpath \"{}\"))\n", escape_sbpl(d)))
        .collect();
    profile.push_str("(deny network-outbound\n");
    profile.push_str(&sockets);
    profile.push_str(")\n");
}

/// Let the hidden folders on the way down to `dir` be looked up, but not listed or read.
fn push_seatbelt_way_down(profile: &mut String, dir: &Path, hidden: &[PathBuf]) {
    let mut ways_down: Vec<&Path> = dir
        .ancestors()
        .skip(1)
        .filter(|a| hidden.iter().any(|h| a.starts_with(h)))
        .collect();
    ways_down.reverse();
    if ways_down.is_empty() {
        return;
    }
    profile.push_str("(allow file-read-metadata\n");
    for dir in ways_down {
        profile.push_str(&format!("  (literal \"{}\")\n", escape_sbpl(dir)));
    }
    profile.push_str(")\n");
}

/// Build an Apple Seatbelt (SBPL) profile allowing writes only to `project_dir`, private temp,
/// and existing harness runtime folders, while denying reading, writing and socket connections
/// inside the credential folders and Eva's private folders (later rules win in SBPL).
pub fn build_seatbelt_profile(
    project_dir: &Path,
    harness: &str,
    home: Option<&Path>,
    eva_dirs: &[PathBuf],
    path_exists: &dyn Fn(&Path) -> bool,
) -> String {
    let hidden = hidden_paths(home, eva_dirs, path_exists);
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

    push_seatbelt_hide(&mut profile, &hidden.iter().collect::<Vec<_>>());

    for dir in shown_settings(&hidden, harness, path_exists) {
        profile.push_str(&format!("(allow file-read*\n  (subpath \"{}\")\n)\n", escape_sbpl(&dir)));
        push_seatbelt_way_down(&mut profile, &dir, &hidden);
    }

    // A project inside a hidden folder (an Eva work copy in `<EVA_HOME>/worktrees/`) is opened up
    // again, and anything hidden inside that project is closed again after it. The folders on
    // the way down to it may be looked up (not listed or read): tools such as git resolve the
    // project's real path one folder at a time.
    if hidden.iter().any(|h| project_dir.starts_with(h)) {
        let project = escape_sbpl(project_dir);
        profile.push_str(&format!(
            "(allow file-read* file-write*\n  (subpath \"{project}\")\n)\n"
        ));
        profile.push_str(&format!(
            "(allow network-outbound\n  (remote unix-socket (subpath \"{project}\"))\n)\n"
        ));
        push_seatbelt_way_down(&mut profile, project_dir, &hidden);
        let nested: Vec<&PathBuf> = hidden_inside_project(&hidden, project_dir).collect();
        push_seatbelt_hide(&mut profile, &nested);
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
    eva_dirs: &[PathBuf],
    bwrap_bin: Option<&Path>,
    seatbelt_bin: Option<&Path>,
    path_exists: &dyn Fn(&Path) -> bool,
) -> Result<(), String> {
    let orig_program = cmd.get_program().to_os_string();
    let orig_args: Vec<OsString> = cmd.get_args().map(OsStr::to_os_string).collect();
    let (wrapper_program, mut wrapper_args) = build_sandbox_argv(
        os,
        &orig_program,
        &orig_args,
        project_dir,
        harness,
        home,
        eva_dirs,
        bwrap_bin,
        seatbelt_bin,
        path_exists,
    )?;

    // OMP can start beside the project, so that it does not take settings from there.
    if let Some(beside) = cmd.get_current_dir().filter(|dir| dir.ends_with(OMP_SETTINGS_DIR)) {
        if let Some(at) = wrapper_args.iter().position(|arg| arg == "--chdir") {
            wrapper_args[at + 1] = beside.as_os_str().to_os_string();
        }
    }

    let mut wrapped = Command::new(wrapper_program);
    wrapped.args(wrapper_args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        wrapped.creation_flags(CREATE_NO_WINDOW);
    }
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

    fn s(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    /// Index of the first `flag path` pair (or `--bind path path` triple) in `args`.
    fn pos_of(args: &[String], flag: &str, path: &Path) -> Option<usize> {
        let path = s(path);
        args.windows(2)
            .position(|w| w[0] == flag && w[1] == path)
    }

    /// Index of the last `flag path` pair in `args`.
    fn last_pos_of(args: &[String], flag: &str, path: &Path) -> Option<usize> {
        let path = s(path);
        args.windows(2)
            .rposition(|w| w[0] == flag && w[1] == path)
    }

    fn linux_args(
        project: &Path,
        harness: &str,
        home: &Path,
        eva_dirs: &[PathBuf],
        existing: &HashSet<PathBuf>,
    ) -> Vec<String> {
        let (program, args) = build_sandbox_argv(
            "linux",
            OsStr::new("omp"),
            &[OsString::from("--mode"), OsString::from("rpc-ui")],
            project,
            harness,
            Some(home),
            eva_dirs,
            Some(Path::new(LINUX_BWRAP_PATH)),
            None,
            &|p| existing.contains(p),
        )
        .expect("bwrap argv");
        assert_eq!(program.to_string_lossy(), LINUX_BWRAP_PATH);
        args.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    fn mac_profile(
        project: &Path,
        harness: &str,
        home: &Path,
        eva_dirs: &[PathBuf],
        existing: &HashSet<PathBuf>,
    ) -> String {
        build_seatbelt_profile(project, harness, Some(home), eva_dirs, &|p| existing.contains(p))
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
            home.join(".omp").join("agent"),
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
            &[],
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
        // omp's runtime folders, including its whole `~/.omp/agent` (databases, sessions), are
        // bound writable; the rest of `~/.omp` stays read-only.
        for runtime in [
            home.join(".omp").join("run"),
            home.join(".omp").join("logs"),
            home.join(".omp").join("agent"),
        ] {
            let runtime_s = runtime.to_string_lossy().into_owned();
            assert!(args
                .windows(3)
                .any(|w| w == ["--bind", runtime_s.as_str(), runtime_s.as_str()]));
        }
        assert!(!args.iter().any(|a| a == &s(&home.join(".omp"))));
        // Project dir bound writable.
        let proj_s = project.to_string_lossy().into_owned();
        assert!(args
            .windows(3)
            .any(|w| w == ["--bind", proj_s.as_str(), proj_s.as_str()]));
        assert!(args.contains(&"--unshare-pid".to_string()));
        assert!(args.contains(&"--die-with-parent".to_string()));
        // The network stays reachable: models need it.
        assert!(!args.iter().any(|a| a == "--unshare-net" || a == "--unshare-all"));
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
    fn linux_bwrap_hides_eva_private_folders_after_the_writable_binds() {
        let home = PathBuf::from("/home/user");
        let project = PathBuf::from("/home/user/demo-repo");
        let custom_eva_home = PathBuf::from("/srv/eva-data");
        let socket_dir = PathBuf::from("/run/user/1000/eva-0123456789abcdef");
        let existing: HashSet<PathBuf> = [
            home.join(".ssh"),
            home.join(".eva-runtime"),
            home.join(".eva"),
            home.join(".workbench-cli"),
            home.join(".config").join("eva-gates"),
            home.join(".omp").join("agent"),
            custom_eva_home.clone(),
            socket_dir.clone(),
        ]
        .into_iter()
        .collect();
        let eva_dirs = vec![custom_eva_home.clone(), socket_dir.clone()];

        let args = linux_args(&project, "omp", &home, &eva_dirs, &existing);

        let project_bind = pos_of(&args, "--bind", &project).expect("project bound");
        let agent_bind = pos_of(&args, "--bind", &home.join(".omp").join("agent")).expect("agent");
        for hidden in [
            home.join(".ssh"),
            home.join(".eva-runtime"),
            home.join(".eva"),
            home.join(".workbench-cli"),
            home.join(".config").join("eva-gates"),
            custom_eva_home.clone(),
            socket_dir.clone(),
        ] {
            let at = pos_of(&args, "--tmpfs", &hidden)
                .unwrap_or_else(|| panic!("{} must be hidden: {args:?}", hidden.display()));
            assert!(at > project_bind && at > agent_bind, "{} hidden too early", hidden.display());
            // Never bound writable or read-only anywhere.
            assert!(pos_of(&args, "--bind", &hidden).is_none());
            assert!(pos_of(&args, "--ro-bind", &hidden).is_none());
        }
        // The project is not inside a hidden folder, so it is bound only once.
        assert_eq!(args.iter().filter(|a| **a == s(&project)).count(), 3);
        assert_eq!(args.last().map(String::as_str), Some("rpc-ui"));
    }

    #[test]
    fn linux_bwrap_binds_a_work_copy_inside_eva_home_again_and_keeps_nested_secrets_hidden() {
        let home = PathBuf::from("/home/user");
        let eva_home = home.join(".eva-runtime");
        let work_copy = eva_home.join("worktrees").join("s-1");
        let existing: HashSet<PathBuf> = [eva_home.clone(), work_copy.clone()].into_iter().collect();

        // A work copy inside Eva's data folder: hidden first, then bound again on top.
        let args = linux_args(&work_copy, "omp", &home, &[], &existing);
        let hide = pos_of(&args, "--tmpfs", &eva_home).expect("eva home hidden");
        let first_bind = pos_of(&args, "--bind", &work_copy).expect("work copy bound");
        let last_bind = last_pos_of(&args, "--bind", &work_copy).expect("work copy bound again");
        assert!(first_bind < hide && hide < last_bind, "{args:?}");
        let chdir = pos_of(&args, "--chdir", &work_copy).expect("chdir");
        assert!(chdir > last_bind);

        // Eva's data folder inside a project: hidden after the project bind, and the project is
        // not bound again (that would show the data folder).
        let project = PathBuf::from("/home/user/demo-repo");
        let nested_eva_home = project.join(".eva-test");
        let existing: HashSet<PathBuf> = [nested_eva_home.clone()].into_iter().collect();
        let args = linux_args(&project, "omp", &home, &[nested_eva_home.clone()], &existing);
        let bind = pos_of(&args, "--bind", &project).expect("project bound");
        let hide = pos_of(&args, "--tmpfs", &nested_eva_home).expect("nested data folder hidden");
        assert!(bind < hide);
        assert_eq!(last_pos_of(&args, "--bind", &project), Some(bind));
    }

    #[test]
    fn refuses_eva_private_folder_itself_as_project_dir() {
        let home = PathBuf::from("/home/user");
        let eva_home = home.join(".eva-runtime");
        let existing: HashSet<PathBuf> = [eva_home.clone()].into_iter().collect();
        for os in ["linux", "macos"] {
            let mut cmd = Command::new("omp");
            let err = wrap_command_in_sandbox_for(
                &mut cmd,
                os,
                &eva_home,
                "omp",
                Some(&home),
                &[],
                Some(Path::new(LINUX_BWRAP_PATH)),
                Some(Path::new(MACOS_SANDBOX_EXEC_PATH)),
                &|p| existing.contains(p),
            )
            .unwrap_err();
            assert!(err.contains("Eva's private folder"), "{err}");
            assert_eq!(cmd.get_program().to_string_lossy(), "omp");
        }
    }

    #[test]
    fn eva_private_dirs_finds_eva_home_its_moved_socket_and_resolved_spellings() {
        let base = std::env::temp_dir().join(format!(
            "eva-sandbox-dirs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let home = base.join("home");
        let eva_home = base.join("eva-data");
        let socket_dir = base.join("run").join("eva-0123456789abcdef");
        let default_socket_dir = base.join("run").join("eva-fedcba9876543210");
        fs::create_dir_all(eva_home.join("run")).unwrap();
        fs::create_dir_all(home.join(".eva-runtime").join("run")).unwrap();
        fs::create_dir_all(&socket_dir).unwrap();
        fs::create_dir_all(&default_socket_dir).unwrap();
        fs::write(
            eva_home.join("run").join(SOCKET_POINTER_FILE),
            format!("{}\n", socket_dir.join("eva.sock").display()),
        )
        .unwrap();
        fs::write(
            home.join(".eva-runtime").join("run").join(SOCKET_POINTER_FILE),
            default_socket_dir.join("eva.sock").display().to_string(),
        )
        .unwrap();

        let dirs = eva_private_dirs(Some(eva_home.as_os_str()), Some(&home));
        assert_eq!(dirs.first(), Some(&eva_home), "{dirs:?}");
        assert!(dirs.contains(&socket_dir), "{dirs:?}");
        assert!(dirs.contains(&default_socket_dir), "{dirs:?}");
        // The fixed folders under home are added by the builders themselves, not here.
        assert!(!dirs.contains(&home.join(".eva-runtime")), "{dirs:?}");
        // Resolved spellings are added when a path goes through a link (as the temp folder does
        // on macOS); a path that already is resolved is not listed twice.
        for dir in [&eva_home, &socket_dir] {
            let real = fs::canonicalize(dir).unwrap();
            assert!(dirs.contains(&real), "{dirs:?}");
            assert_eq!(dirs.iter().filter(|d| **d == real).count(), 1);
        }

        // Without EVA_HOME, only the moved socket of the default data folder is found.
        let dirs = eva_private_dirs(None, Some(&home));
        assert!(dirs.contains(&default_socket_dir), "{dirs:?}");
        assert!(!dirs.contains(&eva_home), "{dirs:?}");
        assert!(eva_private_dirs(Some(OsStr::new("  ")), None).is_empty());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn relocated_socket_dir_reads_only_the_daemons_own_short_folder() {
        assert_eq!(
            relocated_socket_dir("/run/user/1000/eva-0123456789abcdef/eva.sock\n"),
            Some(PathBuf::from("/run/user/1000/eva-0123456789abcdef"))
        );
        assert_eq!(relocated_socket_dir(""), None);
        assert_eq!(relocated_socket_dir("eva.sock"), None);
        assert_eq!(relocated_socket_dir("/eva.sock"), None);
        assert_eq!(relocated_socket_dir("/tmp/eva.sock"), None);
        assert_eq!(relocated_socket_dir("/tmp/eva-/eva.sock"), None);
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
            &[],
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
            &[],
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
            &[],
            None,
            None,
            &|_| false,
        )
        .unwrap_err();
        assert!(err.contains("sandbox-exec"), "{err}");
    }

    #[test]
    fn macos_seatbelt_profile_text_hides_eva_folders_and_their_socket() {
        let home = PathBuf::from("/Users/user");
        let project = PathBuf::from("/Users/user/demo-repo");
        let socket_dir = PathBuf::from("/private/var/folders/ab/xyz/T/eva-0123456789abcdef");
        let existing: HashSet<PathBuf> = [
            home.join(".ssh"),
            home.join(".eva-runtime"),
            home.join(".config").join("eva-gates"),
            home.join(".omp").join("run"),
            home.join(".omp").join("agent"),
            socket_dir.clone(),
        ]
        .into_iter()
        .collect();

        let profile = mac_profile(&project, "omp", &home, &[socket_dir.clone()], &existing);
        let sb = |p: PathBuf| escape_sbpl(&p);
        let expected = format!(
            "(version 1)\n\
             (allow default)\n\
             (deny file-write*)\n\
             (allow file-write*\n  \
               (subpath \"{project}\")\n  \
               (subpath \"/tmp\")\n  \
               (subpath \"/private/tmp\")\n  \
               (subpath \"/var/folders\")\n  \
               (subpath \"/private/var/folders\")\n  \
               (literal \"/dev/null\")\n  \
               (literal \"/dev/tty\")\n  \
               (subpath \"{omp_run}\")\n  \
               (subpath \"{omp_agent}\")\n\
             )\n\
             (deny file-read* file-write*\n  \
               (subpath \"{ssh}\")\n  \
               (subpath \"{eva}\")\n  \
               (subpath \"{gates}\")\n  \
               (subpath \"{sock}\")\n\
             )\n\
             (deny network-outbound\n  \
               (remote unix-socket (subpath \"{ssh}\"))\n  \
               (remote unix-socket (subpath \"{eva}\"))\n  \
               (remote unix-socket (subpath \"{gates}\"))\n  \
               (remote unix-socket (subpath \"{sock}\"))\n\
             )\n",
            project = sb(project.clone()),
            omp_run = sb(home.join(".omp").join("run")),
            omp_agent = sb(home.join(".omp").join("agent")),
            ssh = sb(home.join(".ssh")),
            eva = sb(home.join(".eva-runtime")),
            gates = sb(home.join(".config").join("eva-gates")),
            sock = sb(socket_dir.clone()),
        );
        assert_eq!(profile, expected);
        // Only Unix sockets in hidden folders are refused; the network stays reachable.
        assert_eq!(profile.matches("network-outbound").count(), 1);
    }

    #[test]
    fn macos_seatbelt_opens_a_work_copy_inside_eva_home_last() {
        let home = PathBuf::from("/Users/user");
        let eva_home = home.join(".eva-runtime");
        let work_copy = eva_home.join("worktrees").join("s-1");
        let existing: HashSet<PathBuf> = [eva_home.clone()].into_iter().collect();

        let profile = mac_profile(&work_copy, "omp", &home, &[], &existing);
        let sb = |p: &Path| escape_sbpl(p);
        let deny = profile
            .find(&format!("(deny file-read* file-write*\n  (subpath \"{}\")", sb(&eva_home)))
            .expect("eva home denied");
        let reopen = profile
            .find(&format!(
                "(allow file-read* file-write*\n  (subpath \"{}\")\n)",
                sb(&work_copy)
            ))
            .expect("work copy opened again");
        assert!(deny < reopen, "{profile}");
        // The folders on the way down may be looked up, not listed or read.
        let tail = format!(
            "(allow network-outbound\n  (remote unix-socket (subpath \"{wc}\"))\n)\n\
             (allow file-read-metadata\n  \
               (literal \"{eva}\")\n  \
               (literal \"{worktrees}\")\n\
             )\n",
            wc = sb(&work_copy),
            eva = sb(&eva_home),
            worktrees = sb(&eva_home.join("worktrees")),
        );
        assert!(profile.ends_with(&tail), "{profile}");

        // Eva's data folder inside a project stays denied: the project is not opened again.
        let project = PathBuf::from("/Users/user/demo-repo");
        let nested = project.join(".eva-test");
        let existing: HashSet<PathBuf> = [nested.clone()].into_iter().collect();
        let profile = mac_profile(&project, "omp", &home, &[nested.clone()], &existing);
        assert!(profile.contains(&format!(
            "(deny file-read* file-write*\n  (subpath \"{}\")",
            sb(&nested)
        )));
        assert!(!profile.contains("(allow file-read* file-write*"), "{profile}");
    }

    #[test]
    fn only_a_sandboxed_omp_may_read_its_session_settings() {
        let home = PathBuf::from("/home/user");
        let project = home.join("demo-repo");
        let eva_home = home.join(".eva-runtime");
        let settings = eva_home.join(OMP_SETTINGS_DIR);
        let existing: HashSet<PathBuf> =
            [eva_home.clone(), settings.clone(), project.clone()].into_iter().collect();

        let args = linux_args(&project, "omp", &home, &[], &existing);
        assert!(
            pos_of(&args, "--ro-bind", &settings).unwrap() > pos_of(&args, "--tmpfs", &eva_home).unwrap()
        );
        assert_eq!(pos_of(&args, "--bind", &settings), None);
        let codex = linux_args(&project, "codex", &home, &[], &existing);
        assert_eq!(pos_of(&codex, "--ro-bind", &settings), None);

        let profile = mac_profile(&project, "omp", &home, &[], &existing);
        assert!(profile.ends_with(&format!(
            "(allow file-read*\n  (subpath \"{}\")\n)\n(allow file-read-metadata\n  (literal \"{}\")\n)\n",
            escape_sbpl(&settings),
            escape_sbpl(&eva_home)
        )));
        assert!(!mac_profile(&project, "codex", &home, &[], &existing).contains(OMP_SETTINGS_DIR));
    }

    #[test]
    fn omp_beside_its_project_starts_there_and_keeps_only_the_project_writable() {
        let home = PathBuf::from("/home/user");
        let project = home.join("demo-repo");
        let beside = home.join(".eva-runtime").join(OMP_SETTINGS_DIR);
        for start in [&project, &beside] {
            let mut cmd = Command::new("omp");
            cmd.current_dir(start);
            wrap_command_in_sandbox_for(&mut cmd, "linux", &project, "omp", Some(&home), &[],
                Some(Path::new(LINUX_BWRAP_PATH)), None, &|p| p == project).unwrap();
            let args = arg_strings(&cmd);
            let after = |word: &str| args.iter().position(|a| a == word).map(|at| args[at + 1].clone()).unwrap();
            assert_eq!(after("--chdir"), start.to_string_lossy());
            assert!(args.windows(2).any(|w| w[0] == "--bind" && Path::new(&w[1]) == project));
            assert!(!args.windows(2).any(|w| w[0] == "--bind" && Path::new(&w[1]) == beside));
        }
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
            &[],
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
            &[],
            Some(Path::new(LINUX_BWRAP_PATH)),
            None,
            &|_| true,
        )
        .unwrap_err();
        assert!(err.contains("sensitive folder"), "{err}");
    }
}

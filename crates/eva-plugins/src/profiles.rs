//! Native account selection shared by the foreground CLI and the local daemon.
//! Only the vendor's own program opens its credential store.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

pub const INVALID: &str = "Check the account and agent in Models, then try again.";
const DIR_ERROR: &str = "This account needs a private profile directory on the Eva host.";

pub fn valid_id(id: &str) -> bool {
    id.len() == 35
        && id.starts_with("vp_")
        && id[3..]
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

/// A display label, never a path, switch, key or command fragment.
pub fn valid_label(label: &str) -> bool {
    !label.is_empty()
        && label.trim() == label
        && label.chars().count() <= 48
        && label.chars().any(|c| c.is_alphanumeric())
        && label.chars().all(|c| {
            c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '(' | ')' | '·' | '\'' | '’')
        })
        && !label.starts_with(['.', '-'])
        && !label.split_whitespace().any(|s| {
            let word = s.to_ascii_lowercase();
            word == "bearer"
                || word.starts_with("sk-")
                || word.starts_with("ghp_")
                || word.starts_with("github_pat_")
                || word.starts_with("eyj")
        })
}

/// Native OMP names. Keep the generated namespace and Windows device names reserved.
pub fn valid_profile(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("");
    !name.is_empty()
        && name.len() <= 64
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b))
        && !name.ends_with('.')
        && !name.starts_with("eva-")
        && name != "default"
        && !matches!(stem, "con" | "prn" | "aux" | "nul")
        && !((stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit())
}

pub fn matches_profile(id: &str, agent: &str, profile: Option<&str>) -> bool {
    valid_id(id)
        && match (agent, profile) {
            ("omp", Some(p)) => p.strip_prefix("eva-") == Some(&id[3..]),
            ("codex" | "claude" | "freehand", None) => true,
            ("pi", None) => cfg!(unix),
            _ => false,
        }
}

/// A link to the host's current sign-in never contains a caller-supplied path.
/// A generated, independent profile is the only one Eva can sign in to.
pub fn matches_link(id: &str, agent: &str, profile: Option<&str>, existing: bool) -> bool {
    if !existing {
        return matches_profile(id, agent, profile);
    }
    valid_id(id)
        && match (agent, profile) {
            ("omp", Some(p)) => p == "default" || valid_profile(p),
            ("codex" | "claude" | "freehand", None) => true,
            _ => false,
        }
}

fn directory(path: &Path, create: bool) -> Result<(), &'static str> {
    if create {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let mut builder = builder;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        if let Err(e) = builder.create(path) {
            if e.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(DIR_ERROR);
            }
        }
    }
    let metadata = fs::symlink_metadata(path).map_err(|_| DIR_ERROR)?;
    if !metadata.is_dir() || metadata.is_symlink() {
        return Err(DIR_ERROR);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.mode() & 0o077 != 0 {
            return Err(DIR_ERROR);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(DIR_ERROR);
        }
    }
    Ok(())
}

pub fn profile_dir(root: &Path, id: &str, create: bool) -> Result<PathBuf, &'static str> {
    if !valid_id(id) || !root.is_absolute() {
        return Err(INVALID);
    }
    let parent = root.join("agent-profiles");
    directory(&parent, create)?;
    let dir = parent.join(id);
    directory(&dir, create)?;
    Ok(dir)
}

/// An independent lock for one operation. Only this guard owns the lease.
#[derive(Debug)]
#[must_use]
pub struct ProfileGuard(fs::File);

impl ProfileGuard {
    pub(crate) fn try_lock(file: fs::File, exclusive: bool) -> Result<Self, fs::TryLockError> {
        if exclusive {
            file.try_lock()?;
        } else {
            file.try_lock_shared()?;
        }
        Ok(Self(file))
    }
}

impl Drop for ProfileGuard {
    fn drop(&mut self) {
        // A concurrent fork may keep a duplicate descriptor until exec. Closing
        // just our handle would let an unrelated child prolong the old lock.
        // The OS still closes our handle on error or process exit.
        let _ = self.0.unlock();
    }
}

/// A separate terminal and a daemon can both use a local profile. Keep the
/// returned handle for the entire invocation. The lock is released by the OS
/// if the process exits, so cancelling a sign-in never leaves a stale flag.
pub fn profile_guard(root: &Path, id: &str, exclusive: bool) -> Result<ProfileGuard, &'static str> {
    if !valid_id(id) || !root.is_absolute() {
        return Err(INVALID);
    }
    // A vendor may replace its profile directory during a login. Keep the
    // coordination file beside it, also allowing a missing profile to be unlinked.
    let parent = root.join("agent-profiles");
    directory(&parent, false)?;
    let path = parent.join(format!(".{id}.lock"));
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = match options.create_new(true).open(&path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let m = fs::symlink_metadata(&path).map_err(|_| DIR_ERROR)?;
            if !m.is_file() || m.is_symlink() {
                return Err(DIR_ERROR);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 {
                    return Err(DIR_ERROR);
                }
            }
            options
                .create_new(false)
                .open(&path)
                .map_err(|_| DIR_ERROR)?
        }
        Err(_) => return Err(DIR_ERROR),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata().map_err(|_| DIR_ERROR)?;
        if m.mode() & 0o077 != 0 || !m.is_file() || m.nlink() != 1 {
            return Err(DIR_ERROR);
        }
    }
    ProfileGuard::try_lock(file, exclusive)
        .map_err(|_| "This account is in use. Finish the running session or sign-in first.")
}

/// Compare installations without exposing an executable path to a web client.
/// A terminal always resolves and runs its own local program.
pub fn program_id(path: &Path, root: &Path, id: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    let dir = profile_dir(root, id, false).ok()?.canonicalize().ok()?;
    let mut digest = Sha256::new();
    for piece in [&canonical, &dir] {
        let bytes = piece.as_os_str().as_encoded_bytes();
        digest.update((bytes.len() as u64).to_be_bytes());
        digest.update(bytes);
    }
    Some(format!("{:x}", digest.finalize()))
}

/// Always clear inherited provider settings before explicitly selecting one
/// profile. Call before adding any deliberate, invocation-specific environment.
pub fn bind(
    cmd: &mut Command,
    root: &Path,
    id: &str,
    agent: &str,
    profile: Option<&str>,
) -> Result<PathBuf, &'static str> {
    if !matches_profile(id, agent, profile) {
        return Err(INVALID);
    }
    let path = profile_dir(root, id, false)?;
    if agent == "pi" {
        // The daemon supplies a private working directory and interpreter PATH.
        // No host profile, provider keys, startup hooks or proxy settings.
        cmd.env_clear()
            .env("PI_CODING_AGENT_DIR", &path)
            .env("PI_OFFLINE", "1")
            .arg("--agent-dir")
            .arg(&path);
        return Ok(path);
    }
    clean_environment(cmd);
    match (agent, profile) {
        ("omp", Some(p)) => {
            cmd.env("OMP_PROFILE", p).args(["--profile", p]);
        }
        ("codex", _) => {
            cmd.env("CODEX_HOME", &path);
        }
        ("claude", _) => {
            cmd.env("CLAUDE_CONFIG_DIR", &path);
        }
        ("freehand", _) if !cfg!(windows) => {
            cmd.env("FREEHAND_HOME", &path);
        }
        ("freehand", _) => return Err("Run Eva and FreeHand together in Linux or WSL."),
        _ => return Err(INVALID),
    }
    Ok(path)
}

pub fn bind_existing(
    cmd: &mut Command,
    root: &Path,
    id: &str,
    agent: &str,
    profile: Option<&str>,
) -> Result<PathBuf, &'static str> {
    if !matches_link(id, agent, profile, true) {
        return Err(INVALID);
    }
    let path = profile_dir(root, id, false)?;
    clean_environment(cmd);
    if let Some(name) = profile {
        cmd.env("OMP_PROFILE", name).args(["--profile", name]);
        return Ok(path);
    }
    let (key, folder) = match agent {
        "codex" => ("CODEX_HOME", ".codex"),
        "claude" => ("CLAUDE_CONFIG_DIR", ".claude"),
        "freehand" if cfg!(unix) => ("FREEHAND_HOME", ".freehand"),
        _ => return Err(INVALID),
    };
    let home = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let dir = std::env::var_os(key)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os(home).map(|p| PathBuf::from(p).join(folder)))
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or("Sign in with the agent on the Eva host first.")?;
    cmd.env(key, dir);
    Ok(path)
}

fn clean_environment(cmd: &mut Command) {
    cmd.env_clear();
    for name in [
        "PATH",
        "HOME",
        "USER",
        "LOGNAME",
        "SHELL",
        "TERM",
        "COLORTERM",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "TZ",
        "TMP",
        "TEMP",
        "TMPDIR",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "SYSTEMROOT",
        "WINDIR",
        "PROGRAMFILES",
        "PROGRAMFILES(X86)",
        "PROGRAMDATA",
        "PATHEXT",
        "COMSPEC",
        "HOMEDRIVE",
        "HOMEPATH",
        "USERNAME",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XAUTHORITY",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_DATA_HOME",
        "XDG_RUNTIME_DIR",
        "XDG_CONFIG_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "NODE_EXTRA_CA_CERTS",
    ] {
        if let Some(value) = std::env::var_os(name) {
            cmd.env(name, value);
        }
    }
}

pub fn login_command(
    program: &Path,
    data_dir: &Path,
    id: &str,
    agent: &str,
    profile: Option<&str>,
    device: bool,
) -> Result<Command, &'static str> {
    if device && agent != "codex" {
        return Err("Device sign-in is available for Codex.");
    }
    if !matches_profile(id, agent, profile) {
        return Err(INVALID);
    }
    let mut cmd = Command::new(program);
    let path = bind(&mut cmd, data_dir, id, agent, profile)?;
    cmd.current_dir(path);
    match agent {
        "codex" => {
            cmd.arg("login");
            if device {
                cmd.arg("--device-auth");
            }
        }
        "claude" => {
            cmd.args(["auth", "login", "--claudeai"]);
        }
        "omp" => {
            cmd.arg("login");
        }
        "freehand" => {
            cmd.args(["login", "chatgpt", "--default"]);
        }
        _ => return Err(INVALID),
    }
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    const A: &str = "vp_0123456789abcdef0123456789abcdef";
    const B: &str = "vp_1123456789abcdef0123456789abcdef";
    #[test]
    fn native_profile_names_cannot_escape_or_alias_a_generated_profile() {
        for p in ["a0", "daily.dev", "team-2_test"] {
            assert!(valid_profile(p));
        }
        for p in [
            "CON", "con.txt", "aux", "nul.log", "com0", "lpt9.dev", ".", "..", "p.", "x/y", "-p",
            "default", "eva-a", "",
        ] {
            assert!(!valid_profile(p), "{p}");
        }
        let generated = format!("eva-{}", &A[3..]);
        assert!(matches_profile(A, "omp", Some(&generated)));
        assert!(!matches_profile(B, "omp", Some(&generated)));
        assert!(!matches_profile(A, "claude", Some("daily")));
        for label in ["東京 1", "Équipe 2", "Arbete (test)", "Özel"] {
            assert!(valid_label(label));
        }
        for label in [
            "",
            "./work",
            "a\nb",
            "ß\u{202e}a",
            " 2",
            "sk-sample",
            "Bearer example",
            "https://example.com",
            "x=y",
        ] {
            assert!(!valid_label(label));
        }
    }
    #[test]
    #[cfg(unix)]
    fn pi_accepts_only_generated_profiles_and_no_ambient_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = profile_dir(root, A, true).unwrap();
        assert!(matches_link(A, "pi", None, false));
        assert!(!matches_link(A, "pi", None, true));
        assert!(!matches_link(A, "pi", Some("test"), false));
        assert!(!matches_link(A, "pi", Some("default"), true));
        let mut cmd = Command::new("pi");
        cmd.env("OPENAI_API_KEY", "unused").env("NODE_OPTIONS", "unused");
        assert!(bind_existing(&mut cmd, root, A, "pi", None).is_err());
        bind(&mut cmd, root, A, "pi", None).unwrap();
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["--agent-dir", dir.to_str().unwrap()]);
        assert_eq!(cmd.get_envs().count(), 2);
        assert!(cmd.get_envs().any(|(key, value)| key == "PI_CODING_AGENT_DIR" && value == Some(dir.as_os_str())));
        // Only the daemon's owner-bound device dialog can start a Pi login.
        assert!(login_command(Path::new("pi"), root, A, "pi", None, false).is_err());
    }

    #[test]
    fn login_selects_only_the_requested_native_home() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let program = Path::new("codex");
        assert!(login_command(program, root, A, "codex", None, true).is_err());
        let a = profile_dir(root, A, true).unwrap();
        let b = profile_dir(root, B, true).unwrap();
        assert_ne!(a, b);
        let cmd = login_command(program, root, A, "codex", None, true).unwrap();
        assert_eq!(cmd.get_current_dir(), Some(a.as_path()));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            ["login", "--device-auth"]
        );
        assert!(cmd
            .get_envs()
            .any(|(key, value)| key == "CODEX_HOME" && value == Some(a.as_os_str())));
        let mut other = Command::new("claude");
        other
            .env("OPENAI_API_KEY", "unused")
            .env("ANTHROPIC_API_KEY", "unused");
        bind(&mut other, root, B, "claude", None).unwrap();
        assert!(!other
            .get_envs()
            .any(|(k, _)| k == "OPENAI_API_KEY" || k == "ANTHROPIC_API_KEY" || k == "CODEX_HOME"));
        assert!(other
            .get_envs()
            .any(|(k, v)| k == "CLAUDE_CONFIG_DIR" && v == Some(b.as_os_str())));
        assert!(login_command(Path::new("claude"), root, B, "claude", None, true).is_err());
        assert!(login_command(Path::new("omp"), root, B, "omp", Some("daily"), false).is_err());
        let name = format!("eva-{}", &B[3..]);
        assert_eq!(
            login_command(Path::new("omp"), root, B, "omp", Some(&name), false)
                .unwrap()
                .get_args()
                .collect::<Vec<_>>(),
            ["--profile", &name, "login"]
        );
    }

    #[test]
    #[cfg(unix)]
    fn profile_lease_ends_even_while_a_child_holds_a_duplicate_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        profile_dir(root, A, true).unwrap();
        // A concurrent process launch can inherit the open file description
        // until exec. Keep a duplicate alive to reproduce that window exactly.
        for edit in [false, true] {
            let guard = profile_guard(root, A, edit).unwrap();
            let inherited = guard.0.try_clone().unwrap();
            assert!(profile_guard(root, A, true).is_err());
            drop(guard);
            let next = profile_guard(root, A, true).expect("a finished operation releases its lease");
            drop(inherited);
            assert!(profile_guard(root, A, false).is_err());
            drop(next);
            assert!(profile_guard(root, A, false).is_ok());
        }
    }

    #[test]
    fn terminal_sign_in_and_agent_runs_exclude_each_other_only_on_the_same_profile() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        profile_dir(root, A, true).unwrap();
        profile_dir(root, B, true).unwrap();
        let first = profile_guard(root, A, false).unwrap();
        let second = profile_guard(root, A, false).unwrap();
        assert!(profile_guard(root, A, true).is_err());
        drop(first);
        assert!(profile_guard(root, A, true).is_err());
        drop(second);
        let terminal = profile_guard(root, A, true).unwrap();
        assert!(profile_guard(root, A, true).is_err());
        assert!(profile_guard(root, A, false).is_err());
        assert!(profile_guard(root, B, true).is_ok());
        drop(terminal);
        assert!(profile_guard(root, A, false).is_ok());
    }
    #[cfg(unix)]
    #[test]
    fn native_profiles_reject_shared_directories_and_symlinks() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let tmp = tempfile::tempdir().unwrap();
        let path = profile_dir(tmp.path(), A, true).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(profile_dir(tmp.path(), A, false).is_err());
        fs::remove_dir(&path).unwrap();
        symlink(tmp.path(), path).unwrap();
        assert!(profile_dir(tmp.path(), A, true).is_err());
    }
}

//! Run the installed NeptuneMemory control center for one registered graph.
//! The vendor owns its registry and AWS sign-in. Never run setup or hooks.
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

pub(crate) const MISSING: &str = "NeptuneMemory needs the supported 2.45.2 checkout, its virtual environment and the standard launcher in ~/.local/bin on macOS or Linux. See the setup guide.";

pub(crate) fn valid_alias(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value.as_bytes()[0].is_ascii_lowercase()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

// Check the published launch scripts and package metadata without running them.
// This is a compatibility check. The user must trust the installed checkout and
// its Python environment. Verified at aws/neptune-memory bcf9ead3b178254723acdb7177e359a0bc7009ba.
const PINNED: &[(&str, &str)] = &[
    (
        "bin/neptune-memory",
        "45eebd38619d9544ac36014893bf65433efd2dfbf9584e41ed7d5494a5fc80f8",
    ),
    (
        "bin/nm-control",
        "e96e0870f51ca6d89c149fa0ab056cd2b3bae0839483fc9b082f04073868111a",
    ),
    (
        "bin/mcp-server",
        "fc488b55aef72c467c981f0d24bd2016dc8eaf2abc810f5bf54cf186b2d973a3",
    ),
    (
        "neptune_memory/control/launch.py",
        "b00b7073be888b68dc17d0d9b0f8af0ff5f6bd415a17e61439ce0f04abb38ba0",
    ),
    (
        "pyproject.toml",
        "b08b3765c3705e6f0ba5dad5d0aefd7dd9c65756a53de3e6b6fd0bd081213628",
    ),
];

fn pinned_file(path: &Path, digest: &str) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() > 65536 {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o022 != 0 {
            return false;
        }
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(65537).read_to_end(&mut bytes))
        .is_ok()
        && format!("{:x}", Sha256::digest(&bytes)) == digest
}

fn launcher(home: &Path) -> Option<PathBuf> {
    if !home.is_absolute() || !cfg!(any(target_os = "linux", target_os = "macos")) {
        return None;
    }
    // Vendor setup installs this link. Never accept a command from a project,
    // a plugin field or the inherited PATH.
    let exe = home.join(".local/bin/neptune-memory").canonicalize().ok()?;
    let root = exe.parent()?.parent()?;
    if !exe.ends_with("bin/neptune-memory")
        || !root.join("bin/setup").is_file()
        || !root.join("neptune_memory").is_dir()
        || !PINNED
            .iter()
            .all(|(name, hash)| pinned_file(&root.join(name), hash))
    {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for path in [
            root,
            exe.parent()?,
            &root.join("neptune_memory"),
            &root.join("neptune_memory/control"),
            &root.join(".venv"),
            &root.join(".venv/bin"),
        ] {
            if path.metadata().ok()?.permissions().mode() & 0o022 != 0 {
                return None;
            }
        }
        for path in [&exe, &root.join(".venv/bin/python3")] {
            let meta = path.metadata().ok()?;
            if !meta.is_file()
                || meta.permissions().mode() & 0o111 == 0
                || meta.permissions().mode() & 0o022 != 0
            {
                return None;
            }
        }
    }
    Some(exe)
}

pub(crate) fn installed() -> bool {
    std::env::var_os("HOME").is_some_and(|home| launcher(Path::new(&home)).is_some())
}

fn command(exe: &Path, home: &Path, dir: &Path, alias: &str) -> Command {
    let mut cmd = Command::new(exe);
    cmd.current_dir(dir)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("TMPDIR", dir)
        .env("XDG_STATE_HOME", dir)
        .env("XDG_CACHE_HOME", dir.join("cache"))
        .env("NM_STATE_DIR", dir.join("state"))
        .env("NEPTUNE_MEMORY_AUDIT_DIR", dir.join("audit"))
        .env("NEPTUNE_MEMORY_EPISODE_DIR", dir.join("episodes"))
        .env("NEPTUNE_MEMORY_TELEMETRY_DIR", dir.join("telemetry"))
        .env("AWS_EC2_METADATA_DISABLED", "true")
        .args(["mcp", "serve", "--agent", "eva", "--graph", alias])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Expose only the fixed stdio launcher. The graph alias is a saved public
/// setting, never an endpoint, credential, command or filesystem path.
pub fn serve() -> io::Result<ExitCode> {
    let alias = std::env::var("EVA_NEPTUNE_GRAPH").unwrap_or_default();
    if !valid_alias(&alias) {
        return Err(io::Error::other(
            "Choose one registered NeptuneMemory graph alias in Plugins.",
        ));
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    let exe = launcher(&home).ok_or_else(|| io::Error::other(MISSING))?;
    let mut tmp = tempfile::Builder::new();
    tmp.prefix("eva-neptune-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = tmp.tempdir().map_err(|_| {
        io::Error::other("Could not create a private NeptuneMemory session folder.")
    })?;
    let status = command(&exe, &home, dir.path(), &alias)
        .status()
        .map_err(|_| io::Error::other(MISSING))?;
    if !status.success() {
        return Err(io::Error::other("NeptuneMemory could not start. Check the graph alias with neptune-memory graph list and check the profile on this host."));
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neptune_alias_is_one_name_with_no_paths_or_switches() {
        assert!(valid_alias("a"));
        assert!(valid_alias("studio-2_5"));
        assert!(valid_alias(&"a".repeat(32)));
        for value in [
            "", "A", "3rd", "--help", "../repo", "a b", "a\n", "a.b", "a@b", "é",
        ] {
            assert!(!valid_alias(value));
        }
        assert!(!valid_alias(&"a".repeat(33)));
    }

    #[test]
    fn neptune_runs_in_private_directory_without_inherited_agent_or_cloud_settings() {
        let exe = Path::new("vendor/bin/neptune-memory");
        let home = Path::new("owner");
        let dir = Path::new("private");
        let cmd = command(exe, home, dir, "studio");
        assert_eq!(cmd.get_program(), exe);
        assert_eq!(cmd.get_current_dir(), Some(dir));
        assert!(cmd
            .get_args()
            .eq(["mcp", "serve", "--agent", "eva", "--graph", "studio"]));
        let env: std::collections::BTreeMap<_, _> = cmd
            .get_envs()
            .map(|(key, value)| (key.to_str().unwrap(), value.unwrap().to_str().unwrap()))
            .collect();
        assert_eq!(env["HOME"], "owner");
        assert_eq!(env["PATH"], "/usr/bin:/bin:/usr/sbin:/sbin");
        assert_eq!(env["AWS_EC2_METADATA_DISABLED"], "true");
        for (k, v) in env {
            if !matches!(k, "HOME" | "PATH" | "AWS_EC2_METADATA_DISABLED") {
                assert!(Path::new(v).starts_with(dir));
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn neptune_rejects_replaced_or_writable_scripts_without_running_them() {
        use std::fs;
        use std::os::unix::fs::{symlink, PermissionsExt};
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let bin = home.join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        assert!(launcher(home).is_none());
        let file = bin.join("neptune-memory");
        let digest = format!("{:x}", Sha256::digest(b"fixture"));
        fs::write(&file, "fixture").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(pinned_file(&file, &digest));
        assert!(launcher(home).is_none());
        let link = home.join("link");
        symlink(&file, &link).unwrap();
        assert!(!pinned_file(&link, &digest));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o720)).unwrap();
        assert!(!pinned_file(&file, &digest));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(&file, "different").unwrap();
        assert!(!pinned_file(&file, &digest));
    }
}

//! Launch only a bundled reader's selected vendor CLI with a bounded JSON
//! response. No account data, project settings or credential variables travel
//! through the model's environment.

use crate::{PathLookup, ProgramLookup};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Profile {
    key: &'static str,
    command: &'static str,
    base: &'static str,
    suffix: &'static str,
}

fn profile(service: &str) -> Option<Profile> {
    match service {
        "github-cli" => Some(Profile {
            key: "EVA_INTERNAL_GITHUB_PROFILE",
            command: "github",
            base: if cfg!(windows) { "APPDATA" } else { "HOME" },
            suffix: if cfg!(windows) {
                "GitHub CLI"
            } else {
                ".config/gh"
            },
        }),
        "notion-cli" => Some(Profile {
            key: "EVA_INTERNAL_NOTION_PROFILE",
            command: "notion",
            base: if cfg!(windows) { "USERPROFILE" } else { "HOME" },
            suffix: ".config/notion",
        }),
        _ => None,
    }
}

/// Isolated model profiles have no sign-in of their own. Provide the default
/// directory name only to the scoped Eva helper for an approved CLI account.
pub fn helper_profile(service: &str) -> Option<(&'static str, String)> {
    let spec = profile(service)?;
    let path = PathBuf::from(std::env::var_os(spec.base)?).join(spec.suffix);
    path.is_absolute()
        .then_some((spec.key, path.to_str()?.to_owned()))
}

/// Restore the standard profile base only for the matching bundled adapter. On
/// macOS the CLI needs HOME for keychain access even with GH_CONFIG_DIR set.
pub fn forward_profile(service: &str, config: &mut eva_mcp::PluginConfig) {
    if let Some(path) = profile(service).and_then(|spec| std::env::var_os(spec.key)) {
        apply_profile(service, &mut config.transport, PathBuf::from(path));
    }
}

fn apply_profile(service: &str, transport: &mut eva_mcp::TransportConfig, mut path: PathBuf) {
    let eva_mcp::TransportConfig::Stdio {
        command,
        args,
        env,
        secret_env,
    } = transport
    else {
        return;
    };
    let Some(spec) = profile(service) else {
        return;
    };
    if *command != crate::catalog::bundled_command("eva")
        || args.as_slice() != ["mcp", spec.command]
        || !secret_env.is_empty()
        || !path.is_absolute()
        || !path.ends_with(spec.suffix)
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return;
    }
    for _ in std::path::Path::new(spec.suffix).components() {
        path.pop();
    }
    if let Some(base) = path.to_str() {
        env.insert(spec.base.to_string(), base.to_string());
    }
}

pub(crate) fn launcher(name: &str) -> Option<PathBuf> {
    if !matches!(name, "gh" | "ntn") {
        return None;
    }
    let program = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let cwd = std::env::current_dir().ok();
    let eva = std::env::current_exe().ok();
    std::env::split_paths(&std::env::var_os("PATH")?)
        .filter(|dir| {
            dir.is_absolute()
                && (Some(dir) != cwd.as_ref()
                    || Some(dir.as_path()) == eva.as_deref().and_then(|e| e.parent()))
        })
        .filter(|dir| {
            !dir.ends_with("node_modules/.bin")
                && !dir.ends_with(".venv/bin")
                && !dir.ends_with(".venv/Scripts")
        })
        .map(|dir| dir.join(&program))
        .find(|path| PathLookup.exists(&path.to_string_lossy()))
}

pub(crate) fn command(exe: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(exe);
    cmd.env_clear()
        .current_dir(exe.parent().expect("absolute program path"))
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .args(args);
    // The vendor CLI opens its own default profile. Never pass account overrides,
    // credential variables, a pager, project configuration or git settings.
    for key in [
        "HOME",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
        "SYSTEMROOT",
        "TEMP",
        "TMP",
        "TMPDIR",
    ] {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    #[cfg(unix)]
    cmd.env("PATH", "/usr/bin:/bin");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd
}

pub(crate) fn read_json(cmd: Command, deadline: Instant, max_bytes: usize) -> Option<Value> {
    serde_json::from_slice(&read_stdout(cmd, deadline, max_bytes)?).ok()
}

pub(crate) fn read_stdout(mut cmd: Command, deadline: Instant, max_bytes: usize) -> Option<Vec<u8>> {
    if Instant::now() >= deadline {
        return None;
    }
    let mut child = cmd.stdout(Stdio::piped()).spawn().ok()?;
    let pipe = child.stdout.take()?;
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if pipe
            .take((max_bytes + 1) as u64)
            .read_to_end(&mut bytes)
            .is_ok()
            && bytes.len() <= max_bytes
        {
            let _ = send.send(bytes);
        }
    });
    if let Ok(bytes) = receive.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Some(bytes),
                Ok(Some(_)) => return None,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => break,
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn github_cli_profile_applies_only_to_the_scoped_bundled_server() {
        use eva_mcp::TransportConfig;
        let Profile {
            base: base_key,
            suffix,
            ..
        } = profile("github-cli").unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join(suffix);
        let eva = crate::catalog::bundled_command("eva");
        let transport = |program: &str, action: &str| TransportConfig::Stdio {
            command: program.to_string(),
            args: vec!["mcp".to_string(), action.to_string()],
            env: Default::default(),
            secret_env: Default::default(),
        };
        for (service, mut config, profile) in [
            ("github", transport(&eva, "github"), path.clone()),
            ("notion-cli", transport(&eva, "github"), path.clone()),
            ("notion-cli", transport(&eva, "notion"), path.clone()),
            ("github-cli", transport(&eva, "notion"), path.clone()),
            ("eva-browser", transport(&eva, "github"), path.clone()),
            ("github-cli", transport(&eva, "browser"), path.clone()),
            ("github-cli", transport("eva", "github"), path.clone()),
            ("github-cli", transport(&eva, "github"), root.join("custom")),
            (
                "github-cli",
                transport(&eva, "github"),
                PathBuf::from(suffix),
            ),
            (
                "github-cli",
                transport(&eva, "github"),
                root.join("..").join(suffix),
            ),
        ] {
            let before = config.clone();
            apply_profile(service, &mut config, profile);
            assert_eq!(config, before);
        }
        for other in [
            "github",
            "notion",
            "eva-browser",
            "playwright",
            "blender",
            "",
        ] {
            assert!(helper_profile(other).is_none());
        }
        let notion = profile("notion-cli").unwrap();
        let mut reader = transport(&eva, "notion");
        apply_profile("notion-cli", &mut reader, root.join(notion.suffix));
        let TransportConfig::Stdio {
            env, secret_env, ..
        } = reader
        else {
            unreachable!()
        };
        assert!(secret_env.is_empty());
        assert_eq!(env.len(), 1);
        assert_eq!(env[notion.base], root.to_str().unwrap());
        let mut config = transport(&eva, "github");
        apply_profile("github-cli", &mut config, path);
        let TransportConfig::Stdio {
            env, secret_env, ..
        } = config
        else {
            unreachable!()
        };
        assert!(secret_env.is_empty());
        assert_eq!(env.len(), 1);
        assert_eq!(env[base_key], root.to_str().unwrap());
    }
}

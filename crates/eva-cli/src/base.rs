//! Small helpers shared by the terminal agent and the full Eva commands.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use eva_plugins::{HostVault, Vault, VaultError, WithFile};
use serde::Deserialize;

pub(crate) const CONFIG_FILE_NAME: &str = "eva.toml";

pub(crate) const DEFAULT_BIND: &str = "127.0.0.1:4310";

/// Plain-language message shown whenever a model server refuses an unauthenticated request.
#[cfg(feature = "full")]
pub(crate) const SERVER_KEY_REQUIRED_MSG: &str =
    "This model server asks for a key. `eva serve key` shows it.";
#[cfg(not(feature = "full"))]
pub(crate) const SERVER_KEY_REQUIRED_MSG: &str =
    "This model server asks for a key. Give it with EVA_ENDPOINT_KEY.";

/// Shown instead of a yes when a step could not be displayed in full.
pub(crate) const NOT_SHOWN: &str =
    "Eva cannot show all of this step here, so it can only be denied here.";

/// The current user's home folder, matching `eva_setup::RealHost::home_dir`.
pub(crate) fn home_dir() -> PathBuf {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Resolve the data folder (`EVA_HOME` if set, otherwise `<home>/.eva-runtime`).
pub(crate) fn daemon_data_dir(home: &Path) -> PathBuf {
    if let Some(dir) = env::var_os("EVA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    home.join(".eva-runtime")
}

/// Resolve Eva's home/data folder for the current process environment.
pub(crate) fn resolve_eva_home() -> PathBuf {
    daemon_data_dir(&home_dir())
}

/// A text in JSON, or nothing.
pub(crate) fn text<'a>(value: &'a serde_json::Value, key: &str) -> &'a str {
    value.get(key).and_then(serde_json::Value::as_str).map_or("", str::trim)
}

/// The parts that are there, on one line.
pub(crate) fn joined(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(" · ")
}

#[derive(Default, Deserialize)]
struct PartialEvaConfig {
    #[serde(default)]
    server: PartialServerConfig,
}

#[derive(Default, Deserialize)]
struct PartialServerConfig {
    bind: Option<String>,
}

fn bind_port(bind: &str) -> u16 {
    let trimmed = bind.trim();
    if trimmed.is_empty() {
        return 0;
    }
    let port_str = if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((_, after)) = rest.split_once("]:") else {
            return 0;
        };
        after
    } else {
        let Some((_, p)) = trimmed.rsplit_once(':') else {
            return 0;
        };
        p
    };
    port_str.parse::<u16>().unwrap_or(0)
}

/// The port that the settings name, without asking whether Eva would start with them. For the start
/// of a command, which must not wait for another program.
pub(crate) fn written_port(data_dir: &Path) -> u16 {
    #[cfg(feature = "full")]
    let files = [
        data_dir.join(CONFIG_FILE_NAME),
        data_dir.join(eva_doctor::LAST_GOOD_SETTINGS_FILE),
    ];
    #[cfg(not(feature = "full"))]
    let files = [data_dir.join(CONFIG_FILE_NAME)];
    let written = files.iter().find_map(|file| {
        let raw = fs::read_to_string(file).ok()?;
        toml::from_str::<PartialEvaConfig>(&raw).ok()?.server.bind
    });
    bind_port(written.as_deref().unwrap_or(DEFAULT_BIND))
}


/// The store that `eva` and `eva-d` share, with the file behind it that a person agreed to where
/// there is no such store.
pub(crate) struct CliVault(WithFile<HostVault>);

impl CliVault {
    pub(crate) fn open(data_dir: &Path) -> Self {
        Self(WithFile::new(HostVault::open(data_dir), data_dir))
    }
}

impl Vault for CliVault {
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
        self.0.put(service, account, value)
    }

    fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
        self.0.get(service, account)
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
        self.0.delete(service, account)
    }

    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        self.0.has(service, account)
    }
}

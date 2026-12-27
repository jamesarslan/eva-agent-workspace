//! Credential vault trait, in-memory test vault, system keyring vault, owner-only file vault,
//! chained headless-safe vault, and split-secret codec.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod patient;
pub use patient::PatientVault;

use crate::{Error, MAX_STORE, SPLIT_MARK, SPLIT_MAX_PARTS, SPLIT_PART, VAULT_SERVICE};

/// Default filename for the owner-only file-backed fallback vault (never `integrations.json`).
pub const FILE_VAULT_NAME: &str = "plugin-secrets.json";

/// Errors returned by a [`Vault`] implementation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    /// No usable system credential vault is available on this computer.
    Unavailable,
    /// The requested entry does not exist.
    NotFound,
    /// The vault backend refused the operation (never includes secret values).
    Backend(String),
}

/// Abstract secret store keyed by `(service, account)`.
pub trait Vault {
    /// Store a secret value under `(service, account)`.
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError>;

    /// Retrieve a secret value under `(service, account)`, or `Ok(None)` if absent.
    fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError>;

    /// Delete the entry under `(service, account)`.
    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError>;

    /// Check whether an entry exists under `(service, account)` without
    /// returning the secret value to the caller.
    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError>;
}

/// In-memory vault for tests.
///
/// Optional `utf16_limit` enforces the largest single entry in UTF-16LE bytes,
/// matching Windows Credential Manager's 2560-byte limit.
#[derive(Debug, Default)]
pub struct MemoryVault {
    state: Mutex<MemoryVaultState>,
}

#[derive(Debug, Default)]
struct MemoryVaultState {
    items: BTreeMap<(String, String), String>,
    utf16_limit: Option<usize>,
    reads: usize,
}

impl MemoryVault {
    /// Create an empty in-memory vault with no size limit.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create an empty in-memory vault with a maximum entry size in UTF-16LE bytes.
    pub fn with_utf16_limit(limit: usize) -> Self {
        Self {
            state: Mutex::new(MemoryVaultState {
                items: BTreeMap::new(),
                utf16_limit: Some(limit),
                reads: 0,
            }),
        }
    }

    /// Set or clear the UTF-16LE byte limit.
    pub fn set_utf16_limit(&self, limit: Option<usize>) {
        self.state.lock().unwrap().utf16_limit = limit;
    }

    /// Number of `get` calls made against this vault.
    pub fn reads(&self) -> usize {
        self.state.lock().unwrap().reads
    }

    /// Snapshot of stored `(service, account) -> raw_value` entries (for tests).
    pub fn items(&self) -> BTreeMap<(String, String), String> {
        self.state.lock().unwrap().items.clone()
    }

    /// Directly overwrite a raw vault entry (for tamper tests).
    pub fn raw_set(&self, service: &str, account: &str, value: &str) {
        self.state
            .lock()
            .unwrap()
            .items
            .insert((service.to_string(), account.to_string()), value.to_string());
    }

    /// Directly remove a raw vault entry (for missing-part tests).
    pub fn raw_remove(&self, service: &str, account: &str) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .items
            .remove(&(service.to_string(), account.to_string()))
    }
}

impl Vault for MemoryVault {
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
        let mut guard = self.state.lock().unwrap();
        if let Some(limit) = guard.utf16_limit {
            let utf16_bytes = value.encode_utf16().count() * 2;
            if utf16_bytes > limit {
                return Err(VaultError::Backend(
                    "The stored value is larger than this vault accepts.".to_string(),
                ));
            }
        }
        guard
            .items
            .insert((service.to_string(), account.to_string()), value.to_string());
        Ok(())
    }

    fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
        let mut guard = self.state.lock().unwrap();
        guard.reads += 1;
        Ok(guard
            .items
            .get(&(service.to_string(), account.to_string()))
            .cloned())
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
        let mut guard = self.state.lock().unwrap();
        if guard
            .items
            .remove(&(service.to_string(), account.to_string()))
            .is_none()
        {
            return Err(VaultError::NotFound);
        }
        Ok(())
    }

    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        let guard = self.state.lock().unwrap();
        Ok(guard
            .items
            .contains_key(&(service.to_string(), account.to_string())))
    }
}

/// A vault that always reports unavailable (for testing missing system vault behaviour).
#[derive(Debug, Default, Clone, Copy)]
pub struct UnavailableVault;

impl Vault for UnavailableVault {
    fn put(&self, _service: &str, _account: &str, _value: &str) -> Result<(), VaultError> {
        Err(VaultError::Unavailable)
    }

    fn get(&self, _service: &str, _account: &str) -> Result<Option<String>, VaultError> {
        Err(VaultError::Unavailable)
    }

    fn delete(&self, _service: &str, _account: &str) -> Result<(), VaultError> {
        Err(VaultError::Unavailable)
    }

    fn has(&self, _service: &str, _account: &str) -> Result<bool, VaultError> {
        Err(VaultError::Unavailable)
    }
}

/// System credential store backed by the `keyring` crate
/// (Secret Service on Linux, Keychain on macOS, Credential Manager on Windows).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemVault;

impl SystemVault {
    /// Create a handle to the operating system's credential store.
    pub fn new() -> Self {
        Self
    }

    fn map_err(err: keyring::Error) -> VaultError {
        match err {
            keyring::Error::NoEntry => VaultError::NotFound,
            // On Linux this is a store that is locked, or a password window that was closed. Without
            // a store or a bus to reach it, everything fails in the other way.
            #[cfg(target_os = "linux")]
            keyring::Error::NoStorageAccess(why) => VaultError::Backend(format!("locked: {why}")),
            #[cfg(target_os = "linux")]
            keyring::Error::PlatformFailure(_) => VaultError::Unavailable,
            #[cfg(not(target_os = "linux"))]
            keyring::Error::NoStorageAccess(_) => VaultError::Unavailable,
            other => VaultError::Backend(other.to_string()),
        }
    }
}

/// `errSecItemNotFound`.
#[cfg(target_os = "macos")]
const NO_SUCH_ITEM: i32 = -25300;

impl Vault for SystemVault {
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
        let entry = keyring::Entry::new(service, account).map_err(Self::map_err)?;
        entry.set_password(value).map_err(Self::map_err)
    }

    fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
        let entry = keyring::Entry::new(service, account).map_err(Self::map_err)?;
        match entry.get_password() {
            Ok(v) => Ok(Some(v)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(other) => Err(Self::map_err(other)),
        }
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
        let entry = keyring::Entry::new(service, account).map_err(Self::map_err)?;
        entry.delete_credential().map_err(Self::map_err)
    }

    /// macOS asks the person before a program that was updated may read a secret. Looking whether
    /// there is one needs no question, so this reads only its name there.
    #[cfg(target_os = "macos")]
    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        use security_framework::item::{ItemClass, ItemSearchOptions};
        use security_framework::os::macos::keychain::{SecKeychain, SecPreferencesDomain};
        // The codes for "there is no keychain here", as the keyring crate reads them.
        let failed = |e: security_framework::base::Error| match e.code() {
            -25291 | -25292 | -25294 | -25295 => VaultError::Unavailable,
            _ => VaultError::Backend(format!("keychain: {e}")),
        };
        let keychain = SecKeychain::default_for_domain(SecPreferencesDomain::User).map_err(failed)?;
        let found = ItemSearchOptions::new()
            .keychains(&[keychain])
            .class(ItemClass::generic_password())
            .service(service)
            .account(account)
            .load_attributes(true)
            .limit(1)
            .search();
        match found {
            Ok(items) => Ok(!items.is_empty()),
            Err(e) if e.code() == NO_SUCH_ITEM => Ok(false),
            Err(e) => Err(failed(e)),
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        let entry = keyring::Entry::new(service, account).map_err(Self::map_err)?;
        match entry.get_password() {
            Ok(secret) => {
                drop(secret);
                Ok(true)
            }
            Err(keyring::Error::NoEntry) => Ok(false),
            Err(other) => Err(Self::map_err(other)),
        }
    }
}

/// Return `true` when `err` indicates that the OS credential vault is unavailable
/// (for example on headless Linux, SSH sessions without D-Bus, systemd services, or containers).
pub fn is_headless_vault_error(err: &VaultError) -> bool {
    match err {
        VaultError::Unavailable => true,
        VaultError::NotFound => false,
        VaultError::Backend(msg) => {
            let lower = msg.to_ascii_lowercase();
            [
                "dbus",
                "d-bus",
                "zbus",
                "secret service",
                "secret-service",
                "org.freedesktop.secrets",
                "org.freedesktop.dbus",
                "session bus",
                "autolaunch",
                "xdg_runtime_dir",
                "no such file or directory",
                "connection refused",
                "unavailable",
                "no storage",
                "platform secure storage",
                "keyring",
                "keychain",
                "collection",
                "locked",
                "headless",
            ]
            .iter()
            .any(|needle| lower.contains(needle))
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileVaultData {
    version: u32,
    #[serde(default)]
    entries: BTreeMap<String, BTreeMap<String, String>>,
}

impl FileVaultData {
    fn empty() -> Self {
        Self {
            version: 1,
            entries: BTreeMap::new(),
        }
    }
}

/// Owner-only (`0600` on Unix) file-backed credential vault storing secrets in
/// `<data_dir>/plugin-secrets.json` (never inside `integrations.json`).
///
/// Intended as a fallback when no OS credential vault is reachable (headless Linux,
/// SSH sessions without D-Bus, systemd services, or containers).
#[derive(Clone)]
pub struct FileVault {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl fmt::Debug for FileVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileVault")
            .field("path", &self.path)
            .finish()
    }
}

impl FileVault {
    /// Create a file vault backed by `<data_dir>/plugin-secrets.json`.
    pub fn in_dir(data_dir: impl AsRef<Path>) -> Self {
        Self::new(data_dir.as_ref().join(FILE_VAULT_NAME))
    }

    /// Create a file vault backed by an explicit file path.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            lock: Arc::new(Mutex::new(())),
        }
    }

    /// Path to the backing secrets file on disk.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn load_data(&self) -> Result<FileVaultData, VaultError> {
        let file = match File::open(&self.path) {
            Ok(f) => f,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(FileVaultData::empty());
            }
            Err(_) => {
                return Err(VaultError::Backend(
                    "Could not open the local plugin secrets file.".to_string(),
                ));
            }
        };
        let mut raw = Vec::new();
        file.take((MAX_STORE + 1) as u64)
            .read_to_end(&mut raw)
            .map_err(|_| {
                VaultError::Backend("Could not read the local plugin secrets file.".to_string())
            })?;
        if raw.len() > MAX_STORE {
            return Err(VaultError::Backend(
                "The local plugin secrets file exceeds the maximum supported size.".to_string(),
            ));
        }
        let text = std::str::from_utf8(&raw).map_err(|_| {
            VaultError::Backend("The local plugin secrets file is not valid UTF-8.".to_string())
        })?;
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        if text.trim().is_empty() {
            return Ok(FileVaultData::empty());
        }
        let parsed: FileVaultData = serde_json::from_str(text).map_err(|_| {
            VaultError::Backend("The local plugin secrets file is damaged.".to_string())
        })?;
        if parsed.version != 1 {
            return Err(VaultError::Backend(
                "Unsupported local plugin secrets file version.".to_string(),
            ));
        }
        Ok(parsed)
    }

    fn write_data_atomic(&self, data: &FileVaultData) -> Result<(), VaultError> {
        let parent = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        ensure_private_dir(parent)?;

        let suffix = random_hex_16()?;
        let file_name = self
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(FILE_VAULT_NAME);
        let tmp_path = parent.join(format!("{file_name}.tmp.{suffix}"));

        let serialized = serde_json::to_string_pretty(data).map_err(|_| {
            VaultError::Backend("Could not serialize the local plugin secrets file.".to_string())
        })?;

        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }

        let mut f = opts.open(&tmp_path).map_err(|_| {
            VaultError::Backend("Could not create the local plugin secrets file.".to_string())
        })?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600)).is_err() {
                let _ = fs::remove_file(&tmp_path);
                return Err(VaultError::Backend(
                    "Could not restrict permissions on the local plugin secrets file.".to_string(),
                ));
            }
        }

        if f.write_all(serialized.as_bytes()).is_err() || f.sync_all().is_err() {
            drop(f);
            let _ = fs::remove_file(&tmp_path);
            return Err(VaultError::Backend(
                "Could not write the local plugin secrets file.".to_string(),
            ));
        }
        drop(f);

        if fs::rename(&tmp_path, &self.path).is_err() {
            let _ = fs::remove_file(&tmp_path);
            return Err(VaultError::Backend(
                "Could not replace the local plugin secrets file.".to_string(),
            ));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(0o600));
        }

        Ok(())
    }
}

fn ensure_private_dir(dir: &Path) -> Result<(), VaultError> {
    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|_| {
            VaultError::Backend("Could not create the plugin data folder.".to_string())
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
        }
    }
    Ok(())
}

fn random_hex_16() -> Result<String, VaultError> {
    let mut buf = [0u8; 8];
    getrandom::getrandom(&mut buf).map_err(|_| {
        VaultError::Backend("Could not generate a temporary filename.".to_string())
    })?;
    let mut out = String::with_capacity(16);
    for b in buf {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

impl Vault for FileVault {
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = self.load_data()?;
        data.entries
            .entry(service.to_string())
            .or_default()
            .insert(account.to_string(), value.to_string());
        self.write_data_atomic(&data)
    }

    fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let data = self.load_data()?;
        Ok(data
            .entries
            .get(service)
            .and_then(|bucket| bucket.get(account))
            .cloned())
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut data = self.load_data()?;
        let removed = data
            .entries
            .get_mut(service)
            .and_then(|bucket| bucket.remove(account))
            .is_some();
        if !removed {
            return Err(VaultError::NotFound);
        }
        if data
            .entries
            .get(service)
            .is_some_and(BTreeMap::is_empty)
        {
            data.entries.remove(service);
        }
        self.write_data_atomic(&data)
    }

    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let data = self.load_data()?;
        Ok(data
            .entries
            .get(service)
            .is_some_and(|bucket| bucket.contains_key(account)))
    }
}

/// Credential vault for a data folder: the OS keyring in normal runs, or an isolated scratch file
/// `<data_dir>/run/test-vault.json` when `EVA_NO_FIXED_PATHS=1` so tests and scratch instances
/// never touch the computer's real key store and `eva` and `eva-d` share the same keys.
#[derive(Debug, Clone)]
pub enum HostVault {
    System(SystemVault),
    Scratch(PathBuf),
}

static SCRATCH_VAULT_LOCK: Mutex<()> = Mutex::new(());

impl HostVault {
    /// Whether this process uses the isolated scratch vault under `EVA_HOME`.
    pub fn is_scratch() -> bool {
        std::env::var("EVA_NO_FIXED_PATHS").ok().as_deref() == Some("1")
    }

    /// Path of the scratch vault inside `data_dir`.
    pub fn scratch_path(data_dir: impl AsRef<Path>) -> PathBuf {
        data_dir.as_ref().join("run").join("test-vault.json")
    }

    /// Open the vault for `data_dir`, choosing the scratch file when `EVA_NO_FIXED_PATHS=1`.
    pub fn open(data_dir: impl AsRef<Path>) -> Self {
        Self::open_with(data_dir, Self::is_scratch())
    }

    /// Open the vault for `data_dir` with an explicit scratch switch.
    pub fn open_with(data_dir: impl AsRef<Path>, scratch: bool) -> Self {
        if scratch {
            Self::Scratch(Self::scratch_path(data_dir))
        } else {
            Self::System(SystemVault::new())
        }
    }

    fn entry_key(service: &str, account: &str) -> String {
        format!("{service}/{account}")
    }

    fn load_map(path: &Path) -> Result<BTreeMap<String, String>, VaultError> {
        if !path.is_file() {
            return Ok(BTreeMap::new());
        }
        let raw = fs::read_to_string(path).map_err(|e| VaultError::Backend(e.to_string()))?;
        if raw.trim().is_empty() {
            return Ok(BTreeMap::new());
        }
        serde_json::from_str(&raw).map_err(|e| VaultError::Backend(e.to_string()))
    }

    fn save_map(path: &Path, map: &BTreeMap<String, String>) -> Result<(), VaultError> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        ensure_private_dir(parent)?;
        let body =
            serde_json::to_string_pretty(map).map_err(|e| VaultError::Backend(e.to_string()))?;
        let suffix = random_hex_16()?;
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("test-vault.json");
        let tmp = parent.join(format!("{name}.tmp.{suffix}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .map_err(|e| VaultError::Backend(e.to_string()))?;
        if f.write_all(body.as_bytes()).is_err() || f.sync_all().is_err() {
            drop(f);
            let _ = fs::remove_file(&tmp);
            return Err(VaultError::Backend("Could not write the scratch vault file.".into()));
        }
        drop(f);
        if let Err(e) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(VaultError::Backend(e.to_string()));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

impl Vault for HostVault {
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
        match self {
            Self::System(v) => v.put(service, account, value),
            Self::Scratch(path) => {
                let _guard = SCRATCH_VAULT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let mut map = Self::load_map(path)?;
                map.insert(Self::entry_key(service, account), value.to_string());
                Self::save_map(path, &map)
            }
        }
    }

    fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
        match self {
            Self::System(v) => v.get(service, account),
            Self::Scratch(path) => {
                let _guard = SCRATCH_VAULT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let map = Self::load_map(path)?;
                Ok(map.get(&Self::entry_key(service, account)).cloned())
            }
        }
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
        match self {
            Self::System(v) => v.delete(service, account),
            Self::Scratch(path) => {
                let _guard = SCRATCH_VAULT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let mut map = Self::load_map(path)?;
                if map.remove(&Self::entry_key(service, account)).is_none() {
                    return Err(VaultError::NotFound);
                }
                Self::save_map(path, &map)
            }
        }
    }

    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        match self {
            Self::System(v) => v.has(service, account),
            Self::Scratch(path) => {
                let _guard = SCRATCH_VAULT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                let map = Self::load_map(path)?;
                Ok(map.contains_key(&Self::entry_key(service, account)))
            }
        }
    }
}

/// Chained credential vault: tries a primary vault ([`HostVault`] by default) first and falls
/// back transparently to a secondary vault ([`FileVault`] by default) when the primary is
/// unavailable or fails with a headless D-Bus / Secret Service error.
///
/// Lookups (`get` and `has`) check both vaults so secrets saved in either backend remain usable
/// across desktop, SSH, systemd, and container sessions.
#[derive(Debug, Clone)]
pub struct ChainedVault<P = HostVault, F = FileVault> {
    primary: P,
    fallback: F,
}

impl<P, F> ChainedVault<P, F> {
    /// Construct a chained vault with explicit primary and fallback vaults.
    pub fn new(primary: P, fallback: F) -> Self {
        Self { primary, fallback }
    }

    /// Borrow the primary vault.
    pub fn primary(&self) -> &P {
        &self.primary
    }

    /// Borrow the fallback vault.
    pub fn fallback(&self) -> &F {
        &self.fallback
    }
}

impl ChainedVault<HostVault, FileVault> {
    /// Construct the default chained vault for `data_dir`: [`HostVault`] backed by
    /// `<data_dir>/plugin-secrets.json` ([`FileVault`]) when the OS vault is unreachable.
    pub fn for_dir(data_dir: impl AsRef<Path>) -> Self {
        let dir = data_dir.as_ref();
        Self::new(HostVault::open(dir), FileVault::in_dir(dir))
    }
}

impl<P: Vault, F: Vault> Vault for ChainedVault<P, F> {
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
        match self.primary.put(service, account, value) {
            Ok(()) => {
                // Remove any stale fallback copy so subsequent lookups never diverge.
                let _ = self.fallback.delete(service, account);
                Ok(())
            }
            Err(err) if is_headless_vault_error(&err) => {
                self.fallback.put(service, account, value)
            }
            Err(err) => Err(err),
        }
    }

    fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
        match self.primary.get(service, account) {
            Ok(Some(value)) => Ok(Some(value)),
            Ok(None) => self.fallback.get(service, account),
            Err(err) if is_headless_vault_error(&err) => self.fallback.get(service, account),
            Err(err) => Err(err),
        }
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
        let primary_res = self.primary.delete(service, account);
        let fallback_res = self.fallback.delete(service, account);
        match (primary_res, fallback_res) {
            (Ok(()), Ok(())) => Ok(()),
            (Ok(()), Err(VaultError::NotFound)) => Ok(()),
            (Ok(()), Err(e)) if is_headless_vault_error(&e) => Ok(()),
            (Err(VaultError::NotFound), Ok(())) => Ok(()),
            (Err(e), Ok(())) if is_headless_vault_error(&e) => Ok(()),
            (Err(VaultError::NotFound), Err(VaultError::NotFound)) => Err(VaultError::NotFound),
            (Err(e), Err(VaultError::NotFound)) if is_headless_vault_error(&e) => {
                Err(VaultError::NotFound)
            }
            (Err(VaultError::NotFound), Err(e)) if is_headless_vault_error(&e) => {
                Err(VaultError::NotFound)
            }
            (Ok(()), Err(e)) | (Err(VaultError::NotFound), Err(e)) => Err(e),
            (Err(e), _) if is_headless_vault_error(&e) => match self.fallback.has(service, account) {
                Ok(false) => Err(VaultError::NotFound),
                _ => Err(e),
            },
            (Err(e), _) => Err(e),
        }
    }

    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        match self.primary.has(service, account) {
            Ok(true) => Ok(true),
            Ok(false) => self.fallback.has(service, account),
            Err(err) if is_headless_vault_error(&err) => self.fallback.has(service, account),
            Err(err) => Err(err),
        }
    }
}

/// The store of the system, and behind it the owner-only file that a person agreed to when there was
/// no such store. It writes only into the store of the system: the file is a choice, and whoever
/// asked for it writes there ([`FileVault`]). A store that is locked stays an answer of its own.
#[derive(Debug, Clone)]
pub struct WithFile<P = SystemVault> {
    system: P,
    file: FileVault,
}

impl<P> WithFile<P> {
    pub fn new(system: P, data_dir: impl AsRef<Path>) -> Self {
        Self { system, file: FileVault::in_dir(data_dir) }
    }
}

impl<P: Vault> Vault for WithFile<P> {
    fn put(&self, service: &str, account: &str, value: &str) -> Result<(), VaultError> {
        // A key that is in the file stays there when it is replaced.
        if self.file.has(service, account) == Ok(true) {
            return self.file.put(service, account, value);
        }
        self.system.put(service, account, value)
    }

    fn get(&self, service: &str, account: &str) -> Result<Option<String>, VaultError> {
        match self.file.get(service, account) {
            Ok(Some(value)) => Ok(Some(value)),
            // A damaged file keeps nobody from the store of the system.
            in_file => match self.system.get(service, account) {
                Ok(None) => in_file,
                said => said,
            },
        }
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), VaultError> {
        if self.file.has(service, account) == Ok(true) {
            return self.file.delete(service, account);
        }
        self.system.delete(service, account)
    }

    fn has(&self, service: &str, account: &str) -> Result<bool, VaultError> {
        match self.file.has(service, account) {
            Ok(true) => Ok(true),
            in_file => match self.system.has(service, account) {
                Ok(false) => in_file,
                said => said,
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Split-secret codec (UTF-16 code-unit chunking for Windows Credential Manager)
// ---------------------------------------------------------------------------

pub(crate) fn vault_account_key(account_id: &str, slot: &str) -> String {
    format!("integration:{account_id}:{slot}")
}

fn short_digest(value: &str) -> String {
    let hash = Sha256::digest(value.as_bytes());
    let mut out = String::with_capacity(16);
    for byte in &hash[..8] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// Split `value` into chunks of at most [`SPLIT_PART`] UTF-16 code units.
pub fn split_chunks(value: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut units = 0usize;
    for ch in value.chars() {
        let width = ch.len_utf16();
        if units + width > SPLIT_PART {
            parts.push(std::mem::take(&mut current));
            units = 0;
        }
        current.push(ch);
        units += width;
    }
    if !current.is_empty() {
        parts.push(current);
    }
    parts
}

fn parse_split_head(head: &str) -> Result<Option<(usize, String)>, Error> {
    let Some(rest) = head.strip_prefix(SPLIT_MARK) else {
        return Ok(None);
    };
    let Some((count_str, digest)) = rest.split_once(':') else {
        return Err(Error::vault_failed());
    };
    if count_str.is_empty()
        || count_str.len() > 2
        || !count_str.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Error::vault_failed());
    }
    if digest.len() != 16
        || !digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(Error::vault_failed());
    }
    let count: usize = count_str.parse().map_err(|_| Error::vault_failed())?;
    if !(2..=SPLIT_MAX_PARTS).contains(&count) {
        return Err(Error::vault_failed());
    }
    Ok(Some((count, digest.to_string())))
}

fn map_vault_err(err: VaultError) -> Error {
    match err {
        VaultError::Unavailable => Error::no_vault(),
        VaultError::NotFound | VaultError::Backend(_) => Error::vault_failed(),
    }
}

fn forget_entry<V: Vault + ?Sized>(vault: &V, user: &str) -> Result<(), VaultError> {
    if vault.get(VAULT_SERVICE, user)?.is_some() {
        match vault.delete(VAULT_SERVICE, user) {
            Ok(()) | Err(VaultError::NotFound) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Store a secret in `vault`, splitting into UTF-16 chunks if needed and cleaning stale parts.
pub(crate) fn put_secret<V: Vault + ?Sized>(
    vault: &V,
    account_id: &str,
    slot: &str,
    value: &str,
) -> Result<(), Error> {
    let parts = split_chunks(value);
    if parts.len() > SPLIT_MAX_PARTS {
        return Err(Error::validation(
            "This value is too long to keep in the credential vault.",
        ));
    }
    let user = vault_account_key(account_id, slot);
    let old_head = vault.get(VAULT_SERVICE, &user).map_err(map_vault_err)?;
    let old_count = match &old_head {
        Some(h) => match parse_split_head(h) {
            Ok(Some((n, _))) => n,
            Ok(None) => 0,
            Err(_) => SPLIT_MAX_PARTS,
        },
        None => 0,
    };
    if parts.len() == 1 {
        vault
            .put(VAULT_SERVICE, &user, value)
            .map_err(map_vault_err)?;
    } else {
        for (idx, part) in parts.iter().enumerate() {
            let part_key = format!("{user}#{}", idx + 1);
            vault
                .put(VAULT_SERVICE, &part_key, part)
                .map_err(map_vault_err)?;
        }
        let head = format!("{SPLIT_MARK}{}:{}", parts.len(), short_digest(value));
        vault
            .put(VAULT_SERVICE, &user, &head)
            .map_err(map_vault_err)?;
    }

    let first_stale = if parts.len() > 1 { parts.len() + 1 } else { 1 };
    for idx in first_stale..=old_count {
        let part_key = format!("{user}#{idx}");
        forget_entry(vault, &part_key).map_err(map_vault_err)?;
    }
    Ok(())
}

/// Check whether a secret exists in `vault` without returning its value to the caller.
pub(crate) fn has_secret<V: Vault + ?Sized>(
    vault: &V,
    account_id: &str,
    slot: &str,
) -> Result<bool, Error> {
    let user = vault_account_key(account_id, slot);
    vault.has(VAULT_SERVICE, &user).map_err(map_vault_err)
}

/// Read a secret from `vault`, reassembling split chunks and checking the digest.
pub(crate) fn get_secret<V: Vault + ?Sized>(
    vault: &V,
    account_id: &str,
    slot: &str,
) -> Result<Option<String>, Error> {
    let user = vault_account_key(account_id, slot);
    let Some(head) = vault.get(VAULT_SERVICE, &user).map_err(map_vault_err)? else {
        return Ok(None);
    };
    let Some((count, digest)) = parse_split_head(&head)? else {
        return Ok(Some(head));
    };
    let mut joined = String::new();
    for idx in 1..=count {
        let part_key = format!("{user}#{idx}");
        let Some(part) = vault.get(VAULT_SERVICE, &part_key).map_err(map_vault_err)? else {
            return Err(Error::vault_failed());
        };
        joined.push_str(&part);
    }
    if short_digest(&joined) != digest {
        return Err(Error::vault_failed());
    }
    Ok(Some(joined))
}

/// Delete a secret and all of its split parts; returns `false` if the vault refused.
pub(crate) fn delete_secret<V: Vault + ?Sized>(
    vault: &V,
    account_id: &str,
    slot: &str,
) -> bool {
    let user = vault_account_key(account_id, slot);
    let head = match vault.get(VAULT_SERVICE, &user) {
        Ok(h) => h,
        Err(_) => return false,
    };
    let count = match &head {
        Some(h) => match parse_split_head(h) {
            Ok(Some((n, _))) => n,
            Ok(None) => 0,
            Err(_) => SPLIT_MAX_PARTS,
        },
        None => 0,
    };
    for idx in 1..=count {
        let part_key = format!("{user}#{idx}");
        if forget_entry(vault, &part_key).is_err() {
            return false;
        }
    }
    forget_entry(vault, &user).is_ok()
}

#[cfg(test)]
mod host_vault_tests {
    use super::*;

    #[test]
    fn scratch_host_vault_round_trips_and_chains_through_test_vault_file() {
        let dir = tempfile::tempdir().unwrap();
        let direct = HostVault::open_with(dir.path(), true);
        let chained = ChainedVault::new(HostVault::open_with(dir.path(), true), FileVault::in_dir(dir.path()));

        direct.put(VAULT_SERVICE, "lane:demo", "demo-secret-1").unwrap();
        assert!(HostVault::scratch_path(dir.path()).is_file());
        assert_eq!(chained.get(VAULT_SERVICE, "lane:demo").unwrap().as_deref(), Some("demo-secret-1"));
        assert_eq!(chained.has(VAULT_SERVICE, "lane:demo"), Ok(true));

        chained.put(VAULT_SERVICE, "lane:other", "demo-secret-2").unwrap();
        assert_eq!(direct.get(VAULT_SERVICE, "lane:other").unwrap().as_deref(), Some("demo-secret-2"));

        direct.delete(VAULT_SERVICE, "lane:demo").unwrap();
        assert_eq!(chained.get(VAULT_SERVICE, "lane:demo").unwrap(), None);
        assert_eq!(direct.delete(VAULT_SERVICE, "lane:demo"), Err(VaultError::NotFound));
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;

    #[test]
    fn a_locked_vault_is_told_apart_from_a_computer_without_one() {
        let why = || Box::<dyn std::error::Error + Send + Sync>::from("said no");
        assert!(matches!(SystemVault::map_err(keyring::Error::NoStorageAccess(why())), VaultError::Backend(_)));
        assert!(matches!(SystemVault::map_err(keyring::Error::PlatformFailure(why())), VaultError::Unavailable));
    }
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use super::*;

    #[test]
    fn looking_for_a_secret_asks_the_person_nothing() {
        // With questions switched off, macOS answers a read that needs one with an error.
        let _no_questions = security_framework::os::macos::keychain::SecKeychain::disable_user_interaction().unwrap();
        assert_ne!(SystemVault::new().has("Eva test", "no such account"), Ok(true));
    }
}

#[cfg(test)]
mod with_file_tests {
    use super::*;

    #[test]
    fn a_key_in_the_file_is_found_without_a_store_and_the_file_is_never_written_unasked() {
        let dir = tempfile::tempdir().unwrap();
        let none = WithFile::new(UnavailableVault, dir.path());
        assert_eq!(none.put(VAULT_SERVICE, "lane:demo", "demo-key"), Err(VaultError::Unavailable));
        assert_eq!(none.has(VAULT_SERVICE, "lane:demo"), Err(VaultError::Unavailable));
        assert!(!dir.path().join(FILE_VAULT_NAME).exists());
        FileVault::in_dir(dir.path()).put(VAULT_SERVICE, "lane:demo", "demo-key").unwrap();
        assert_eq!(none.get(VAULT_SERVICE, "lane:demo"), Ok(Some("demo-key".into())));
        none.put(VAULT_SERVICE, "lane:demo", "other-key").unwrap();
        assert_eq!(none.get(VAULT_SERVICE, "lane:demo"), Ok(Some("other-key".into())));
        assert_eq!((none.delete(VAULT_SERVICE, "lane:demo"), none.delete(VAULT_SERVICE, "lane:demo")), (Ok(()), Err(VaultError::Unavailable)));

        let both = WithFile::new(MemoryVault::new(), dir.path());
        both.put(VAULT_SERVICE, "lane:demo", "demo-key").unwrap();
        std::fs::write(dir.path().join(FILE_VAULT_NAME), "no store").unwrap();
        assert_eq!(both.get(VAULT_SERVICE, "lane:demo"), Ok(Some("demo-key".into())));
        assert!(matches!(both.get(VAULT_SERVICE, "lane:other"), Err(VaultError::Backend(_))));
        assert_eq!(both.delete(VAULT_SERVICE, "lane:demo"), Ok(()));
    }
}

//! Credential vault trait, in-memory test vault, system keyring vault, and split-secret codec.

use std::collections::BTreeMap;
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::{Error, SPLIT_MARK, SPLIT_MAX_PARTS, SPLIT_PART, VAULT_SERVICE};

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
            keyring::Error::NoStorageAccess(_) => VaultError::Unavailable,
            other => VaultError::Backend(other.to_string()),
        }
    }
}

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

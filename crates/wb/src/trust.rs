//! Per-folder trust store persisted at `<USERPROFILE>/.workbench-cli/trusted-folders.json`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::registry_db::now_utc_iso;
use crate::vault::home_dir;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustRecord {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub trusted_at: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct TrustStoreFile {
    #[serde(default)]
    folders: Vec<TrustRecord>,
}

pub fn trust_store_path() -> PathBuf {
    home_dir().join(".workbench-cli").join("trusted-folders.json")
}

/// Normalize a folder path consistently across Linux and Windows, stripping
/// Windows verbatim prefixes (`\\?\`, `\\?\UNC\`, `//?/`) and trailing slashes.
pub fn normalize_folder_path(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    normalize_path_str(&resolved.to_string_lossy())
}

pub fn normalize_path_str(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    if let Some(unc) = s.strip_prefix("//?/UNC/").or_else(|| s.strip_prefix("//?/unc/")) {
        s = format!("//{unc}");
    } else if let Some(stripped) = s.strip_prefix("//?/") {
        s = stripped.to_string();
    }
    while s.len() > 1 && s.ends_with('/') {
        // Keep root slash for Windows drive roots like "c:/"
        if s.len() == 3 && s.as_bytes()[1] == b':' {
            break;
        }
        s.pop();
    }
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let lower = (bytes[0] as char).to_ascii_lowercase();
        s = format!("{lower}{}", &s[1..]);
    }
    s
}

fn load_store_at(store_path: &Path) -> Result<TrustStoreFile, String> {
    if !store_path.exists() {
        return Ok(TrustStoreFile::default());
    }
    let raw = fs::read_to_string(store_path)
        .map_err(|e| format!("failed reading trust store {}: {e}", store_path.display()))?;
    if raw.trim().is_empty() {
        return Ok(TrustStoreFile::default());
    }
    serde_json::from_str::<TrustStoreFile>(&raw)
        .map_err(|e| format!("failed parsing trust store {}: {e}", store_path.display()))
}

fn save_store_at(store_path: &Path, store: &TrustStoreFile) -> Result<(), String> {
    if let Some(parent) = store_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating trust store dir {}: {e}", parent.display()))?;
    }
    let payload = serde_json::to_string_pretty(store)
        .map_err(|e| format!("failed serializing trust store: {e}"))?;
    fs::write(store_path, format!("{payload}\n"))
        .map_err(|e| format!("failed writing trust store {}: {e}", store_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(store_path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn is_trusted(path: &Path) -> Result<bool, String> {
    is_trusted_at(&trust_store_path(), path)
}

pub fn is_trusted_at(store_path: &Path, path: &Path) -> Result<bool, String> {
    let key = normalize_folder_path(path);
    let store = load_store_at(store_path)?;
    Ok(store
        .folders
        .iter()
        .any(|rec| normalize_path_str(&rec.path) == key))
}

pub fn trust_folder(path: &Path, note: Option<&str>) -> Result<TrustRecord, String> {
    trust_folder_at(&trust_store_path(), path, note)
}

pub fn trust_folder_at(
    store_path: &Path,
    path: &Path,
    note: Option<&str>,
) -> Result<TrustRecord, String> {
    let key = normalize_folder_path(path);
    if key.is_empty() {
        return Err("folder path cannot be empty".into());
    }
    let mut store = load_store_at(store_path)?;
    let clean_note = note
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let record = TrustRecord {
        path: key.clone(),
        note: clean_note,
        trusted_at: now_utc_iso(),
    };
    if let Some(existing) = store
        .folders
        .iter_mut()
        .find(|rec| normalize_path_str(&rec.path) == key)
    {
        *existing = record.clone();
    } else {
        store.folders.push(record.clone());
    }
    store.folders.sort_by(|a, b| a.path.cmp(&b.path));
    save_store_at(store_path, &store)?;
    Ok(record)
}

pub fn revoke_folder(path: &Path) -> Result<bool, String> {
    revoke_folder_at(&trust_store_path(), path)
}

pub fn revoke_folder_at(store_path: &Path, path: &Path) -> Result<bool, String> {
    let key = normalize_folder_path(path);
    let mut store = load_store_at(store_path)?;
    let before = store.folders.len();
    store
        .folders
        .retain(|rec| normalize_path_str(&rec.path) != key);
    let removed = store.folders.len() < before;
    if removed {
        save_store_at(store_path, &store)?;
    }
    Ok(removed)
}

pub fn list_trusted() -> Result<Vec<TrustRecord>, String> {
    list_trusted_at(&trust_store_path())
}

pub fn list_trusted_at(store_path: &Path) -> Result<Vec<TrustRecord>, String> {
    let mut store = load_store_at(store_path)?;
    store.folders.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(store.folders)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn normalizes_windows_verbatim_and_trailing_slashes() {
        assert_eq!(
            normalize_path_str(r"\\?\C:\Users\demo\demo-repo\"),
            "c:/Users/demo/demo-repo"
        );
        assert_eq!(
            normalize_path_str("C:/Users/demo/demo-repo///"),
            "c:/Users/demo/demo-repo"
        );
        assert_eq!(
            normalize_path_str(r"\\?\UNC\server\share\demo-repo\"),
            "//server/share/demo-repo"
        );
        assert_eq!(normalize_path_str("/home/user/demo-repo/"), "/home/user/demo-repo");
    }

    #[test]
    fn trust_list_and_revoke_roundtrip() {
        let tmp = std::env::temp_dir().join(format!("wb-trust-unit-{}", Uuid::new_v4().simple()));
        let repo = tmp.join("demo-repo");
        fs::create_dir_all(&repo).unwrap();
        let store = tmp.join("trusted-folders.json");

        assert!(!is_trusted_at(&store, &repo).unwrap());
        assert!(list_trusted_at(&store).unwrap().is_empty());

        let rec = trust_folder_at(&store, &repo, Some("local dev")).unwrap();
        assert_eq!(rec.note.as_deref(), Some("local dev"));
        assert!(is_trusted_at(&store, &repo).unwrap());
        assert_eq!(list_trusted_at(&store).unwrap().len(), 1);

        assert!(revoke_folder_at(&store, &repo).unwrap());
        assert!(!is_trusted_at(&store, &repo).unwrap());
        assert!(!revoke_folder_at(&store, &repo).unwrap());

        let _ = fs::remove_dir_all(&tmp);
    }
}

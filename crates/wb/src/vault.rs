//! Cross-platform secret vault: Env -> owner-only ~/.workbench-cli/secrets.json -> native Windows Credential Manager.

use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;

pub fn home_dir() -> PathBuf {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn secrets_path() -> PathBuf {
    home_dir().join(".workbench-cli").join("secrets.json")
}

pub fn save_secret(name: &str, value: &str) -> std::io::Result<PathBuf> {
    let path = secrets_path();
    if let Some(p) = path.parent() {
        fs::create_dir_all(p)?;
    }
    let mut map: HashMap<String, String> = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    map.insert(name.to_string(), value.trim().to_string());
    fs::write(&path, serde_json::to_string_pretty(&map).unwrap_or_default())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(path)
}

pub fn load_secret(name: &str) -> Option<String> {
    let raw = fs::read_to_string(secrets_path()).ok()?;
    let map = serde_json::from_str::<HashMap<String, String>>(&raw).ok()?;
    let v = map.get(name)?;
    let t = v.trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

pub fn load_openrouter_key() -> Option<String> {
    if let Ok(v) = env::var("OPENROUTER_API_KEY") {
        let t = v.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Ok(raw) = fs::read_to_string(secrets_path()) {
        if let Ok(map) = serde_json::from_str::<HashMap<String, String>>(&raw) {
            if let Some(v) = map.get("openrouter_api_key") {
                let t = v.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(v) = read_windows_credential("https://openrouter.ai/api/v1@Agent Workbench") {
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn read_windows_credential(target: &str) -> Option<String> {
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    struct CredentialW {
        flags: u32,
        cred_type: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written_low: u32,
        last_written_high: u32,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn CredReadW(target_name: *const u16, cred_type: u32, flags: u32, cred: *mut *mut CredentialW) -> i32;
        fn CredFree(buffer: *mut c_void);
    }

    let wide: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut pcred: *mut CredentialW = ptr::null_mut();
    let ok = unsafe { CredReadW(wide.as_ptr(), 1, 0, &mut pcred) };
    if ok == 0 || pcred.is_null() {
        return None;
    }
    let result = unsafe {
        let cred = &*pcred;
        if cred.credential_blob.is_null() || cred.credential_blob_size == 0 {
            None
        } else {
            let bytes = std::slice::from_raw_parts(cred.credential_blob, cred.credential_blob_size as usize);
            let utf16_units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let s16 = String::from_utf16_lossy(&utf16_units).trim_matches('\0').trim().to_string();
            if s16.starts_with("sk-") {
                Some(s16)
            } else {
                let s8 = String::from_utf8_lossy(bytes).trim_matches('\0').trim().to_string();
                if s8.is_empty() { None } else { Some(s8) }
            }
        }
    };
    unsafe { CredFree(pcred as *mut c_void) };
    result
}

//! Privacy scanner that blocks private host details from entering bundle text files.

use std::path::Path;

use crate::runner::{hostname_via_command, CommandRunner};

/// Host-specific private strings that must never appear in bundle text files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HostPrivacyInfo {
    pub home_paths: Vec<String>,
    pub usernames: Vec<String>,
    pub hostnames: Vec<String>,
}

impl HostPrivacyInfo {
    /// Collect home directory paths, usernames, and hostnames from the current environment.
    pub fn collect(runner: &dyn CommandRunner, cwd: &Path) -> Self {
        let mut info = Self::default();

        for var in ["HOME", "USERPROFILE"] {
            if let Ok(val) = std::env::var(var) {
                let trimmed = val.trim();
                push_unique_non_empty(&mut info.home_paths, trimmed);
                if !trimmed.is_empty() {
                    if let Ok(canon) = std::fs::canonicalize(trimmed) {
                        push_unique_non_empty(&mut info.home_paths, &canon.to_string_lossy());
                    }
                }
            }
        }

        for var in ["USER", "USERNAME", "LOGNAME"] {
            if let Ok(val) = std::env::var(var) {
                let name = val.trim();
                if !is_shared_account_name(name) {
                    push_unique_non_empty(&mut info.usernames, name);
                }
            }
        }

        for var in ["HOSTNAME", "COMPUTERNAME"] {
            if let Ok(val) = std::env::var(var) {
                push_unique_non_empty(&mut info.hostnames, val.trim());
            }
        }
        if let Ok(contents) = std::fs::read_to_string("/etc/hostname") {
            push_unique_non_empty(&mut info.hostnames, contents.trim());
        }
        if info.hostnames.is_empty() {
            if let Some(name) = hostname_via_command(runner, cwd) {
                push_unique_non_empty(&mut info.hostnames, name.trim());
            }
        }

        // Also add the short hostname (before first dot) when an FQDN is present.
        let extras: Vec<String> = info
            .hostnames
            .iter()
            .filter_map(|h| h.split('.').next())
            .filter(|short| !short.is_empty())
            .map(String::from)
            .collect();
        for short in extras {
            push_unique_non_empty(&mut info.hostnames, &short);
        }

        info
    }
}

/// Account names that build services and fresh systems give everyone. They name no person,
/// and several are ordinary words the shipped texts use (the README says "workbench runner"),
/// so looking for them would refuse every bundle built by such an account.
const SHARED_ACCOUNT_NAMES: &[&str] = &[
    "runner",
    "runneradmin",
    "root",
    "user",
    "admin",
    "administrator",
    "ubuntu",
    "ci",
    "nobody",
    "vscode",
    "docker",
];

/// True for an account name that identifies nobody (see [`SHARED_ACCOUNT_NAMES`]).
pub fn is_shared_account_name(name: &str) -> bool {
    SHARED_ACCOUNT_NAMES.iter().any(|shared| shared.eq_ignore_ascii_case(name.trim()))
}

fn push_unique_non_empty(list: &mut Vec<String>, value: &str) {
    if value.is_empty() {
        return;
    }
    if !list.iter().any(|existing| existing.eq_ignore_ascii_case(value)) {
        list.push(value.to_string());
    }
}

/// Scan every `(archive_path, text_content)` pair for private host details.
///
/// Returns `Err` with a clear message identifying the offending file and leak category.
pub fn scan_text_entries<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    info: &HostPrivacyInfo,
) -> Result<(), String> {
    for (path, content) in entries {
        let lower = content.to_ascii_lowercase();

        for home in &info.home_paths {
            if !home.is_empty() && lower.contains(&home.to_ascii_lowercase()) {
                return Err(format!(
                    "Refusing to bundle `{path}`: it contains the building computer's home folder path."
                ));
            }
        }

        for user in &info.usernames {
            if !user.is_empty() && contains_term(&lower, &user.to_ascii_lowercase()) {
                return Err(format!(
                    "Refusing to bundle `{path}`: it contains the building computer's user name."
                ));
            }
        }

        for host in &info.hostnames {
            if !host.is_empty() && contains_term(&lower, &host.to_ascii_lowercase()) {
                return Err(format!(
                    "Refusing to bundle `{path}`: it contains the building computer's host name."
                ));
            }
        }
    }
    Ok(())
}

/// Scan every `(archive_path, raw_bytes)` binary pair for the building computer's home folder path.
///
/// Returns `Err` identifying the offending binary if any spelling of the home path appears.
pub fn scan_binary_entries<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    info: &HostPrivacyInfo,
) -> Result<(), String> {
    for (path, bytes) in entries {
        for home in &info.home_paths {
            if home.is_empty() {
                continue;
            }
            if bytes_contain_subslice(bytes, home.as_bytes()) {
                return Err(format!(
                    "Refusing to bundle `{path}`: the compiled binary still contains the building computer's home folder path."
                ));
            }
        }
    }
    Ok(())
}

fn bytes_contain_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    let first = needle[0];
    let last_start = haystack.len() - needle.len();
    let mut i = 0;
    while i <= last_start {
        if let Some(rel) = haystack[i..=last_start].iter().position(|&b| b == first) {
            let pos = i + rel;
            if &haystack[pos..pos + needle.len()] == needle {
                return true;
            }
            i = pos + 1;
        } else {
            break;
        }
    }
    false
}

/// Match `needle` in `haystack`: for short identifiers (< 4 chars) require word boundaries
/// so common English words aren't false-flagged; otherwise match any substring.
fn contains_term(haystack: &str, needle: &str) -> bool {
    if needle.len() >= 4 {
        return haystack.contains(needle);
    }
    let bytes = haystack.as_bytes();
    let nlen = needle.len();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(needle) {
        let abs = start + pos;
        let left_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let right_idx = abs + nlen;
        let right_ok = right_idx == bytes.len() || !bytes[right_idx].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

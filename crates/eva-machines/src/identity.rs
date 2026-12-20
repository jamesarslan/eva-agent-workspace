use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};

use crate::host::{CommandError, MachineHost};
use crate::remote::{LastCheck, RemoteOs};
use crate::{MachineError, Machines, NO_SSH, PQ_KEX_ALGORITHMS, PQ_KEX_OPTION};

const WIN_QUOTES: &[char] = &['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'];

/// Validate an SSH config alias or `user@hostname` target.
///
/// Matches the Python reference regex:
/// `(?:[a-zA-Z0-9_][\w.-]*@)?[a-zA-Z0-9][\w.-]*`
pub fn target(value: &str) -> Result<&str, MachineError> {
    if is_valid_target(value) {
        Ok(value)
    } else {
        Err(MachineError::Message(
            "Use an SSH config alias or user@hostname.".to_string(),
        ))
    }
}

fn is_valid_target(value: &str) -> bool {
    let host_part = match value.split_once('@') {
        Some((user, host)) => {
            if !is_valid_segment(user, true) {
                return false;
            }
            host
        }
        None => value,
    };
    is_valid_segment(host_part, false)
}

fn is_valid_segment(segment: &str, allow_leading_underscore: bool) -> bool {
    let mut chars = segment.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let first_ok = first.is_ascii_alphanumeric() || (allow_leading_underscore && first == '_');
    if !first_ok {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Validate an SSH port number (1 to 65535).
pub fn validate_port(port: u16) -> Result<u16, MachineError> {
    if port == 0 {
        return Err(MachineError::Message(
            "Choose an SSH port from 1 to 65535.".to_string(),
        ));
    }
    Ok(port)
}

/// Summary of a saved machine combining `machines.json` and `machine-systems.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineSummary {
    pub label: String,
    pub target: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<RemoteOs>,
    #[serde(default)]
    pub require_pq_kex: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<LastCheck>,
}

/// Summary of what `Machines::remove` deleted for a saved machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveReport {
    pub label: String,
    pub target: String,
    pub forwards_stopped: usize,
    pub stale_forwards_removed: usize,
}

/// Result of removing a saved machine with best-effort remote SSH key revocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveOutcome {
    pub removed_locally: bool,
    pub remote_key_revoked: bool,
    pub warning: Option<String>,
    pub report: RemoveReport,
}

/// Deterministic comment tag attached to an Eva-managed SSH public key.
pub fn machine_key_tag(id: &str) -> String {
    format!("eva-machine:{id}")
}

/// Return `public_key` normalized to a single line ending with the
/// deterministic `eva-machine:<id>` comment tag.
pub fn tag_public_key(public_key: &str, id: &str) -> String {
    let trimmed = public_key.trim();
    let tag = machine_key_tag(id);
    let mut parts = trimmed.split_whitespace();
    match (parts.next(), parts.next()) {
        (Some(key_type), Some(key_data)) => format!("{key_type} {key_data} {tag}"),
        _ => {
            if trimmed.is_empty() {
                tag
            } else if trimmed.contains(&tag) {
                trimmed.to_string()
            } else {
                format!("{trimmed} {tag}")
            }
        }
    }
}

/// Build a safe POSIX shell command that removes only lines matching
/// `public_key` or the deterministic `eva-machine:<id>` tag from
/// `~/.ssh/authorized_keys`, using an atomic temp file (`mktemp` + `chmod 600`
/// + `mv -f`) and leaving all other authorized keys untouched.
pub fn posix_revoke_key_command(public_key: Option<&str>, id: &str) -> String {
    let tag = machine_key_tag(id);
    let quoted_tag = shlex_quote(&tag);
    let key_filter = match public_key.map(str::trim).filter(|s| !s.is_empty()) {
        Some(key) => {
            let quoted_key = shlex_quote(key);
            format!("-e {quoted_key} -e {quoted_tag}")
        }
        None => format!("-e {quoted_tag}"),
    };
    format!(
        "umask 077; ak=\"$HOME/.ssh/authorized_keys\"; [ -f \"$ak\" ] || exit 0; tmp=\"$(mktemp \"$HOME/.ssh/authorized_keys.eva.XXXXXX\")\" || exit 1; (grep -vF {key_filter} \"$ak\" > \"$tmp\" || [ $? -eq 1 ]) && chmod 600 \"$tmp\" && mv -f \"$tmp\" \"$ak\" || {{ rm -f \"$tmp\"; exit 1; }}"
    )
}

/// First 16 lowercase hex characters of SHA-256 of the validated target.
pub fn identifier(host: &str) -> Result<String, MachineError> {
    let valid = target(host)?;
    Ok(sha256_prefix16(valid.as_bytes()))
}

pub(crate) fn sha256_prefix16(bytes: &[u8]) -> String {
    let hash = digest(&SHA256, bytes);
    let mut out = String::with_capacity(16);
    for byte in &hash.as_ref()[..8] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// POSIX single-quote escaping matching Python's `shlex.quote`.
pub fn shlex_quote(text: &str) -> String {
    if text.is_empty() {
        return "''".to_string();
    }
    let safe = text.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'_' | b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-')
    });
    if safe {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if ch == '\'' {
            out.push_str("'\"'\"'");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// PowerShell single-quoted literal escaping all quote characters PowerShell recognizes.
pub fn win_quote(text: &str) -> Result<String, MachineError> {
    if text.chars().any(|c| (c as u32) < 32) {
        return Err(MachineError::Message("Use a single-line value.".to_string()));
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('\'');
    for ch in text.chars() {
        if WIN_QUOTES.contains(&ch) {
            out.push(ch);
        }
        out.push(ch);
    }
    out.push('\'');
    Ok(out)
}

/// Base64 UTF-16LE encoding for `powershell -EncodedCommand`.
pub fn win_encoded(script: &str) -> String {
    let mut utf16le = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        utf16le.extend_from_slice(&unit.to_le_bytes());
    }
    B64.encode(utf16le)
}

/// Windows PowerShell script that adds a public key to `authorized_keys` (or
/// `administrators_authorized_keys` for administrators).
pub fn win_pairing_script(public_key: &str) -> Result<String, MachineError> {
    let lines = [
        format!("$key = {}", win_quote(public_key)?),
        "$groups = [Security.Principal.WindowsIdentity]::GetCurrent().Groups | ForEach-Object { $_.Value }".to_string(),
        "if ($groups -contains 'S-1-5-32-544') { $file = Join-Path $env:ProgramData 'ssh\\administrators_authorized_keys' } else { $file = Join-Path $HOME '.ssh\\authorized_keys' }".to_string(),
        "New-Item -ItemType Directory -Force -Path (Split-Path $file) | Out-Null".to_string(),
        "$have = @(); if (Test-Path -LiteralPath $file) { $have = @(Get-Content -LiteralPath $file) }".to_string(),
        "if ($have -notcontains $key) { Add-Content -LiteralPath $file -Value $key -Encoding ascii }".to_string(),
        "Write-Host ('The Eva key is in ' + $file)".to_string(),
    ];
    Ok(lines.join("\n"))
}

/// Windows pairing command line using `powershell -EncodedCommand`.
pub fn win_pairing_line(public_key: &str) -> Result<String, MachineError> {
    let script = win_pairing_script(public_key)?;
    Ok(format!(
        "powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}",
        win_encoded(&script)
    ))
}

/// Plain-language explanation of an SSH or remote command failure, matching
/// the Python reference wording verbatim.
pub fn explain(host: &str, code: i32, stderr: &str) -> String {
    // OpenSSH 10.1+ prefixes its own key-exchange notice with "** " on every
    // connection to an older server.
    let filtered: Vec<&str> = stderr
        .lines()
        .filter(|line| !line.starts_with("** "))
        .collect();
    let text = filtered.join("\n");
    let text = text.trim();

    if code != 255 {
        if code == 127
            || text.contains("command not found")
            || text.contains("python3: not found")
        {
            return format!(
                "python3 was not found on {host}; install Python 3.8 or newer there, then retry."
            );
        }
        if text.contains("xcode-select") {
            return format!(
                "python3 is not installed on {host}; run xcode-select --install on that Mac, then retry."
            );
        }
        if text.contains("SyntaxError") {
            return format!(
                "The python3 on {host} is older than 3.8; install Python 3.8 or newer there, then retry."
            );
        }
        if !text.is_empty() {
            return tail_chars(text, 650).to_string();
        }
        return format!(
            "The command on {host} failed without a message; use Check connection, then retry."
        );
    }

    let forwarding = format!(
        "SSH could not open the local forward for {host}; close other SSH sessions that forward ports for this host, then retry."
    );
    let silent = format!(
        "{host} did not answer; check that it is switched on and reachable from this network, then retry."
    );
    let patterns: [(&str, String); 11] = [
        (
            "REMOTE HOST IDENTIFICATION HAS CHANGED",
            format!("The host key of {host} has changed; if that machine was reinstalled, remove its old line from your known_hosts file and pair again."),
        ),
        (
            "Host key verification failed",
            format!("This computer has not accepted the host key of {host} yet; use Pair through SSH once, then retry."),
        ),
        (
            "Too many authentication failures",
            format!("{host} closed the login after too many keys were offered; add IdentitiesOnly yes for this host to your SSH config, then retry."),
        ),
        (
            "Permission denied (",
            format!("{host} refused the login; pair this machine again, then retry."),
        ),
        (
            "Could not resolve hostname",
            format!("The name {host} could not be found; check the SSH alias or host name, then retry."),
        ),
        (
            "Connection refused",
            format!("{host} refused the SSH connection; check that its SSH server is running, then retry."),
        ),
        ("Address already in use", forwarding.clone()),
        ("Could not request local forwarding", forwarding),
        ("timed out", silent.clone()),
        ("No route to host", silent.clone()),
        ("Network is unreachable", silent),
    ];

    for (needle, message) in patterns {
        if text.contains(needle) {
            return message;
        }
    }

    let last = text
        .lines()
        .last()
        .map(|l| head_chars(l.trim(), 300))
        .unwrap_or("");
    if last.is_empty() {
        format!("SSH to {host} failed; check pairing, the host key and the SSH port, then retry.")
    } else {
        format!(
            "SSH to {host} failed ({last}); check pairing, the host key and the SSH port, then retry."
        )
    }
}

/// Extract the negotiated key exchange algorithm from `ssh -v` stderr output
/// (e.g., `debug1: kex: algorithm: mlkem768x25519-sha256`).
pub fn parse_kex_algorithm(stderr: &str) -> Option<String> {
    let mut found = None;
    for line in stderr.lines() {
        if let Some((_, rest)) = line.split_once("kex: algorithm:") {
            if let Some(alg) = rest.split_whitespace().next() {
                if !alg.is_empty() {
                    found = Some(alg.to_string());
                }
            }
        }
    }
    found
}

/// Return `true` if `algorithm` is a supported post-quantum hybrid KEX.
pub fn is_pq_kex(algorithm: &str) -> bool {
    PQ_KEX_ALGORITHMS.contains(&algorithm)
}

pub(crate) fn head_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

pub(crate) fn tail_chars(s: &str, max_chars: usize) -> &str {
    let count = s.chars().count();
    if count <= max_chars {
        return s;
    }
    let skip = count - max_chars;
    match s.char_indices().nth(skip) {
        Some((idx, _)) => &s[idx..],
        None => s,
    }
}

impl<H: MachineHost> Machines<H> {
    pub(crate) fn hosts_path(&self) -> PathBuf {
        self.data_dir.join("machines.json")
    }

    /// Return saved machine labels (`host -> label`) from `machines.json`.
    pub fn labels(&self) -> BTreeMap<String, String> {
        let Ok(bytes) = self.host.read_file(&self.hosts_path()) else {
            return BTreeMap::new();
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    /// Add an SSH alias or user@host from the setup form. Never overwrite a
    /// prior label or silently replace an unreadable machine list.
    pub fn add_new(&self, label: &str, host: &str) -> Result<(), MachineError> {
        static EDIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = EDIT.lock().unwrap_or_else(|e| e.into_inner());
        let host = target(host.trim())?;
        let label = label.trim();
        if label.is_empty()
            || label.len() > 80
            || !label.starts_with(|c: char| c.is_ascii_alphanumeric())
            || !label.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            || host.len() > 255
            || [host, label].iter().any(|v| v.eq_ignore_ascii_case("local"))
        {
            return Err(MachineError::Message(
                "Choose a short name using letters, numbers, dots, dashes or underscores. Local is reserved.".into(),
            ));
        }
        let path = self.hosts_path();
        let unreadable = || MachineError::Message("Could not read the saved computers.".into());
        let mut rows: BTreeMap<String, String> = match self.host.read_file(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| unreadable())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
            Err(_) => return Err(unreadable()),
        };
        if rows.keys().chain(rows.values()).any(|s| {
            s.eq_ignore_ascii_case(label) || s.eq_ignore_ascii_case(host)
        }) {
            return Err(MachineError::Message("That name or SSH address is already saved.".into()));
        }
        rows.insert(host.into(), label.into());
        let bytes = serde_json::to_vec_pretty(&rows).map_err(|_| unreadable())?;
        self.host.write_file_atomic(&path, &bytes)
            .map_err(|_| MachineError::Message("Could not save this computer.".into()))
    }

    /// Save a machine label for `host` (trimmed, validated; label truncated to
    /// 80 characters, falling back to `host` if blank).
    pub fn save(&self, label: &str, host: &str) -> Result<String, MachineError> {
        let clean = target(host.trim())?.to_string();
        let mut rows = self.labels();
        let trimmed_label = head_chars(label.trim(), 80);
        let value = if trimmed_label.is_empty() {
            clean.clone()
        } else {
            trimmed_label.to_string()
        };
        rows.insert(clean.clone(), value);
        let json = serde_json::to_vec_pretty(&rows)
            .map_err(|e| MachineError::Message(e.to_string()))?;
        self.host
            .write_file_atomic(&self.hosts_path(), &json)
            .map_err(|e| MachineError::Message(e.to_string()))?;
        Ok(clean)
    }

    /// Save a machine label for `host` along with an optional SSH port (1 to 65535).
    ///
    /// Pass `None` for SSH config aliases or hosts using the default port.
    pub fn save_with_port(
        &self,
        label: &str,
        host: &str,
        port: Option<u16>,
    ) -> Result<String, MachineError> {
        let valid_port = port.map(validate_port).transpose()?;
        let clean = self.save(label, host)?;
        if valid_port.is_some() || self.system(&clean).is_some() {
            self.mutate_system(&clean, false, |rec| {
                rec.port = valid_port;
            })?;
        }
        Ok(clean)
    }

    /// Remove a saved machine, stopping any Eva-owned forwards for it first and
    /// deleting only Eva's own records and per-machine key under `data_dir`.
    ///
    /// Never touches the user's own `~/.ssh` configuration, keys, or `known_hosts`.
    pub fn remove(&self, host: &str) -> Result<RemoveReport, MachineError> {
        let clean = target(host.trim())?.to_string();
        let mut labels = self.labels();
        let Some(label) = labels.remove(&clean) else {
            return Err(MachineError::Message(format!(
                "No saved machine for '{clean}'."
            )));
        };

        let mut forwards_stopped = 0usize;
        let mut stale_forwards_removed = 0usize;
        let id = identifier(&clean)?;
        let folder = self.data_dir.join("ssh").join(id);
        if let Ok(paths) = self.host.list_tunnel_files(&folder) {
            for path in paths {
                let rec = self.load_tunnel(&path);
                if let Some(proc) = self.owned_tunnel(&rec) {
                    self.host.end_pid(proc.pid, Duration::from_secs(3));
                    forwards_stopped += 1;
                } else if rec.pid.is_some() || rec.port.is_some() {
                    stale_forwards_removed += 1;
                }
                let _ = self.host.remove_file(&path);
                let _ = self.host.remove_file(&path.with_extension("log"));
            }
        }
        let key = folder.join("workbench_ed25519");
        let _ = self.host.remove_file(&key);
        let _ = self.host.remove_file(&key.with_extension("pub"));

        let mut links = self.links();
        let had_links = links.values().any(|l| l.host == clean);
        if had_links {
            links.retain(|_, l| l.host != clean);
            let json = serde_json::to_vec_pretty(&links)
                .map_err(|e| MachineError::Message(e.to_string()))?;
            self.host
                .write_file_atomic(&self.links_path(), &json)
                .map_err(|e| MachineError::Message(e.to_string()))?;
        }

        let labels_json = serde_json::to_vec_pretty(&labels)
            .map_err(|e| MachineError::Message(e.to_string()))?;
        self.host
            .write_file_atomic(&self.hosts_path(), &labels_json)
            .map_err(|e| MachineError::Message(e.to_string()))?;

        let mut systems = self.systems();
        if systems.remove(&clean).is_some() {
            let sys_json = serde_json::to_vec_pretty(&systems)
                .map_err(|e| MachineError::Message(e.to_string()))?;
            self.host
                .write_file_atomic(&self.systems_path(), &sys_json)
                .map_err(|e| MachineError::Message(e.to_string()))?;
        }

        Ok(RemoveReport {
            label,
            target: clean,
            forwards_stopped,
            stale_forwards_removed,
        })
    }

    /// Attempt to revoke Eva's per-machine public key from `~/.ssh/authorized_keys`
    /// on the remote host without touching any other authorized keys.
    ///
    /// Runs over the injected `MachineHost` command runner (`ssh_run_raw`) so
    /// unit tests verify revocation completely offline.
    pub fn revoke_remote_key(&self, host: &str) -> Result<bool, MachineError> {
        let clean = target(host.trim())?;
        let id = identifier(clean)?;
        let pub_path = self
            .data_dir
            .join("ssh")
            .join(&id)
            .join("workbench_ed25519.pub");
        let pub_key = self
            .host
            .read_file(&pub_path)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).trim().to_string())
            .filter(|s| !s.is_empty());
        let cmd = posix_revoke_key_command(pub_key.as_deref(), &id);
        self.ssh_run_raw(clean, &[&cmd], None, 15, false)?;
        Ok(true)
    }

    /// Remove a saved machine locally after attempting to revoke its SSH key on
    /// the remote host.
    ///
    /// If the remote host is offline or revocation fails, local removal still
    /// succeeds and `RemoveOutcome::warning` explains why the remote key could
    /// not be revoked.
    pub fn remove_with_revoke(&self, host: &str) -> Result<RemoveOutcome, MachineError> {
        let clean = target(host.trim())?.to_string();
        if !self.labels().contains_key(&clean) {
            return Err(MachineError::Message(format!(
                "No saved machine for '{clean}'."
            )));
        }
        let (remote_key_revoked, warning) = match self.revoke_remote_key(&clean) {
            Ok(revoked) => (revoked, None),
            Err(err) => (
                false,
                Some(format!(
                    "Removed '{clean}' locally, but could not revoke its SSH key on the remote host: {err}"
                )),
            ),
        };
        let report = self.remove(&clean)?;
        Ok(RemoveOutcome {
            removed_locally: true,
            remote_key_revoked,
            warning,
            report,
        })
    }

    /// List all saved machines with their optional port, OS metadata, and last
    /// check details, sorted by label (case-insensitive) then target.
    pub fn list(&self) -> Vec<MachineSummary> {
        let labels = self.labels();
        let systems = self.systems();
        let mut out: Vec<MachineSummary> = labels
            .into_iter()
            .map(|(target, label)| {
                let sys = systems.get(&target);
                MachineSummary {
                    label,
                    target,
                    port: sys.and_then(|s| s.port),
                    os: sys.and_then(|s| s.os),
                    require_pq_kex: sys.map(|s| s.require_pq_kex).unwrap_or(false),
                    checked: sys.and_then(|s| s.checked),
                    last_check: sys.and_then(|s| s.last_check.clone()),
                }
            })
            .collect();
        out.sort_by(|a, b| {
            (a.label.to_lowercase(), a.target.as_str())
                .cmp(&(b.label.to_lowercase(), b.target.as_str()))
        });
        out
    }

    /// Return the per-machine SSH private key path, creating its private
    /// directory (`0700` on Unix) if needed.
    pub fn identity(&self, host: &str) -> Result<PathBuf, MachineError> {
        let id = identifier(host)?;
        let dir = self.data_dir.join("ssh").join(id);
        self.host
            .ensure_private_dir(&dir)
            .map_err(|e| MachineError::Message(e.to_string()))?;
        Ok(dir.join("workbench_ed25519"))
    }

    /// Build the OpenSSH argument list for `host`.
    ///
    /// When `require_pq_kex` is enabled for `host`, appends
    /// `-o KexAlgorithms=mlkem768x25519-sha256,sntrup761x25519-sha512`.
    pub fn ssh_args(&self, host: &str, interactive: bool) -> Result<Vec<String>, MachineError> {
        self.ssh_args_inner(host, interactive, true)
    }

    /// Build the non-interactive OpenSSH argument list for `host` without
    /// creating anything on disk.
    ///
    /// Carries the same options as `ssh_args(host, false)`, including
    /// `-i <key>` when Eva's own key for `host` exists. Unlike `ssh_args`, it
    /// never creates the per-machine key directory, so a read-only listing can
    /// call it for every saved machine.
    pub fn batch_ssh_argv(&self, host: &str) -> Result<Vec<String>, MachineError> {
        self.ssh_args_inner(target(host)?, false, false)
    }

    pub(crate) fn ssh_args_inner(
        &self,
        host: &str,
        interactive: bool,
        create_dir: bool,
    ) -> Result<Vec<String>, MachineError> {
        let key = if create_dir {
            self.identity(host)?
        } else {
            let id = identifier(host)?;
            self.data_dir
                .join("ssh")
                .join(id)
                .join("workbench_ed25519")
        };
        let mut args = vec![
            "ssh".to_string(),
            "-o".to_string(),
            "ConnectTimeout=7".to_string(),
            "-o".to_string(),
            "ServerAliveInterval=20".to_string(),
        ];
        if !interactive {
            args.extend([
                "-o".to_string(),
                "BatchMode=yes".to_string(),
                "-o".to_string(),
                "StrictHostKeyChecking=yes".to_string(),
            ]);
        }
        if self.require_pq_kex(host) {
            args.extend(["-o".to_string(), PQ_KEX_OPTION.to_string()]);
        }
        if let Some(port) = self.port(host) {
            args.extend(["-p".to_string(), port.to_string()]);
        }
        if self.host.file_exists(&key) {
            args.extend(["-i".to_string(), key.to_string_lossy().into_owned()]);
        }
        Ok(args)
    }

    /// Ensure the per-machine Ed25519 key exists (generating it via
    /// `ssh-keygen` if absent) and return the pairing command line for the
    /// remote machine (POSIX `authorized_keys` one-liner or Windows PowerShell
    /// `-EncodedCommand`).
    pub fn pairing_line(&self, host: &str) -> Result<String, MachineError> {
        let key = self.identity(host)?;
        if !self.host.file_exists(&key) {
            let parent_name = key
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("");
            let argv = vec![
                "ssh-keygen".to_string(),
                "-q".to_string(),
                "-t".to_string(),
                "ed25519".to_string(),
                "-N".to_string(),
                String::new(),
                "-C".to_string(),
                format!("eva-{parent_name}"),
                "-f".to_string(),
                key.to_string_lossy().into_owned(),
            ];
            let out = self
                .host
                .run_command(&argv, None, Duration::from_secs(30))
                .map_err(|err| match err {
                    CommandError::NotFound => MachineError::Message(NO_SSH.to_string()),
                    CommandError::Timeout => {
                        MachineError::Message("ssh-keygen timed out.".to_string())
                    }
                    CommandError::Io(msg) => MachineError::Message(msg),
                })?;
            if out.exit_code != 0 {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(MachineError::Message(if err.is_empty() {
                    format!("ssh-keygen exited with code {}", out.exit_code)
                } else {
                    err
                }));
            }
        }
        let pub_path = key.with_extension("pub");
        let pub_bytes = self
            .host
            .read_file(&pub_path)
            .map_err(|e| MachineError::Message(e.to_string()))?;
        let pub_key = String::from_utf8_lossy(&pub_bytes).trim().to_string();
        if self.windows(host) {
            return win_pairing_line(&pub_key);
        }
        let quoted = shlex_quote(&pub_key);
        Ok(format!(
            "umask 077; mkdir -p ~/.ssh && touch ~/.ssh/authorized_keys && (grep -qxF {quoted} ~/.ssh/authorized_keys || {{ [ -z \"$(tail -c1 ~/.ssh/authorized_keys)\" ] || echo >> ~/.ssh/authorized_keys; printf '%s\\n' {quoted} >> ~/.ssh/authorized_keys; }})"
        ))
    }
}

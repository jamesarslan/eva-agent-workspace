use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};

use crate::address::usable_label;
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

/// One change of the list of computers at a time.
static EDIT: std::sync::Mutex<()> = std::sync::Mutex::new(());

const NAME_RULE: &str = "Choose a short name using letters, numbers, dots, dashes or underscores. Local is reserved.";

/// Validate an SSH port number (1 to 65535).
pub fn validate_port(port: u16) -> Result<u16, MachineError> {
    if port == 0 {
        return Err(MachineError::Message(
            "Choose an SSH port from 1 to 65535.".to_string(),
        ));
    }
    Ok(port)
}

/// Summary of a saved computer combining `machines.json` and `machine-systems.json`.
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

/// Summary of what `Machines::remove` deleted for a saved computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveReport {
    pub label: String,
    pub target: String,
    pub forwards_stopped: usize,
    pub stale_forwards_removed: usize,
}

/// Result of removing a saved computer with best-effort remote SSH key revocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveOutcome {
    pub removed_locally: bool,
    pub remote_key_revoked: bool,
    pub warning: Option<String>,
    pub report: RemoveReport,
}

/// Clean a computer name for an SSH key remark: ASCII letters, digits and dashes,
/// at most 32 characters, or `None` when nothing usable remains.
pub fn clean_key_name(raw: &str) -> Option<String> {
    let first = raw.trim().split('.').next().unwrap_or("");
    let mut out = String::new();
    let mut dash = false;
    for ch in first.chars() {
        if ch.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(ch);
        } else if !out.is_empty() {
            dash = true;
        }
    }
    if out.len() > 32 {
        out.truncate(32);
    }
    while out.ends_with('-') {
        out.pop();
    }
    (!out.is_empty()).then_some(out)
}

/// Deterministic comment remark attached to an Eva-managed SSH public key:
/// `eva-<id>-<name>` when this computer's name is known, else `eva-<id>`.
pub fn machine_key_tag(id: &str, computer: Option<&str>) -> String {
    match computer.and_then(clean_key_name) {
        Some(name) => format!("eva-{id}-{name}"),
        None => format!("eva-{id}"),
    }
}

/// A remark that belongs only to this computer for target `id`. Returns `None`
/// when this computer's name is unknown, because `eva-<id>` is shared by every
/// computer that saves the same address.
fn own_key_tag(id: &str, computer: Option<&str>) -> Option<String> {
    computer.and_then(clean_key_name).map(|name| format!("eva-{id}-{name}"))
}

/// Return `public_key` normalized to a single line ending with Eva's remark for
/// `id` and `computer`.
pub fn tag_public_key(public_key: &str, id: &str, computer: Option<&str>) -> String {
    let trimmed = public_key.trim();
    let tag = machine_key_tag(id, computer);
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

/// Whether `key_type` matches an OpenSSH public key algorithm name accepted by `POSIX_AWK_PARSE`.
fn is_ssh_key_type(key_type: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "ssh-",
        "ecdsa-sha2-",
        "sk-ssh-",
        "sk-ecdsa-sha2-",
        "rsa-sha2-",
    ];
    PREFIXES.iter().any(|&prefix| {
        matches!(
            key_type.strip_prefix(prefix),
            Some(rest)
                if !rest.is_empty()
                    && rest.bytes().all(|b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'@' | b'.' | b'_' | b'-')
                    })
        )
    })
}

/// Parse the key type and base64 key body of a plain public key line (two words, not a comment).
fn split_key(line: &str) -> Option<(&str, &str)> {
    let mut parts = line.split_whitespace();
    let key_type = parts.next()?;
    if key_type.starts_with('#') {
        return None;
    }
    let key_data = parts.next()?;
    Some((key_type, key_data))
}

/// Validate a single-line plain SSH public key for pairing, returning `(trimmed_line, key_only)`.
fn parse_pairing_key(public_key: &str) -> Result<(&str, String), MachineError> {
    let invalid = || MachineError::Message("Invalid SSH public key.".to_string());
    if public_key.chars().any(|c| (c as u32) < 32 || c == '\x7f') {
        return Err(invalid());
    }
    let trimmed = public_key.trim();
    let (key_type, key_data) = split_key(trimmed).ok_or_else(invalid)?;
    if !is_ssh_key_type(key_type) || !key_data.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(invalid());
    }
    Ok((trimmed, format!("{key_type} {key_data}")))
}

/// The two words of a public key line that are the key. What follows is only a remark, and the
/// computer that writes the line can choose another one. Returns empty when `line` is not a valid
/// two-word key.
fn only_key(line: &str) -> String {
    split_key(line)
        .map(|(key_type, key_data)| format!("{key_type} {key_data}"))
        .unwrap_or_default()
}

/// POSIX `awk` helper that parses an OpenSSH `authorized_keys` line into `kt` (key type),
/// `kd` (key body), and `cm` (trimmed remark), skipping comments and optional quoted options.
/// Written without `!`, `\\`, or `\"` so pasted scripts stay safe in `tcsh` and `fish`.
const POSIX_AWK_PARSE: &str = r##"function parse(s, n,i,c,q,e,tok,p){kt="";kd="";cm="";sub(/\r$/,"",s);sub(/^[ \t]+/,"",s);if(s==""||substr(s,1,1)=="#")return 0;n=length(s);q=0;e=0;for(i=1;i<=n;i++){c=substr(s,i,1);if(q){if(e)e=0;else if(c==sprintf("%c",92))e=1;else if(c==sprintf("%c",34))q=0}else if(c==sprintf("%c",34))q=1;else if(c==" "||c=="\t")break}if(q)return 0;tok=substr(s,1,i-1);s=substr(s,i);sub(/^[ \t]+/,"",s);if(tok~/^(ssh-|ecdsa-sha2-|sk-ssh-|sk-ecdsa-sha2-|rsa-sha2-)[A-Za-z0-9@._-]+$/){kt=tok}else{if(s=="")return 0;p=index(s," ");i=index(s,"\t");if(i>0&&(p==0||i<p))p=i;if(p==0)return 0;kt=substr(s,1,p-1);if((kt~/^(ssh-|ecdsa-sha2-|sk-ssh-|sk-ecdsa-sha2-|rsa-sha2-)[A-Za-z0-9@._-]+$/)==0)return 0;s=substr(s,p);sub(/^[ \t]+/,"",s)}if(s=="")return 0;p=index(s," ");i=index(s,"\t");if(i>0&&(p==0||i<p))p=i;if(p==0){kd=s;cm=""}else{kd=substr(s,1,p-1);cm=substr(s,p);sub(/^[ \t]+/,"",cm);sub(/[ \t]+$/,"",cm)}return (length(kt)>0&&length(kd)>0)}"##;

/// POSIX `awk` regex matching an Eva-managed key remark (`eva-<id>-<name>`, `eva-<id>`, or
/// `eva-machine:<id>`), written without `{m,n}` intervals for compatibility with `mawk`.
const POSIX_AWK_EVA_RE: &str =
    r"(^|[ \t])eva-([0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]*(-[A-Za-z0-9-]+)?|machine:[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]*)$";

/// The last 12 signs of an OpenSSH public key's base64 body (before its comment),
/// identifying this computer's key uniquely in `authorized_keys`.
pub fn public_key_tail(public_key: &str) -> Option<String> {
    let key_data = public_key.split_whitespace().nth(1)?;
    let tail = tail_chars(key_data, 12);
    (!tail.is_empty()).then(|| tail.to_string())
}

fn key_left_message(public_key: Option<&str>, id: &str, computer: Option<&str>, windows: bool) -> String {
    let file = if windows {
        r".ssh\authorized_keys, or for an administrator from C:\ProgramData\ssh\administrators_authorized_keys"
    } else {
        ".ssh/authorized_keys"
    };
    let which = match public_key.and_then(public_key_tail) {
        Some(tail) => format!("the line with the key ending in {tail}"),
        None => match computer.and_then(clean_key_name) {
            Some(name) => format!("the line that ends in eva-{id}-{name} (or eva-{id} for an older key)"),
            None => format!("the line that ends in eva-{id}"),
        },
    };
    format!("Eva could not take its key off that computer. To do it there, delete {which} from {file}.")
}

/// Resolve the exact match criterion for revoking this computer's key.
///
/// When `public_key` is `Some`, only that parsed key (`<type> <data>`) is accepted; a malformed
/// `Some` fails closed `(empty, empty)` rather than guessing a tag. When `public_key` is `None`,
/// only a remark unique to this computer (`eva-<id>-<name>`) is used.
fn revoke_selector(
    public_key: Option<&str>,
    id: &str,
    computer: Option<&str>,
) -> (String, String) {
    match public_key {
        Some(raw) => (only_key(raw), String::new()),
        None => (String::new(), own_key_tag(id, computer).unwrap_or_default()),
    }
}

/// Build a safe POSIX shell command that removes only this computer's key from
/// `~/.ssh/authorized_keys` and removes `~/.ssh/authorized_keys.before-eva` when
/// no Eva key remains and every line of the copy is still in the list.
///
/// When `public_key` is known, only the parsed key fields decide (case-sensitive,
/// never matching comments or options); otherwise only an unambiguous exact remark
/// belonging to this computer (`eva-<id>-<name>`) is matched. Does not rewrite the
/// file without a match, and fails closed if the key list or backup is a link or
/// cannot be read.
pub fn posix_revoke_key_command(
    public_key: Option<&str>,
    id: &str,
    computer: Option<&str>,
) -> String {
    let (key, tag) = revoke_selector(public_key, id, computer);
    let filter = if !key.is_empty() || !tag.is_empty() {
        let filter_prog = format!(
            "{POSIX_AWK_PARSE} BEGIN{{k=ENVIRON[\"EVA_K\"];t=ENVIRON[\"EVA_T\"]}} {{hit=0;if(parse($0)){{if(length(k)>0){{if(kt\" \"kd==k)hit=1}}else if(length(t)>0){{if(cm==t){{hit=1;if(seen[kt\" \"kd]++==0)u++}}}}}}if(hit)m++;else print}} END{{if(length(t)>0&&u>1)exit 43;if(m==0)exit 42}}"
        );
        format!(
            "tmp=\"$(mktemp \"$dir/authorized_keys.eva.XXXXXX\")\" || exit 1; rc=0; EVA_K={} EVA_T={} awk {} \"$ak\" > \"$tmp\" || rc=$?; if [ \"$rc\" -eq 0 ]; then chmod 600 \"$tmp\" && mv -f \"$tmp\" \"$ak\" || {{ rm -f -- \"$dir/authorized_keys.eva.${{tmp##*.}}\"; exit 1; }}; elif [ \"$rc\" -eq 42 ]; then rm -f -- \"$dir/authorized_keys.eva.${{tmp##*.}}\"; else rm -f -- \"$dir/authorized_keys.eva.${{tmp##*.}}\"; exit 1; fi; ",
            shlex_quote(&key),
            shlex_quote(&tag),
            shlex_quote(&filter_prog),
        )
    } else {
        String::new()
    };
    let check_prog = format!(
        "{POSIX_AWK_PARSE} BEGIN{{ak=ENVIRON[\"EVA_AK\"]}} FILENAME==ak{{have[$0]=1;if(parse($0)&&cm~/{POSIX_AWK_EVA_RE}/)eva=1;next}} {{if($0 in have)next;miss=1}} END{{if(eva||miss)exit 42}}"
    );
    format!(
        "umask 077; dir=\"$HOME/.ssh\"; [ -L \"$dir\" ] && exit 1; [ -e \"$dir\" ] || exit 0; [ -d \"$dir\" ] || exit 1; ak=\"$dir/authorized_keys\"; copy=\"$dir/authorized_keys.before-eva\"; [ -L \"$ak\" ] && exit 1; [ -e \"$ak\" ] || exit 0; [ -f \"$ak\" ] && [ -r \"$ak\" ] || exit 1; [ -L \"$copy\" ] && exit 1; if [ -e \"$copy\" ]; then [ -f \"$copy\" ] || exit 1; fi; {filter}if [ -L \"$copy\" ]; then exit 1; elif [ -e \"$copy\" ]; then [ -f \"$copy\" ] && [ -r \"$copy\" ] || exit 1; rc=0; EVA_AK=\"$ak\" awk {} \"$ak\" \"$copy\" || rc=$?; if [ \"$rc\" -eq 0 ]; then rm -f -- \"$copy\"; elif [ \"$rc\" -eq 42 ]; then chmod go-rwx \"$copy\"; else exit 1; fi; fi",
        shlex_quote(&check_prog),
    )
}

/// The key of the other computer that the person said yes to, in Eva's own folder for it. The
/// person's own list in `~/.ssh` stays as it is.
pub(crate) const KNOWN_HOSTS: &str = "known_hosts";

/// A path as ssh reads it in an option.
pub(crate) fn quoted_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    format!("\"{}\"", if cfg!(windows) { text.replace('\\', "/") } else { text.into_owned() })
}

/// Trust this file as well as the lists ssh reads anyway.
pub(crate) fn also_known(file: &Path) -> [String; 2] {
    let system = if cfg!(windows) {
        "__PROGRAMDATA__/ssh/ssh_known_hosts"
    } else {
        "/etc/ssh/ssh_known_hosts /etc/ssh/ssh_known_hosts2"
    };
    ["-o".into(), format!("GlobalKnownHostsFile={system} {}", quoted_path(file))]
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

/// Where OpenSSH on Windows looks for keys. For an administrator that is one file for all of them.
pub const WIN_KEY_FILE: &str = "$groups = [Security.Principal.WindowsIdentity]::GetCurrent().Groups | ForEach-Object { $_.Value }
$admin = $groups -contains 'S-1-5-32-544'
if ($admin) { $file = Join-Path $env:ProgramData 'ssh\\administrators_authorized_keys' } else { $file = Join-Path $HOME '.ssh\\authorized_keys' }";

/// Windows PowerShell script that adds a public key to `authorized_keys` (or
/// `administrators_authorized_keys` for administrators). Every other line and the rights of the
/// file stay as they are, and a copy of the file is made first with the same rights from the
/// moment it exists. A loose copy left by an earlier Eva is tightened too. Only a file that is
/// new gets rights: sshd ignores the one of the administrators unless only they and the system
/// can open it. Groups are given by number, because their names differ between languages.
///
/// In a window without the rights of an administrator, sshd would never read the file that can be
/// written there. Then nothing is changed and the window says what to do.
pub fn win_pairing_script(public_key: &str) -> Result<String, MachineError> {
    win_add_script(public_key, WIN_KEY_FILE)
}

pub(crate) fn win_add_script(public_key: &str, key_file: &str) -> Result<String, MachineError> {
    let (key, _) = parse_pairing_key(public_key)?;
    Ok(format!(
        "$ErrorActionPreference = 'Stop'
$key = {}
$same = ($key -split '\\s+',3)[0,1] -join ' '
{key_file}
if (-not $admin -and ((whoami /groups) -match 'S-1-5-32-544')) {{ Write-Host 'Nothing was changed. Open PowerShell as administrator and paste the line there.'; exit 5 }}
New-Item -ItemType Directory -Force -Path (Split-Path $file) | Out-Null
$bad = [IO.FileAttributes]::ReparsePoint -bor [IO.FileAttributes]::Directory
function Check-KeyFile($path) {{
$item = Get-Item -LiteralPath $path -Force -EA 0
if ($item.Attributes -band $bad) {{ throw 'Link' }}
$item
}}
$copy = $file + '.before-eva'
$ci = Check-KeyFile $copy
$new = -not (Check-KeyFile $file)
$gap = ''; $has = $false
if (-not $new) {{
$b = [IO.File]::ReadAllBytes($file)
if ($b.Length -and $b[-1] -ne 10) {{ $gap = \"`r`n\" }}
foreach ($line in [IO.File]::ReadLines($file)) {{
if (($line -cmatch '{WIN_KEY_LINE_RE}') -and (($Matches[1]+' '+$Matches[2]) -ceq $same)) {{ $has = $true; break }}
}}
}}
if (-not $has) {{
if (-not $new -and -not $ci) {{
$s = (Get-Acl -LiteralPath $file).GetSecurityDescriptorSddlForm('Access')
$a = [Security.AccessControl.FileSecurity]::new()
$a.SetSecurityDescriptorSddlForm($s, 'Access')
$fs = [IO.FileStream]::new($copy, [IO.FileMode]::CreateNew, [Security.AccessControl.FileSystemRights]::Write, [IO.FileShare]::None, 4096, [IO.FileOptions]::None, $a)
try {{ $fs.Write($b, 0, $b.Length) }} finally {{ $fs.Dispose() }}
}}
Add-Content -LiteralPath $file -Value ($gap + $key) -Encoding ascii
}}
if ($new -and $admin) {{ icacls $file /inheritance:r /grant '*S-1-5-32-544:F' /grant '*S-1-5-18:F' | Out-Null }}
if (Check-KeyFile $copy) {{
$s = (Get-Acl -LiteralPath $file).GetSecurityDescriptorSddlForm('Access'); $c = Get-Acl -LiteralPath $copy
if ($c.GetSecurityDescriptorSddlForm('Access') -cne $s) {{ $c.SetSecurityDescriptorSddlForm($s, 'Access'); Set-Acl -LiteralPath $copy -AclObject $c }}
}}
Write-Host ('The Eva key is in ' + $file)",
        win_quote(key)?
    ))
}

/// .NET regex parsing an OpenSSH `authorized_keys` line into `(1: key_type, 2: key_data,
/// 3: trimmed_comment)`, skipping `#` comments and optional quoted OpenSSH options.
const WIN_KEY_LINE_RE: &str = r#"^[ \t]*(?!#)(?:(?!(?:ssh-|ecdsa-sha2-|sk-ssh-|sk-ecdsa-sha2-|rsa-sha2-)[A-Za-z0-9@._-]+[ \t])(?:[^ \t"]|"(?:\\.|[^"\\])*")+[ \t]+)?((?:ssh-|ecdsa-sha2-|sk-ssh-|sk-ecdsa-sha2-|rsa-sha2-)[A-Za-z0-9@._-]+)[ \t]+([^ \t]+)(?:[ \t]+(.*?))?[ \t]*$"#;

/// Windows PowerShell 5.1 script that takes Eva's key out again. Reads and writes UTF-8 without
/// BOM so non-ASCII remarks are kept, matches key data and remarks case-sensitively only in their
/// parsed fields, skips rewriting when nothing matches, and fails closed on links, ambiguity, or
/// read errors. The file keeps its own rights because it is written in place. When no Eva key
/// remains and every line of `.before-eva` is still in the file, `.before-eva` is removed;
/// otherwise its rights are matched to the file.
pub fn win_revoke_script(
    public_key: Option<&str>,
    id: &str,
    computer: Option<&str>,
    key_file: &str,
) -> Result<String, MachineError> {
    let (key, tag) = revoke_selector(public_key, id, computer);
    Ok(format!(
        "$ErrorActionPreference = 'Stop'
$key = {}
$tag = {}
{key_file}
$bad = [IO.FileAttributes]::ReparsePoint -bor [IO.FileAttributes]::Directory
function Test-KeyFile($path) {{
try {{ $item = Get-Item -LiteralPath $path -Force -ErrorAction Stop }}
catch [System.Management.Automation.ItemNotFoundException] {{ exit 0 }}
if ($item.Attributes -band $bad) {{ throw 'Link' }}
}}
Test-KeyFile $file
$u = [Text.UTF8Encoding]::new($false, $true)
$have = [IO.File]::ReadAllLines($file, $u)
$kl = '{WIN_KEY_LINE_RE}'
$keep = [Collections.Generic.List[string]]::new()
$seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
$matched = 0
foreach ($line in $have) {{
$hit = $false
if (($key -or $tag) -and ($line -cmatch $kl)) {{
$kd = $Matches[1] + ' ' + $Matches[2]; $cm = [string]$Matches[3]
if ($key) {{ if ($kd -ceq $key) {{ $hit = $true }} }} elseif ($cm -ceq $tag) {{ $hit = $true; [void]$seen.Add($kd) }}
}}
if ($hit) {{ $matched++ }} else {{ $keep.Add($line) }}
}}
if ($tag -and $seen.Count -gt 1) {{ throw 'Ambiguous' }}
if ($matched -gt 0) {{ [IO.File]::WriteAllLines($file, [string[]]$keep.ToArray(), [Text.UTF8Encoding]::new($false)) }}
$copy = $file + '.before-eva'
Test-KeyFile $copy
$eva = '(^|[ \\t])eva-([0-9a-f]{{4,}}(-[A-Za-z0-9-]+)?|machine:[0-9a-f]{{4,}})$'
$hasEva = $false
foreach ($line in $keep) {{ if (($line -cmatch $kl) -and ([string]$Matches[3] -cmatch $eva)) {{ $hasEva = $true; break }} }}
$all = $true
if (-not $hasEva) {{
$set = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
foreach ($line in $keep) {{ [void]$set.Add($line) }}
foreach ($line in [IO.File]::ReadAllLines($copy, $u)) {{ if (-not $set.Contains($line)) {{ $all = $false; break }} }}
}}
if (-not $hasEva -and $all) {{ Remove-Item -LiteralPath $copy -Force }} else {{
$s = (Get-Acl -LiteralPath $file).GetSecurityDescriptorSddlForm('Access'); $c = Get-Acl -LiteralPath $copy
if ($c.GetSecurityDescriptorSddlForm('Access') -cne $s) {{ $c.SetSecurityDescriptorSddlForm($s, 'Access'); Set-Acl -LiteralPath $copy -AclObject $c }}
}}",
        win_quote(&key)?,
        win_quote(&tag)?
    ))
}

/// Windows pairing command line using `powershell -EncodedCommand`.
pub fn win_pairing_line(public_key: &str) -> Result<String, MachineError> {
    Ok(win_encoded_command(&win_pairing_script(public_key)?))
}

pub(crate) fn win_encoded_command(script: &str) -> String {
    format!("powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand {}", win_encoded(script))
}

/// The command that adds a public key for this user on Linux or macOS, once. The list as it was
/// before Eva stays beside it: a copy that is there is never written over.
///
/// Fails closed before touching any path if `~/.ssh`, `authorized_keys`, or `.before-eva` is a
/// symbolic link (including dangling links) or a non-regular special file. Avoids touching
/// `authorized_keys` on no-op, matches parsed key fields (including lines with OpenSSH options),
/// creates `.before-eva` privately via `mktemp` without loose intermediate permissions, and uses
/// no `!` characters so pasted lines stay compatible with `tcsh`, `fish`, and POSIX `sh`.
pub(crate) fn posix_pairing_line(public_key: &str) -> Result<String, MachineError> {
    let (trimmed, key_only) = parse_pairing_key(public_key)?;
    let quoted = shlex_quote(trimmed);
    let same = shlex_quote(&key_only);
    let has_prog = format!(
        "{POSIX_AWK_PARSE} BEGIN{{k=ENVIRON[\"EVA_K\"];found=0}} {{if(parse($0)&&kt\" \"kd==k){{found=1;exit 0}}}} END{{if(found==0)exit 42}}"
    );
    let has_prog = shlex_quote(&has_prog);
    // Two keys can arrive at the same moment, so the private backup gets its final name atomically.
    Ok(format!(
        "(umask 077; dir=\"$HOME/.ssh\"; [ -L \"$dir\" ] && exit 1; if [ -e \"$dir\" ]; then [ -d \"$dir\" ] || exit 1; else mkdir -p \"$dir\" || exit 1; [ -L \"$dir\" ] && exit 1; [ -d \"$dir\" ] || exit 1; fi; ak=\"$dir/authorized_keys\"; copy=\"$dir/authorized_keys.before-eva\"; [ -L \"$ak\" ] && exit 1; [ -L \"$copy\" ] && exit 1; if [ -e \"$ak\" ]; then [ -f \"$ak\" ] && [ -r \"$ak\" ] || exit 1; fi; if [ -e \"$copy\" ]; then [ -f \"$copy\" ] || exit 1; fi; has=0; if [ -f \"$ak\" ]; then rc=0; EVA_K={same} awk {has_prog} \"$ak\" || rc=$?; if [ \"$rc\" -eq 0 ]; then has=1; elif [ \"$rc\" -eq 42 ]; then has=0; else exit 1; fi; fi; if [ \"$has\" -eq 1 ]; then [ -L \"$copy\" ] && exit 1; if [ -e \"$copy\" ]; then [ -f \"$copy\" ] && chmod go-rwx \"$copy\" || exit 1; fi; exit 0; fi; if [ -e \"$ak\" ]; then [ -w \"$ak\" ] || exit 1; fi; if [ -e \"$copy\" ]; then [ -L \"$copy\" ] && exit 1; [ -f \"$copy\" ] && chmod go-rwx \"$copy\" || exit 1; elif [ -s \"$ak\" ]; then tmp=\"$(mktemp \"$dir/authorized_keys.before-eva.XXXXXX\")\" || exit 1; trap 'rm -f -- \"$tmp\"' EXIT; trap 'rm -f -- \"$tmp\"; exit 1' HUP INT TERM; chmod 600 \"$tmp\" && cat -- \"$ak\" > \"$tmp\" || exit 1; if ln \"$tmp\" \"$copy\" 2>/dev/null; then :; elif [ -L \"$copy\" ]; then exit 1; elif [ -f \"$copy\" ]; then chmod go-rwx \"$copy\" || exit 1; else (set -C; cat -- \"$tmp\" > \"$copy\") 2>/dev/null || {{ [ -L \"$copy\" ] && exit 1; [ -f \"$copy\" ] && chmod go-rwx \"$copy\" || exit 1; }}; fi; rm -f -- \"$tmp\"; trap - EXIT HUP INT TERM; fi; [ -L \"$ak\" ] && exit 1; if [ -s \"$ak\" ]; then [ -f \"$ak\" ] || exit 1; last=\"$(tail -c1 \"$ak\")\" || exit 1; if [ -z \"$last\" ]; then printf '%s\\n' {quoted} >> \"$ak\" || exit 1; else printf '\\n%s\\n' {quoted} >> \"$ak\" || exit 1; fi; else printf '%s\\n' {quoted} >> \"$ak\" || exit 1; fi)"
    ))
}

/// What a person pastes on the other computer.
pub(crate) struct Pasted<'a> {
    pub key: &'a str,
    /// The account that this computer signs in to.
    pub user: &'a str,
    /// What this computer is called there.
    pub here: &'a str,
    /// The kind of the key that the other computer shows, `ed25519`.
    pub kind: &'a str,
}

impl Pasted<'_> {
    /// Said when the key is in the list of another account than the one Eva signs in to.
    fn other_account(&self) -> [String; 2] {
        let Self { user, here, .. } = self;
        ["The key is in the account ".into(), format!(" now, but {here} signs in as {user}. Save this computer on {here} again with the right user name.")]
    }

    /// The line. It adds the key, shows the key of that computer, and says whether that was all.
    pub fn line(&self, windows: bool) -> Result<String, MachineError> {
        let (Self { key, user, here, kind }, [before, after]) = (self, self.other_account());
        let done = format!("Done. Go back to {here}.");
        if windows {
            return Ok(win_encoded_command(&format!(
                "{}
Write-Host 'The key of this computer:'
ssh-keygen -lf (Join-Path $env:ProgramData 'ssh\\ssh_host_{kind}_key.pub')
if ($env:USERNAME -eq {}) {{ Write-Host {} }} else {{ Write-Host ({} + $env:USERNAME + {}) }}",
                win_pairing_script(key)?, win_quote(user)?, win_quote(&done)?, win_quote(&before)?, win_quote(&after)?
            )));
        }
        Ok(for_any_shell(&format!(
            "if {{ {}; }}; then echo The key of this computer:; ssh-keygen -lf /etc/ssh/ssh_host_{kind}_key.pub; if [ \"$(id -un)\" = {} ]; then echo {}; else echo {}\"$(id -un)\"{}; fi; else echo The key could not be written. Nothing else was changed.; exit 1; fi",
            posix_pairing_line(key)?, shlex_quote(user), shlex_quote(&done), shlex_quote(&before), shlex_quote(&after)
        )))
    }
}

/// People sign in to fish or csh as well. Only `sh` reads these lines.
pub(crate) fn for_any_shell(line: &str) -> String {
    format!("sh -c {}", shlex_quote(line))
}

/// Plain-language explanation of an SSH or remote command failure, matching
/// the Python reference wording verbatim.
pub fn explain(host: &str, code: i32, stderr: &str) -> String {
    let early = crate::cause::before_the_key(stderr);
    let stderr = crate::cause::words_of(stderr, code == 255);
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

    if early {
        return format!(
            "{host} ended the connection before its key could be checked, so it can be another computer; check the address, then retry."
        );
    }

    let forwarding = format!(
        "SSH could not open the local forward for {host}; close other SSH sessions that forward ports for this host, then retry."
    );
    let silent = format!(
        "{host} did not answer; check that it is switched on and reachable from this network, then retry."
    );
    let patterns: [(&str, String); 12] = [
        (
            crate::cause::PAUSED,
            format!("{host} takes no connections from this computer for a moment, because sign-ins failed; wait a minute, then retry."),
        ),
        (
            "REMOTE HOST IDENTIFICATION HAS CHANGED",
            format!("{host} shows another key than before; it may be another computer or a new installation. Choose Sign in again under Computers to see what to do."),
        ),
        (
            "Host key verification failed",
            format!("Eva has not seen the key of {host} before; choose Sign in again under Computers, then retry."),
        ),
        (
            "Too many authentication failures",
            format!("{host} refused the sign-in after too many keys; choose Sign in again under Computers, then retry."),
        ),
        (
            "Permission denied (",
            format!("{host} refused the sign-in; choose Sign in again under Computers, then retry."),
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
        format!("SSH to {host} failed; check the address, the SSH port and the sign-in, then retry.")
    } else {
        format!(
            "SSH to {host} failed ({last}); check the address, the SSH port and the sign-in, then retry."
        )
    }
}

/// Extract the negotiated key exchange algorithm from `ssh -v` stderr output
/// (e.g., `debug1: kex: algorithm: mlkem768x25519-sha256`).
pub fn parse_kex_algorithm(stderr: &str) -> Option<String> {
    let mut found = None;
    for line in crate::cause::own_words(stderr).lines() {
        if let Some(rest) = line.trim().strip_prefix("debug1: kex: algorithm:") {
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

    /// Return saved computer labels (`host -> label`) from `machines.json`.
    pub fn labels(&self) -> BTreeMap<String, String> {
        let Ok(bytes) = self.host.read_file(&self.hosts_path()) else {
            return BTreeMap::new();
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    /// Whether a computer could be saved under this name and address.
    pub fn free(&self, label: &str, host: &str) -> Result<(), MachineError> {
        self.rows_with(label, host).map(|_| ())
    }

    /// The saved computers and this new one.
    fn rows_with(&self, label: &str, host: &str) -> Result<BTreeMap<String, String>, MachineError> {
        let host = target(host.trim())?;
        let label = label.trim();
        if !usable_label(label) || host.len() > 255 || host.eq_ignore_ascii_case("local") {
            return Err(MachineError::Message(NAME_RULE.into()));
        }
        let mut rows = self.saved_rows()?;
        if let Some((_, name)) = rows.iter().find(|(h, _)| h.eq_ignore_ascii_case(host)) {
            return Err(MachineError::Message(format!("This address is saved already, as {name}.")));
        }
        let taken = |s: &String| s.eq_ignore_ascii_case(label) || s.eq_ignore_ascii_case(host);
        if let Some((there, name)) = rows.iter().find(|(h, l)| taken(h) || taken(l)) {
            return Err(MachineError::Message(format!(
                "{name} is saved already, as {there}. If this is its new address, remove {name} first and add it again. Otherwise choose another name."
            )));
        }
        self.no_nickname(label, host)?;
        rows.insert(host.into(), label.into());
        Ok(rows)
    }

    /// A name that two computers have means neither of them.
    fn no_nickname(&self, label: &str, host: &str) -> Result<(), MachineError> {
        let (names, same) = (self.labels(), |name: &String| name.to_lowercase() == label.to_lowercase());
        let taken = self.systems().into_iter().find(|(other, r)| other != host && r.nicknames.iter().any(same));
        match taken.and_then(|(other, _)| names.get(&other).cloned()) {
            Some(other) => Err(MachineError::Message(format!("{other} has the nickname \"{label}\" already. Choose another name."))),
            None => Ok(()),
        }
    }

    /// Unlike `labels`, a list that cannot be read is an error, so nobody writes over it.
    fn saved_rows(&self) -> Result<BTreeMap<String, String>, MachineError> {
        let unreadable = || MachineError::Message("Could not read the saved computers.".into());
        match self.host.read_file(&self.hosts_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| unreadable()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(_) => Err(unreadable()),
        }
    }

    fn write_rows(&self, rows: &BTreeMap<String, String>) -> Result<(), MachineError> {
        let failed = || MachineError::Message("Could not save this computer.".into());
        let bytes = serde_json::to_vec_pretty(rows).map_err(|_| failed())?;
        self.host.write_file_atomic(&self.hosts_path(), &bytes).map_err(|_| failed())
    }

    /// Add an SSH alias or user@host from the setup form. Never overwrite a
    /// prior label or silently replace an unreadable machine list.
    pub fn add_new(&self, label: &str, host: &str) -> Result<(), MachineError> {
        let _guard = EDIT.lock().unwrap_or_else(|e| e.into_inner());
        self.write_rows(&self.rows_with(label, host)?)
    }

    /// Give a saved computer another name.
    pub fn rename(&self, host: &str, label: &str) -> Result<(), MachineError> {
        let _guard = EDIT.lock().unwrap_or_else(|e| e.into_inner());
        let label = label.trim();
        if !usable_label(label) {
            return Err(MachineError::Message(NAME_RULE.into()));
        }
        let mut rows = self.saved_rows()?;
        if !rows.contains_key(host) {
            return Err(MachineError::Message("That computer is no longer saved.".into()));
        }
        if rows.iter().any(|(h, l)| h != host && (l.eq_ignore_ascii_case(label) || h.eq_ignore_ascii_case(label))) {
            return Err(MachineError::Message("Another computer already has that name.".into()));
        }
        self.no_nickname(label, host)?;
        rows.insert(host.into(), label.into());
        self.write_rows(&rows)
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

    /// Remove a saved computer, stopping any Eva-owned forwards for it first and
    /// deleting only Eva's own records and per-machine key under `data_dir`.
    ///
    /// Never touches the user's own `~/.ssh` configuration, keys, or `known_hosts`.
    pub fn remove(&self, host: &str) -> Result<RemoveReport, MachineError> {
        let clean = target(host.trim())?.to_string();
        let Some(label) = self.labels().remove(&clean) else {
            return Err(MachineError::Message(format!(
                "No saved computer for '{clean}'."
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
                    self.stop_ssh(&proc)?;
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
        let _ = self.host.remove_file(&folder.join(KNOWN_HOSTS));
        self.host.remove_empty_dir(&folder);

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

        {
            // Read again: stopping forwards takes a while, and another one can be added meanwhile.
            let _guard = EDIT.lock().unwrap_or_else(|e| e.into_inner());
            let mut rows = self.labels();
            rows.remove(&clean);
            let rows = serde_json::to_vec_pretty(&rows)
                .map_err(|e| MachineError::Message(e.to_string()))?;
            self.host
                .write_file_atomic(&self.hosts_path(), &rows)
                .map_err(|e| MachineError::Message(e.to_string()))?;
        }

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
        let pub_key = match self.host.read_file(&pub_path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes).trim().to_string();
                if parse_pairing_key(&text).is_err() {
                    return Err(MachineError::Message(
                        "Eva's saved public key could not be read cleanly, so nothing was removed on that computer."
                            .to_string(),
                    ));
                } else {
                    Some(text)
                }
            }
            Err(_) if self.host.file_exists(&pub_path) => {
                return Err(MachineError::Message(
                    "Eva's saved public key could not be read, so nothing was removed on that computer."
                        .to_string(),
                ));
            }
            Err(_) => None,
        };
        let computer = self.host.computer_name();
        if pub_key.is_none() && own_key_tag(&id, computer.as_deref()).is_none() {
            return Err(MachineError::Message(
                "Eva has no public key or computer name to identify its key on that computer."
                    .to_string(),
            ));
        }
        let cmd = if self.windows(clean) {
            win_encoded_command(&win_revoke_script(
                pub_key.as_deref(),
                &id,
                computer.as_deref(),
                WIN_KEY_FILE,
            )?)
        } else {
            for_any_shell(&posix_revoke_key_command(
                pub_key.as_deref(),
                &id,
                computer.as_deref(),
            ))
        };
        self.ssh_run_raw(clean, &[&cmd], None, 15, false)?;
        Ok(true)
    }

    /// Remove a saved computer locally, optionally trying to take Eva's own SSH key off the
    /// other computer first when Eva generated one for it.
    ///
    /// Returns the local removal report and, when Eva's key could not be taken off the other
    /// computer, one plain line naming the key itself so the owner can delete it there.
    pub fn remove_and_revoke(
        &self,
        host: &str,
        revoke_key: bool,
    ) -> Result<(RemoveReport, Option<String>), MachineError> {
        let clean = target(host.trim())?.to_string();
        if !self.labels().contains_key(&clean) {
            return Err(MachineError::Message(format!(
                "No saved computer for '{clean}'."
            )));
        }
        let id = identifier(&clean)?;
        let windows = self.windows(&clean);
        let folder = self.data_dir.join("ssh").join(&id);
        let priv_path = folder.join("workbench_ed25519");
        let pub_path = folder.join("workbench_ed25519.pub");
        let pub_key = self
            .host
            .read_file(&pub_path)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).trim().to_string())
            .filter(|s| !s.is_empty());
        let computer = self.host.computer_name();
        let has_key = pub_key.is_some() || self.host.file_exists(&priv_path);
        let left = if revoke_key && has_key && self.revoke_remote_key(&clean).is_err() {
            Some(key_left_message(pub_key.as_deref(), &id, computer.as_deref(), windows))
        } else {
            None
        };
        let report = self.remove(&clean)?;
        Ok((report, left))
    }

    /// Remove a saved computer locally after attempting to revoke its SSH key on
    /// the remote host.
    ///
    /// If the remote host is offline or revocation fails, local removal still
    /// succeeds and `RemoveOutcome::warning` explains why the remote key could
    /// not be revoked.
    pub fn remove_with_revoke(&self, host: &str) -> Result<RemoveOutcome, MachineError> {
        let clean = target(host.trim())?.to_string();
        if !self.labels().contains_key(&clean) {
            return Err(MachineError::Message(format!(
                "No saved computer for '{clean}'."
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

    /// List all saved computers with their optional port, OS metadata, and last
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
    /// call it for every saved computer.
    pub fn batch_ssh_argv(&self, host: &str) -> Result<Vec<String>, MachineError> {
        self.ssh_args_inner(target(host)?, false, false)
    }

    pub(crate) fn ssh_args_inner(
        &self,
        host: &str,
        interactive: bool,
        create_dir: bool,
    ) -> Result<Vec<String>, MachineError> {
        self.args_by(host, interactive, create_dir, &self.way(host))
    }

    /// The same with another way to that computer. ssh takes the first of two equal options.
    pub(crate) fn args_by(
        &self,
        host: &str,
        interactive: bool,
        create_dir: bool,
        way: &[String],
    ) -> Result<Vec<String>, MachineError> {
        let key = if create_dir {
            self.identity(host)?
        } else {
            self.folder(host)?.join("workbench_ed25519")
        };
        let mut args = vec!["ssh".to_string()];
        args.extend_from_slice(way);
        args.extend(["-o", "ConnectTimeout=7", "-o", "ServerAliveInterval=20"].map(String::from));
        if !interactive {
            args.extend([
                "-o".to_string(),
                "BatchMode=yes".to_string(),
                "-o".to_string(),
                "StrictHostKeyChecking=yes".to_string(),
            ]);
        }
        let record = self.system(host).unwrap_or_default();
        if record.require_pq_kex {
            args.extend(["-o".to_string(), PQ_KEX_OPTION.to_string()]);
        }
        if let Some(port) = record.port.filter(|p| *p != 0) {
            args.extend(["-p".to_string(), port.to_string()]);
        }
        let known = self.folder(host)?.join(KNOWN_HOSTS);
        if self.host.file_exists(&known) {
            args.extend(also_known(&known));
        }
        if self.host.file_exists(&key) {
            args.extend(["-i".to_string(), key.to_string_lossy().into_owned()]);
            // Eva's key is known to work there. Offering others first can use up all tries.
            if record.own_key {
                args.extend(["-o".to_string(), "IdentitiesOnly=yes".to_string()]);
            }
        }
        Ok(args)
    }

    /// Eva's own folder for this computer.
    pub(crate) fn folder(&self, host: &str) -> Result<PathBuf, MachineError> {
        Ok(self.data_dir.join("ssh").join(identifier(host)?))
    }

    /// Eva's public key for this computer, and whether it was made just now.
    pub(crate) fn own_public_key(&self, host: &str) -> Result<(String, bool), MachineError> {
        self.own_public_key_for(host, None)
    }

    /// Like [`own_public_key`](Self::own_public_key), using `here` when given to
    /// name this computer in the key remark. An existing key is kept untouched on
    /// disk and offered with the updated remark when this computer's name is known.
    pub(crate) fn own_public_key_for(
        &self,
        host: &str,
        here: Option<&str>,
    ) -> Result<(String, bool), MachineError> {
        let key = self.identity(host)?;
        let parent_name = key
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("");
        let host_name = self.host.computer_name();
        let computer = here
            .and_then(clean_key_name)
            .or_else(|| host_name.as_deref().and_then(clean_key_name));
        let new = !self.host.file_exists(&key);
        if new {
            let argv = vec![
                "ssh-keygen".to_string(),
                "-q".to_string(),
                "-t".to_string(),
                "ed25519".to_string(),
                "-N".to_string(),
                String::new(),
                "-C".to_string(),
                machine_key_tag(parent_name, computer.as_deref()),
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
        let raw = String::from_utf8_lossy(&pub_bytes).trim().to_string();
        let offered = match computer.as_deref() {
            Some(name) => tag_public_key(&raw, parent_name, Some(name)),
            None => raw,
        };
        Ok((offered, new))
    }
}

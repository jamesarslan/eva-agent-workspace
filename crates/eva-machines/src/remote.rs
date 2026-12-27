use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cause::{cause, Cause};
use crate::host::{CommandError, MachineHost};
use crate::identity::{
    explain, is_pq_kex, parse_kex_algorithm, target, validate_port, win_quote,
};
use crate::{MachineError, Machines, NO_SSH};

/// Command that prints `Windows_NT` in both `cmd.exe` and PowerShell, and
/// neither in a POSIX shell.
pub const WIN_DETECT: &str = "echo %OS% $env:OS";

/// Remote command used to stream a PowerShell script over stdin on Windows.
pub const WIN_POWERSHELL: &str =
    "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command -";

/// Single POSIX `sh -c` command that prints one JSON line describing a Linux
/// or macOS computer using only common tools (no Python, no stdin, no files,
/// no `sudo`). Missing tools simply leave their field out.
pub const POSIX_CHECK_CMD: &str = r#"sh -c 'j(){ v=$1; if command -v tr >/dev/null 2>&1; then v=$(printf "%s" "$v" | LC_ALL=C tr "\r\n\t" "   " | LC_ALL=C tr -d "\001-\037"); fi; if command -v sed >/dev/null 2>&1; then v=$(printf "%s" "$v" | sed "s/\\\\/\\\\\\\\/g; s/\"/\\\\\"/g; s/^[[:space:]]*//; s/[[:space:]]*$//"); fi; printf "%s" "$v"; }; out=""; add(){ [ -n "$out" ] && out="$out,"; out="$out$1"; }; s=$(uname -s 2>/dev/null); [ -n "$s" ] && add "\"system\":\"$(j "$s")\""; r=$(uname -r 2>/dev/null); [ -n "$r" ] && add "\"release\":\"$(j "$r")\""; a=$(uname -m 2>/dev/null); [ -n "$a" ] && add "\"arch\":\"$(j "$a")\""; h=$(uname -n 2>/dev/null); [ -n "$h" ] && add "\"hostname\":\"$(j "$h")\""; n=""; if [ "$s" = "Darwin" ]; then n=$(sw_vers -productVersion 2>/dev/null); [ -n "$n" ] && n="macOS $n"; elif [ -r /etc/os-release ]; then n=$(. /etc/os-release 2>/dev/null; printf "%s" "${NAME:-} ${VERSION_ID:-}"); fi; n=$(j "$n"); [ -n "$n" ] && add "\"system_name\":\"$n\""; ram=""; if [ -r /proc/meminfo ]; then while read -r k v _; do if [ "$k" = "MemTotal:" ]; then case "$v" in ""|*[!0-9]*) ;; *) m=$((v / 1024)); t=$(((m * 10 + 512) / 1024)); [ "$t" -gt 0 ] && ram="$((t / 10)).$((t % 10))";; esac; break; fi; done < /proc/meminfo; elif command -v sysctl >/dev/null 2>&1; then b=$(sysctl -n hw.memsize 2>/dev/null); case "$b" in ""|*[!0-9]*) ;; *) m=$((b / 1048576)); t=$(((m * 10 + 512) / 1024)); [ "$t" -gt 0 ] && ram="$((t / 10)).$((t % 10))";; esac; fi; [ -n "$ram" ] && add "\"ram_gib\":$ram"; gpu=""; if command -v nvidia-smi >/dev/null 2>&1 && g=$(nvidia-smi --query-gpu=name --format=csv,noheader 2>/dev/null); then gpu=$(printf "%s\n" "$g" | head -n 1); fi; if [ -z "$gpu" ] && command -v lspci >/dev/null 2>&1; then gpu=$(lspci 2>/dev/null | grep -iE "vga|3d|display" | head -n 1 | sed "s/^[0-9a-fA-F:.]* [^:]*: //"); fi; if [ -z "$gpu" ] && command -v system_profiler >/dev/null 2>&1; then gpu=$(system_profiler SPDisplaysDataType 2>/dev/null | grep "Chipset Model:" | head -n 1 | sed "s/.*Chipset Model:[[:space:]]*//"); fi; [ -n "$gpu" ] && add "\"gpu\":\"$(j "$gpu")\""; tmux=false; command -v tmux >/dev/null 2>&1 && tmux=true; add "\"tmux\":$tmux"; lsrv=false; command -v llama-server >/dev/null 2>&1 && lsrv=true; add "\"llama_server\":$lsrv"; printf "{%s}\n" "$out"'"#;

const REPLY_PREVIEW_MAX_CHARS: usize = 120;

const WIN_NO_PYTHON: &str = "Python 3.8 or newer was not found on this machine; install it from python.org (an install for your user is enough), then use Check connection again.";

const WIN_JSON_PS: &str = r#"
function ToJson($v) {
    if ($null -eq $v) { return 'null' }
    if ($v -is [bool]) { if ($v) { return 'true' } else { return 'false' } }
    if ($v -is [string] -or $v -is [char]) {
        $o = New-Object System.Text.StringBuilder
        [void]$o.Append('"')
        foreach ($c in ([string]$v).ToCharArray()) {
            $n = [int]$c
            if ($c -eq '"') { [void]$o.Append('\"') }
            elseif ($c -eq '\') { [void]$o.Append('\\') }
            elseif ($n -lt 32 -or $n -gt 126) { [void]$o.Append('\u' + $n.ToString('x4')) }
            else { [void]$o.Append($c) }
        }
        [void]$o.Append('"')
        return $o.ToString()
    }
    if ($v -is [int] -or $v -is [long] -or $v -is [decimal]) { return ([decimal]$v).ToString([Globalization.CultureInfo]::InvariantCulture) }
    if ($v -is [double] -or $v -is [single]) { return ([double]$v).ToString('R', [Globalization.CultureInfo]::InvariantCulture) }
    if ($v -is [System.Collections.IDictionary]) {
        $parts = foreach ($k in @($v.Keys)) { (ToJson ([string]$k)) + ':' + (ToJson $v[$k]) }
        return '{' + (@($parts) -join ',') + '}'
    }
    if ($v -is [System.Collections.IEnumerable]) {
        $parts = foreach ($x in $v) { ToJson $x }
        return '[' + (@($parts) -join ',') + ']'
    }
    return (ToJson ([string]$v))
}
"#;

const WIN_FIND_PYTHON_PS: &str = r#"
$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'
function Find-Python {
    foreach ($c in @(@('py', '-3'), @('python'), @('python3'))) {
        $cmd = Get-Command $c[0] -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($null -eq $cmd) { continue }
        $pre = @($c | Select-Object -Skip 1)
        try { $v = & $cmd.Source @pre -c 'import sys; print(sys.version.split()[0])' 2>$null } catch { continue }
        if ($LASTEXITCODE -eq 0 -and "$v" -match '^3\.(\d+)\.' -and [int]$Matches[1] -ge 8) {
            return @{ exe = $cmd.Source; pre = $pre; version = "$v".Trim() }
        }
    }
    return $null
}
function Run-Node($py, [string]$action, [string]$arg) {
    $OutputEncoding = New-Object System.Text.UTF8Encoding $false
    $src = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($NodeSource))
    if ($arg) { $src | & $py.exe @($py.pre) - $action $arg } else { $src | & $py.exe @($py.pre) - $action }
}
"#;

const WIN_NODE_PS: &str = r#"
$py = Find-Python
if ($null -eq $py) { [Console]::Error.WriteLine($NoPython); exit 3 }
Run-Node $py $Action $Arg
exit $LASTEXITCODE
"#;

const WIN_CHECK_PS: &str = r#"
Add-Type -AssemblyName System.Web.Extensions
$js = New-Object System.Web.Script.Serialization.JavaScriptSerializer
$js.MaxJsonLength = [int]::MaxValue
$info = [ordered]@{
    os = 'windows'; system = 'Windows'; release = ''; arch = ''; python = ''
    ram_gib = 0.0; gpu_gib = 0.0; gpu_vendor = ''; gpu_name = ''; driver = ''; unified = $false
    shell = 'powershell'; tmux = $false; curl = $false; omp = $false; firewall = ''
    managed = $false; reason = ''; installed = $false; running = $false; serving = $false
    port = 10542; model = ''; context = 0
}
try {
    $nt = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -ErrorAction Stop
    $build = [int]$nt.CurrentBuild
    $name = 'Windows 10'
    if ($build -ge 22000) { $name = 'Windows 11' }
    $info.system = $name
    $info.release = ([string]$nt.DisplayVersion + ' build ' + $build).Trim()
} catch {}
switch ($env:PROCESSOR_ARCHITECTURE) { 'AMD64' { $info.arch = 'x86_64' } 'ARM64' { $info.arch = 'arm64' } default { $info.arch = [string]$env:PROCESSOR_ARCHITECTURE } }
try { $info.ram_gib = [math]::Round((Get-CimInstance -ClassName Win32_ComputerSystem -ErrorAction Stop).TotalPhysicalMemory / 1GB, 1) } catch {}
if (Get-Command pwsh -CommandType Application -ErrorAction SilentlyContinue) { $info.shell = 'pwsh' }
$info.curl = [bool](Get-Command curl.exe -CommandType Application -ErrorAction SilentlyContinue)
$info.omp = [bool](Get-Command omp -ErrorAction SilentlyContinue)
$smi = Get-Command nvidia-smi -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
if ($smi) {
    $rows = & $smi.Source --query-gpu=name,memory.total,driver_version --format=csv,noheader,nounits 2>$null
    foreach ($row in @($rows)) {
        $p = "$row".Split(',') | ForEach-Object { $_.Trim() }
        if ($p.Count -eq 3 -and $p[1] -match '^\d+$' -and [double]$p[1] / 1024 -gt $info.gpu_gib) {
            $info.gpu_gib = [math]::Round([double]$p[1] / 1024, 1); $info.gpu_name = $p[0]; $info.driver = $p[2]; $info.gpu_vendor = 'nvidia'
        }
    }
}
if (-not $info.gpu_vendor) {
    try {
        foreach ($card in Get-CimInstance -ClassName Win32_VideoController -ErrorAction Stop) {
            $n = [string]$card.Name
            if ($n -match 'Radeon|AMD') { $info.gpu_vendor = 'amd'; $info.gpu_name = $n }
            elseif ($n -match 'Intel' -and -not $info.gpu_vendor) { $info.gpu_vendor = 'intel'; $info.gpu_name = $n }
        }
    } catch {}
}
$py = Find-Python
if ($null -eq $py) {
    $info.reason = $NoPython
} else {
    $info.python = $py.version
    $lines = @(Run-Node $py 'probe' '' | Where-Object { "$_".Trim() })
    if ($LASTEXITCODE -eq 0 -and $lines.Count) {
        try {
            $node = $js.DeserializeObject([string]$lines[-1])
            foreach ($k in @('gpu_gib', 'gpu_vendor', 'gpu_name', 'driver', 'managed', 'reason', 'installed', 'running', 'serving', 'port', 'model', 'model_file', 'context', 'omp', 'folder')) {
                if ($node.ContainsKey($k)) { $info[$k] = $node[$k] }
            }
        } catch { $info.reason = 'The remote check on this machine sent an unreadable reply.' }
    } else {
        $info.reason = 'The remote check could not run with Python ' + $py.version + ' on this machine.'
    }
}
[Console]::Out.WriteLine((ToJson $info))
"#;

/// The part of the check that needs nothing but Windows itself.
const WIN_BASICS_PS: &str = r#"
$info = [ordered]@{ os = 'windows'; system = 'Windows'; release = ''; arch = ''; hostname = $env:COMPUTERNAME }
try {
    $nt = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -ErrorAction Stop
    $build = [int]$nt.CurrentBuild
    $info.system = 'Windows 10'
    if ($build -ge 22000) { $info.system = 'Windows 11' }
    if ([string]$nt.ProductName -match 'Server') { $info.system = [string]$nt.ProductName }
    $info.release = ([string]$nt.DisplayVersion + ' build ' + $build).Trim()
} catch {}
switch ($env:PROCESSOR_ARCHITECTURE) { 'AMD64' { $info.arch = 'x86_64' } 'ARM64' { $info.arch = 'arm64' } default { $info.arch = [string]$env:PROCESSOR_ARCHITECTURE } }
try { $info.ram_gib = [math]::Round((Get-CimInstance -ClassName Win32_ComputerSystem -ErrorAction Stop).TotalPhysicalMemory / 1GB, 1) } catch {}
[Console]::Out.WriteLine((ToJson $info))
"#;

/// Remote operating system family detected via SSH.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteOs {
    Posix,
    Windows,
}

/// Full result of the most recent `Machines::check` call, persisted in
/// `machine-systems.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastCheck {
    pub reachable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kex_algorithm: Option<String>,
    #[serde(default)]
    pub pq_kex: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why it failed, when ssh said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<Cause>,
    pub checked: u64,
}

/// Per-machine metadata stored in `machine-systems.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SystemRecord {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os: Option<RemoteOs>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub python: Option<String>,
    #[serde(default)]
    pub require_pq_kex: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Names the owner's yes to work there without questions. It goes away with this record and
    /// with the port, so a computer that is added again, or has another address, asks again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_work: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_check: Option<LastCheck>,
    /// When another Eva on this computer last answered. Set once one has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eva_seen: Option<u64>,
    /// The owner took it out of the side bar, so Eva does not look there by herself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub left_out: bool,
    /// The name of its system, as it called itself: "Fedora Linux 43", "macOS 27.3".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    /// The version of the Eva there, when one was found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eva_version: Option<String>,
    /// What the Eva there said about itself the last time, for the times when nobody asks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eva_told: Option<crate::other_eva::Told>,
    /// Where its Eva was opened on this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eva_door: Option<crate::eva_way::Door>,
    /// Eva's own key alone has signed in there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_key: bool,
    /// Where it answered the last time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<crate::heal::Place>,
    /// Since when it is looked for, while it does not answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waits: Option<crate::heal::Waits>,
    /// What else the owner calls it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nicknames: Vec<String>,
    /// Its names that are plain words and still always mean this computer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sure_names: Vec<String>,
}

/// Result of `Machines::check`: remote machine info plus negotiated SSH KEX.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckResult {
    pub info: Value,
    pub kex_algorithm: Option<String>,
    pub pq_kex: bool,
}

/// Remote worker scripts streamed over stdin by `run` and `check`.
#[derive(Debug, Clone, Default)]
pub struct NodeScripts {
    pub posix_node: Vec<u8>,
    pub windows_node: String,
}

/// Return `true` if `output` from `WIN_DETECT` identifies Windows.
pub fn is_windows_output(output: &str) -> bool {
    output.contains("Windows_NT")
}

/// Encode a PowerShell script as a single ASCII stdin line for `WIN_POWERSHELL`.
pub fn win_feed(script: &str) -> Vec<u8> {
    let encoded = B64.encode(script.as_bytes());
    format!(
        "$s=[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{encoded}'));& ([scriptblock]::Create($s))\n"
    )
    .into_bytes()
}

fn win_prelude(pairs: &[(&str, &str)]) -> Result<String, MachineError> {
    let mut out = String::new();
    for (name, value) in pairs {
        out.push('$');
        out.push_str(name);
        out.push_str(" = ");
        out.push_str(&win_quote(value)?);
        out.push('\n');
    }
    Ok(out)
}

/// Build the PowerShell stdin payload that runs one action on a Windows node.
pub fn win_node_feed(node_source: &str, action: &str, arg: &str) -> Result<Vec<u8>, MachineError> {
    let b64_src = B64.encode(node_source.as_bytes());
    let prelude = win_prelude(&[
        ("Action", action),
        ("Arg", arg),
        ("NoPython", WIN_NO_PYTHON),
        ("NodeSource", &b64_src),
    ])?;
    Ok(win_feed(&format!("{prelude}{WIN_FIND_PYTHON_PS}{WIN_NODE_PS}")))
}

/// Build the PowerShell stdin payload for `check` on a Windows machine.
pub fn win_check_feed(node_source: &str) -> Result<Vec<u8>, MachineError> {
    let b64_src = B64.encode(node_source.as_bytes());
    let prelude = win_prelude(&[("NoPython", WIN_NO_PYTHON), ("NodeSource", &b64_src)])?;
    Ok(win_feed(&format!(
        "{prelude}{WIN_JSON_PS}{WIN_FIND_PYTHON_PS}{WIN_CHECK_PS}"
    )))
}

fn clean_text(value: Option<&Value>, limit: usize) -> String {
    let Some(s) = value.and_then(Value::as_str) else {
        return String::new();
    };
    if s.chars().count() <= limit && s.chars().all(|c| !c.is_control()) {
        s.to_string()
    } else {
        String::new()
    }
}

fn preview_reply(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter_map(|c| match c {
            '\n' | '\r' | '\t' => Some(' '),
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect();
    cleaned.trim().chars().take(max_chars).collect()
}

fn unreadable_reply_error(host: &str, raw: &str) -> MachineError {
    let preview = preview_reply(raw, REPLY_PREVIEW_MAX_CHARS);
    if preview.is_empty() {
        MachineError::Message(format!(
            "{host} sent an empty reply that Eva could not read (nothing came back); check its shell startup files for non-interactive logins, then retry."
        ))
    } else {
        MachineError::Message(format!(
            "{host} sent a reply Eva could not read; remove any text its shell startup files print for non-interactive logins, then retry. Reply started with: {preview}"
        ))
    }
}

impl<H: MachineHost> Machines<H> {
    pub(crate) fn systems_path(&self) -> PathBuf {
        self.data_dir.join("machine-systems.json")
    }

    /// Return all saved per-machine system records from `machine-systems.json`.
    pub fn systems(&self) -> BTreeMap<String, SystemRecord> {
        let Ok(bytes) = self.host.read_file(&self.systems_path()) else {
            return BTreeMap::new();
        };
        let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&bytes) else {
            return BTreeMap::new();
        };
        let mut out = BTreeMap::new();
        for (host, val) in map {
            if let Ok(mut rec) = serde_json::from_value::<SystemRecord>(val) {
                if rec.port == Some(0) {
                    rec.port = None;
                }
                out.insert(host, rec);
            }
        }
        out
    }

    /// Return the saved system record for `host`, if any.
    pub fn system(&self, host: &str) -> Option<SystemRecord> {
        self.systems().remove(host)
    }

    /// Return `true` if `host` is recorded as a Windows machine.
    pub fn windows(&self, host: &str) -> bool {
        self.system(host).and_then(|r| r.os) == Some(RemoteOs::Windows)
    }

    /// Return whether post-quantum key exchange is required for `host` (default `false`).
    pub fn require_pq_kex(&self, host: &str) -> bool {
        self.system(host).map(|r| r.require_pq_kex).unwrap_or(false)
    }

    /// Return the saved result of the most recent `check` for `host`, or
    /// `None` if `host` has never been checked in detail.
    pub fn last_check(&self, host: &str) -> Option<LastCheck> {
        self.system(host).and_then(|r| r.last_check)
    }

    /// Return the saved optional SSH port for `host` (1 to 65535), if any.
    pub fn port(&self, host: &str) -> Option<u16> {
        self.system(host).and_then(|r| r.port).filter(|&p| p != 0)
    }

    /// Set or clear the optional SSH port (1 to 65535) for `host`.
    pub fn set_port(&self, host: &str, port: Option<u16>) -> Result<(), MachineError> {
        let clean = target(host.trim())?;
        let valid_port = port.map(validate_port).transpose()?;
        self.mutate_system(clean, false, |rec| {
            rec.port = valid_port;
        })
    }

    /// The name of the owner's yes to work on `host` without questions, if there is one.
    pub fn free_work(&self, host: &str) -> Option<String> {
        self.system(host).and_then(|r| r.free_work)
    }

    /// Keep that name with the saved computer.
    pub fn set_free_work(&self, host: &str, yes: &str) -> Result<(), MachineError> {
        self.mutate_system(target(host)?, false, |rec| rec.free_work = Some(yes.to_owned()))
    }

    /// Enable or disable mandatory post-quantum key exchange for `host`.
    pub fn set_require_pq_kex(&self, host: &str, require: bool) -> Result<(), MachineError> {
        let clean = target(host.trim())?;
        self.update_system(clean, |rec| {
            rec.require_pq_kex = require;
        })
    }

    pub(crate) fn update_system<F>(&self, host: &str, update: F) -> Result<(), MachineError>
    where
        F: FnOnce(&mut SystemRecord),
    {
        self.mutate_system(host, true, update)
    }

    pub(crate) fn mutate_system<F>(
        &self,
        host: &str,
        touch_checked: bool,
        update: F,
    ) -> Result<(), MachineError>
    where
        F: FnOnce(&mut SystemRecord),
    {
        // Several computers can answer at once, and every record is in the same file.
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let mut rows = self.systems();
        let entry = rows.entry(host.to_string()).or_default();
        let port = entry.port;
        update(entry);
        if entry.port != port {
            entry.free_work = None;
        }
        if touch_checked {
            entry.checked = Some(self.host.now_unix_secs());
        }
        let json = serde_json::to_vec_pretty(&rows)
            .map_err(|e| MachineError::Message(e.to_string()))?;
        self.host
            .write_file_atomic(&self.systems_path(), &json)
            .map_err(|e| MachineError::Message(e.to_string()))?;
        Ok(())
    }

    pub(crate) fn ssh_run_raw(
        &self,
        host: &str,
        tail: &[&str],
        source: Option<&[u8]>,
        timeout_secs: u64,
        verbose: bool,
    ) -> Result<(Vec<u8>, String), MachineError> {
        let mut argv = self.ssh_args(host, false)?;
        if verbose {
            argv.push("-v".to_string());
        }
        argv.push(host.to_string());
        argv.extend(tail.iter().map(|s| (*s).to_string()));

        let out = self
            .host
            .run_command(&argv, source, Duration::from_secs(timeout_secs))
            .map_err(|err| match err {
                CommandError::NotFound => MachineError::Message(NO_SSH.to_string()),
                CommandError::Timeout => MachineError::Unreachable {
                    message: format!(
                        "{host} did not finish within {timeout_secs} seconds; check the connection and the machine, then retry."
                    ),
                    cause: Cause::NoAnswer,
                },
                CommandError::Io(msg) => MachineError::Message(msg),
            })?;

        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        if out.exit_code != 0 {
            let msg = explain(host, out.exit_code, &stderr);
            return Err(if out.exit_code == 255 {
                MachineError::Unreachable { message: msg, cause: cause(&stderr) }
            } else {
                MachineError::Message(msg)
            });
        }
        Ok((out.stdout, stderr))
    }

    /// Execute `command` on `host` over SSH, optionally feeding `source` on
    /// stdin, and parse the last non-empty stdout line as JSON.
    pub fn execute(
        &self,
        host: &str,
        source: Option<&[u8]>,
        command: &str,
        timeout_secs: u64,
    ) -> Result<Value, MachineError> {
        let (val, _) = self.execute_inner(host, source, command, timeout_secs, false)?;
        Ok(val)
    }

    fn execute_inner(
        &self,
        host: &str,
        source: Option<&[u8]>,
        command: &str,
        timeout_secs: u64,
        verbose: bool,
    ) -> Result<(Value, String), MachineError> {
        let (stdout, stderr) = self.ssh_run_raw(host, &[command], source, timeout_secs, verbose)?;
        let out_str = String::from_utf8_lossy(&stdout);
        let last = out_str.lines().rev().find(|l| !l.trim().is_empty());
        let parsed = last.and_then(|line| serde_json::from_str::<Value>(line).ok());
        match parsed {
            Some(val) => Ok((val, stderr)),
            None => Err(unreadable_reply_error(host, &out_str)),
        }
    }

    /// Detect whether `host` answers SSH with Windows (`cmd.exe` / PowerShell)
    /// or a POSIX shell, and record the result in `machine-systems.json`.
    pub fn detect(&self, host: &str) -> Result<RemoteOs, MachineError> {
        let (kind, _) = self.detect_inner(host, false)?;
        Ok(kind)
    }

    fn detect_inner(&self, host: &str, verbose: bool) -> Result<(RemoteOs, Option<String>), MachineError> {
        let (out_text, kex) = match self.ssh_run_raw(host, &[WIN_DETECT], None, 20, verbose) {
            Ok((stdout, stderr)) => {
                self.learn(host, &stderr, None);
                let kex = if verbose { parse_kex_algorithm(&stderr) } else { None };
                (String::from_utf8_lossy(&stdout).into_owned(), kex)
            }
            Err(err @ (MachineError::Unreachable { .. } | MachineError::PortClosed { .. })) => {
                return Err(err);
            }
            Err(MachineError::Message(_)) => (String::new(), None),
        };
        let kind = if is_windows_output(&out_text) {
            RemoteOs::Windows
        } else {
            RemoteOs::Posix
        };
        self.update_system(host, |rec| {
            rec.os = Some(kind);
        })?;
        Ok((kind, kex))
    }

    /// Run an action on `host` using the POSIX or Windows worker.
    ///
    /// If `host` has never been checked and POSIX execution fails with a
    /// non-SSH error, `detect` runs once and retries via PowerShell on Windows.
    pub fn run(
        &self,
        host: &str,
        action: &str,
        timeout_secs: u64,
        arg: &str,
    ) -> Result<Value, MachineError> {
        let (val, _) = self.run_inner(host, action, timeout_secs, arg, false)?;
        Ok(val)
    }

    fn run_inner(
        &self,
        host: &str,
        action: &str,
        timeout_secs: u64,
        arg: &str,
        verbose: bool,
    ) -> Result<(Value, String), MachineError> {
        let run_win = || {
            if self.scripts.windows_node.trim().is_empty() {
                return Err(MachineError::Message(
                    "Running remote actions on a machine is not part of Eva yet.".to_string(),
                ));
            }
            let payload = win_node_feed(&self.scripts.windows_node, action, arg)?;
            self.execute_inner(host, Some(&payload), WIN_POWERSHELL, timeout_secs, verbose)
        };
        if self.windows(host) {
            return run_win();
        }
        if self
            .scripts
            .posix_node
            .iter()
            .all(|b| b.is_ascii_whitespace())
        {
            return Err(MachineError::Message(
                "Running remote actions on a machine is not part of Eva yet.".to_string(),
            ));
        }
        let posix_cmd = format!("python3 - {action}");
        let posix_res = self.execute_inner(
            host,
            Some(&self.scripts.posix_node),
            &posix_cmd,
            timeout_secs,
            verbose,
        );
        match posix_res {
            Ok(ok) => Ok(ok),
            Err(err @ (MachineError::Unreachable { .. } | MachineError::PortClosed { .. })) => Err(err),
            Err(err @ MachineError::Message(_)) => {
                let already_known = self
                    .system(host)
                    .and_then(|r| r.os)
                    .is_some();
                if already_known || self.detect(host)? != RemoteOs::Windows {
                    return Err(err);
                }
                run_win()
            }
        }
    }

    /// Check `host`: detect its OS, read its hardware and managed node state,
    /// report the negotiated SSH key exchange algorithm and whether it is
    /// post-quantum, and persist the full check result in `machine-systems.json`. One that is no
    /// longer where it was is looked for under its other names first.
    pub fn check(&self, host: &str) -> Result<CheckResult, MachineError> {
        let result = self.finding(host, || self.check_inner(host));
        match &result {
            Err(err) if target(host).is_ok() => self.note_missed(host, err),
            Err(_) => {}
            Ok(done) => {
                self.learn_name(host, done.info["hostname"].as_str().unwrap_or_default());
                if self.system(host).is_some_and(|r| r.waits.is_some()) {
                    let _ = self.mutate_system(host, false, |rec| rec.waits = None);
                }
            }
        }
        result
    }

    fn check_inner(&self, host: &str) -> Result<CheckResult, MachineError> {
        let (kind, detect_kex) = self.detect_inner(host, true)?;
        if kind != RemoteOs::Windows {
            let (mut info, stderr) =
                self.execute_inner(host, None, POSIX_CHECK_CMD, 20, true)?;
            let Some(obj) = info.as_object_mut() else {
                return Err(unreadable_reply_error(host, &info.to_string()));
            };
            obj.insert("os".to_string(), Value::String("posix".to_string()));
            let kex_algorithm = parse_kex_algorithm(&stderr).or(detect_kex);
            let pq_kex = kex_algorithm.as_deref().map(is_pq_kex).unwrap_or(false);
            let now = self.host.now_unix_secs();
            self.update_system(host, |rec| {
                rec.os = Some(RemoteOs::Posix);
                rec.system = system_name(&info).or(rec.system.take());
                rec.last_check = Some(LastCheck {
                    reachable: true,
                    kex_algorithm: kex_algorithm.clone(),
                    pq_kex,
                    error: None,
                    cause: None,
                    checked: now,
                });
            })?;
            return Ok(CheckResult {
                info,
                kex_algorithm,
                pq_kex,
            });
        }

        if self.scripts.windows_node.trim().is_empty() {
            return self.check_windows_basics(host, detect_kex);
        }
        let payload = win_check_feed(&self.scripts.windows_node)?;
        let (info, stderr) = self.execute_inner(host, Some(&payload), WIN_POWERSHELL, 60, true)?;
        let Some(obj) = info.as_object() else {
            return Err(unreadable_reply_error(host, &info.to_string()));
        };
        let shell = if obj.get("shell").and_then(Value::as_str) == Some("pwsh") {
            "pwsh"
        } else {
            "powershell"
        };
        let python = clean_text(obj.get("python"), 20);
        let kex_algorithm = parse_kex_algorithm(&stderr).or(detect_kex);
        let pq_kex = kex_algorithm.as_deref().map(is_pq_kex).unwrap_or(false);
        let now = self.host.now_unix_secs();
        self.update_system(host, |rec| {
            rec.os = Some(RemoteOs::Windows);
            rec.system = system_name(&info).or(rec.system.take());
            rec.shell = Some(shell.to_string());
            rec.python = Some(python);
            rec.last_check = Some(LastCheck {
                reachable: true,
                kex_algorithm: kex_algorithm.clone(),
                pq_kex,
                error: None,
                cause: None,
                checked: now,
            });
        })?;
        Ok(CheckResult {
            info,
            kex_algorithm,
            pq_kex,
        })
    }

    /// What a Windows computer says about itself without any program of ours there. It signed in
    /// already, so it is online, also when this answer cannot be read.
    fn check_windows_basics(&self, host: &str, detect_kex: Option<String>) -> Result<CheckResult, MachineError> {
        let feed = win_feed(&format!("{WIN_JSON_PS}{WIN_BASICS_PS}"));
        let told = match self.execute_inner(host, Some(&feed), WIN_POWERSHELL, 40, true) {
            Ok(told) => Some(told),
            Err(err) if err.is_unreachable() => return Err(err),
            Err(_) => None,
        };
        let (mut info, stderr) = told.unwrap_or_default();
        if !info.is_object() {
            info = serde_json::json!({});
        }
        info["os"] = Value::String("windows".into());
        let kex_algorithm = parse_kex_algorithm(&stderr).or(detect_kex);
        let pq_kex = kex_algorithm.as_deref().is_some_and(is_pq_kex);
        let checked = self.host.now_unix_secs();
        self.update_system(host, |rec| {
            rec.os = Some(RemoteOs::Windows);
            rec.system = system_name(&info).or(rec.system.take());
            rec.last_check = Some(LastCheck {
                reachable: true,
                kex_algorithm: kex_algorithm.clone(),
                pq_kex,
                error: None,
                cause: None,
                checked,
            });
        })?;
        Ok(CheckResult { info, kex_algorithm, pq_kex })
    }
}

/// What the other computer calls its system, as short text.
fn system_name(info: &Value) -> Option<String> {
    let name = [info.get("system_name"), info.get("system")]
        .into_iter()
        .map(|v| clean_text(v, 60))
        .find(|name| !name.trim().is_empty())?;
    Some(match name.trim() {
        "Darwin" => "macOS".into(),
        name => name.to_owned(),
    })
}

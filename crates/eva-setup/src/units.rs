//! Pure renderers for start-up unit files and the default `eva.toml` configuration.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// File name of the Linux systemd user service unit.
pub const SYSTEMD_UNIT_NAME: &str = "eva-d.service";

/// Label of the macOS launchd user agent.
pub const LAUNCHD_LABEL: &str = "dev.eva.daemon";

/// Name of the per-user Windows Task Scheduler task registered at sign-in.
pub const WINDOWS_TASK_NAME: &str = "EvaDaemon";

/// Default loopback host for Eva's daemon.
pub const DEFAULT_BIND_HOST: &str = "127.0.0.1";

/// Default TCP port for Eva's daemon.
pub const DEFAULT_BIND_PORT: u16 = 4310;

/// Maximum offset above [`DEFAULT_BIND_PORT`] tried when the default port is already in use.
pub const PORT_SEARCH_LIMIT: u16 = 20;

/// A healthy local model server discovered during setup and offered as the local lane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalModelChoice {
    pub label: String,
    pub base_url: String,
    pub model: String,
}

/// Chat engine selected during setup for `eva.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatEngineChoice {
    /// Eva's built-in Rust tool harness (`chat_engine = "harness"`).
    #[default]
    Harness,
    /// Microsoft FreeHand CLI / ACP harness (`chat_engine = "freehand"`).
    Freehand,
}

impl ChatEngineChoice {
    pub fn as_str(self) -> &'static str {
        match self {
            ChatEngineChoice::Harness => "harness",
            ChatEngineChoice::Freehand => "freehand",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "harness" | "eva-harness" | "native" => Some(ChatEngineChoice::Harness),
            "freehand" | "microsoft-freehand" => Some(ChatEngineChoice::Freehand),
            _ => None,
        }
    }
}

impl std::fmt::Display for ChatEngineChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Optional `[freehand]` section written to `eva.toml` during setup.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FreehandConfigOptions {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_lane: Option<String>,
}

/// Host probe result when a `freehand` binary is found during setup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FreehandDetection {
    pub binary: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Whether `freehand` can run directly on this platform (POSIX host).
    pub ready: bool,
    /// Plain-language status note shown during setup.
    pub note: String,
}

/// A chat harness choice surfaced in [`crate::SetupPlan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessOption {
    pub id: String,
    pub label: String,
    pub available: bool,
    pub recommended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Normalized string form of a path for deterministic hashing and ownership comparison.
pub fn normalize_path_str(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed == "/" || trimmed == "\\" {
        return trimmed.to_string();
    }
    if trimmed.len() == 3
        && trimmed.as_bytes()[1] == b':'
        && (trimmed.as_bytes()[2] == b'\\' || trimmed.as_bytes()[2] == b'/')
    {
        return trimmed.to_string();
    }
    trimmed.trim_end_matches(['/', '\\']).to_string()
}

fn canonicalize_best_effort(path: &Path) -> Option<PathBuf> {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return Some(canon);
    }
    let mut missing = Vec::new();
    let mut cur = path;
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            missing.push(name.to_os_string());
        }
        if let Ok(mut canon) = std::fs::canonicalize(parent) {
            for part in missing.into_iter().rev() {
                canon.push(part);
            }
            return Some(canon);
        }
        cur = parent;
    }
    None
}

/// Returns `true` when two paths refer to the same location, resolving symlinks when possible
/// (such as `/var` and `/private/var` on macOS) and falling back to normalized string comparison.
pub fn paths_match(a: &Path, b: &Path) -> bool {
    if normalize_path_str(a) == normalize_path_str(b) {
        return true;
    }
    if let (Some(ca), Some(cb)) = (canonicalize_best_effort(a), canonicalize_best_effort(b)) {
        return normalize_path_str(&ca) == normalize_path_str(&cb);
    }
    false
}

/// Short deterministic 8-hex-character suffix derived from a data folder path (FNV-1a 32-bit).
pub fn data_dir_suffix(data_dir: &Path) -> String {
    let norm = normalize_path_str(data_dir);
    let mut hash: u32 = 0x811c_9dc5;
    for b in norm.as_bytes() {
        hash ^= u32::from(*b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{hash:08x}")
}

/// Distinct Linux systemd user service unit name derived from `data_dir`.
pub fn derived_systemd_unit_name(data_dir: &Path) -> String {
    format!("eva-d-{}.service", data_dir_suffix(data_dir))
}

/// Distinct macOS launchd user agent label derived from `data_dir`.
pub fn derived_launchd_label(data_dir: &Path) -> String {
    format!("{LAUNCHD_LABEL}.{}", data_dir_suffix(data_dir))
}

/// Distinct Windows Task Scheduler task name derived from `data_dir`.
pub fn derived_windows_task_name(data_dir: &Path) -> String {
    format!("{WINDOWS_TASK_NAME}-{}", data_dir_suffix(data_dir))
}

/// Path to the user's systemd unit file on Linux for the default unit name.
pub fn systemd_unit_path(home: &Path) -> PathBuf {
    systemd_unit_path_for(home, SYSTEMD_UNIT_NAME)
}

/// Path to a named user systemd unit file on Linux.
pub fn systemd_unit_path_for(home: &Path, unit_name: &str) -> PathBuf {
    home.join(".config")
        .join("systemd")
        .join("user")
        .join(unit_name)
}

/// Path to the user's launchd agent plist on macOS for the default label.
pub fn launchd_plist_path(home: &Path) -> PathBuf {
    launchd_plist_path_for(home, LAUNCHD_LABEL)
}

/// Path to a named user launchd agent plist on macOS.
pub fn launchd_plist_path_for(home: &Path, label: &str) -> PathBuf {
    home.join("Library")
        .join("LaunchAgents")
        .join(format!("{label}.plist"))
}

/// Parsed target (`eva-d` binary and `EVA_HOME` data folder) of an existing start-up unit.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UnitTarget {
    pub daemon_bin: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
}

impl UnitTarget {
    /// Returns `true` when the unit explicitly targets `data_dir`.
    pub fn matches_data_dir(&self, data_dir: &Path) -> bool {
        self.data_dir
            .as_deref()
            .map(|d| paths_match(d, data_dir))
            .unwrap_or(false)
    }

    /// Returns `true` when the unit explicitly targets `daemon_bin`.
    pub fn matches_daemon_bin(&self, daemon_bin: &Path) -> bool {
        self.daemon_bin
            .as_deref()
            .map(|b| paths_match(b, daemon_bin))
            .unwrap_or(false)
    }

    /// Returns `true` when the unit explicitly targets both `daemon_bin` and `data_dir`.
    pub fn matches_both(&self, daemon_bin: &Path, data_dir: &Path) -> bool {
        self.matches_daemon_bin(daemon_bin) && self.matches_data_dir(data_dir)
    }
}

fn unescape_systemd_quoted(raw: &str) -> String {
    let trimmed = raw.trim();
    let inner = if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Parse `ExecStart` and `EVA_HOME` from a Linux systemd user unit file.
pub fn parse_systemd_unit_target(content: &str) -> UnitTarget {
    let mut target = UnitTarget::default();
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("ExecStart=") {
            let val = unescape_systemd_quoted(rest);
            if !val.is_empty() {
                target.daemon_bin = Some(PathBuf::from(val));
            }
        } else if let Some(rest) = trimmed.strip_prefix("Environment=") {
            let val = unescape_systemd_quoted(rest);
            if let Some(home) = val.strip_prefix("EVA_HOME=") {
                if !home.is_empty() {
                    target.data_dir = Some(PathBuf::from(home));
                }
            }
        }
    }
    target
}

fn xml_unescape(raw: &str) -> String {
    raw.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn extract_xml_string(line: &str) -> Option<String> {
    let start = line.find("<string>")? + "<string>".len();
    let end = line[start..].find("</string>")? + start;
    Some(xml_unescape(&line[start..end]))
}

/// Parse `ProgramArguments[0]` and `EVA_HOME` from a macOS launchd plist.
pub fn parse_launchd_plist_target(content: &str) -> UnitTarget {
    let mut target = UnitTarget::default();
    let mut in_program_args = false;
    let mut expect_eva_home = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed == "<key>ProgramArguments</key>" {
            in_program_args = true;
            expect_eva_home = false;
            continue;
        }
        if in_program_args {
            if trimmed == "</array>" {
                in_program_args = false;
            } else if target.daemon_bin.is_none() {
                if let Some(s) = extract_xml_string(trimmed) {
                    if !s.is_empty() {
                        target.daemon_bin = Some(PathBuf::from(s));
                    }
                    in_program_args = false;
                }
            }
            continue;
        }
        if trimmed == "<key>EVA_HOME</key>" {
            expect_eva_home = true;
            continue;
        }
        if expect_eva_home {
            if let Some(s) = extract_xml_string(trimmed) {
                if !s.is_empty() {
                    target.data_dir = Some(PathBuf::from(s));
                }
            }
            expect_eva_home = false;
        }
    }
    target
}

fn unquote_windows_arg(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("\\\"")
        .and_then(|s| s.strip_suffix("\\\""))
        .or_else(|| trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
        .unwrap_or(trimmed)
}

/// Parse `eva-d` binary path and data folder (`--home` or legacy `EVA_HOME=`) from `schtasks /Query`
/// output or a `/TR` command.
pub fn parse_windows_task_target(content: &str) -> UnitTarget {
    let mut target = UnitTarget::default();
    let mut candidate_line = None;
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Task To Run:") {
            candidate_line = Some(rest.trim());
            break;
        }
        if trimmed.contains("EVA_HOME=") || trimmed.contains("--home") {
            candidate_line = Some(trimmed);
            break;
        }
    }
    let Some(cmd) = candidate_line else {
        return target;
    };
    if let Some(idx) = cmd.find("EVA_HOME=") {
        let after = &cmd[idx + "EVA_HOME=".len()..];
        let end = after
            .find("\\\"")
            .or_else(|| after.find('"'))
            .or_else(|| after.find(" &&"))
            .unwrap_or(after.len());
        let val = after[..end].trim();
        if !val.is_empty() {
            target.data_dir = Some(PathBuf::from(val));
        }
        if let Some(and_idx) = after.find("&&") {
            let bin_part = after[and_idx + 2..]
                .trim()
                .trim_matches('"')
                .trim_start_matches("\\\"")
                .trim_end_matches("\\\"")
                .trim_matches('"')
                .trim();
            if !bin_part.is_empty() {
                target.daemon_bin = Some(PathBuf::from(bin_part));
            }
        }
        return target;
    }

    if let Some((bin_raw, home_raw)) = cmd.split_once("--home") {
        let bin_part = unquote_windows_arg(bin_raw);
        if !bin_part.is_empty() {
            target.daemon_bin = Some(PathBuf::from(bin_part));
        }
        let after_flag = home_raw.trim_start();
        let after_eq = after_flag
            .strip_prefix('=')
            .map(str::trim_start)
            .unwrap_or(after_flag);
        let home_val = if let Some(quoted) = after_eq.strip_prefix('"') {
            quoted.split('"').next().unwrap_or("").trim()
        } else {
            after_eq.trim_matches('"').trim()
        };
        if !home_val.is_empty() {
            target.data_dir = Some(PathBuf::from(home_val));
        }
    }
    target
}

fn escape_systemd_quoted(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn format_systemd_exec(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if raw
        .chars()
        .any(|c| c.is_whitespace() || c == '"' || c == '\\' || c == '\'')
    {
        format!("\"{}\"", escape_systemd_quoted(&raw))
    } else {
        raw.into_owned()
    }
}

/// Render the Linux systemd user service unit pointing at `daemon_bin` and `data_dir`.
pub fn render_systemd_unit(daemon_bin: &Path, data_dir: &Path) -> String {
    let exec_start = format_systemd_exec(daemon_bin);
    let eva_home = escape_systemd_quoted(&data_dir.to_string_lossy());
    // A removed package takes the program away. Then nothing starts, and nothing tries again.
    let program = daemon_bin.to_string_lossy().replace('%', "%%");
    format!(
        "[Unit]\n\
         Description=Eva personal assistant daemon\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         ConditionPathExists={program}\n\
         \n\
         [Service]\n\
         Type=simple\n\
         ExecStart={exec_start}\n\
         Environment=\"EVA_HOME={eva_home}\"\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n"
    )
}

fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c => out.push(c),
        }
    }
    out
}

/// Render the macOS launchd agent plist pointing at `daemon_bin` and `data_dir` with the default label.
pub fn render_launchd_plist(daemon_bin: &Path, data_dir: &Path) -> String {
    render_launchd_plist_with_label(LAUNCHD_LABEL, daemon_bin, data_dir)
}

/// Render a macOS launchd agent plist with a specific `label`, `daemon_bin`, and `data_dir`.
pub fn render_launchd_plist_with_label(
    label: &str,
    daemon_bin: &Path,
    data_dir: &Path,
) -> String {
    let label_escaped = xml_escape(label);
    let bin = xml_escape(&daemon_bin.to_string_lossy());
    let home = xml_escape(&data_dir.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \t<key>Label</key>\n\
         \t<string>{label_escaped}</string>\n\
         \t<key>ProgramArguments</key>\n\
         \t<array>\n\
         \t\t<string>{bin}</string>\n\
         \t</array>\n\
         \t<key>EnvironmentVariables</key>\n\
         \t<dict>\n\
         \t\t<key>EVA_HOME</key>\n\
         \t\t<string>{home}</string>\n\
         \t</dict>\n\
         \t<key>RunAtLoad</key>\n\
         \t<true/>\n\
         \t<key>KeepAlive</key>\n\
         \t<true/>\n\
         </dict>\n\
         </plist>\n"
    )
}

fn sanitize_windows_quoted_path(path: &Path) -> String {
    let mut clean = path.to_string_lossy().replace('"', "");
    // Avoid ending a quoted argument with `\"`, while keeping bare drive roots like `C:\`.
    while clean.ends_with('\\') && !(clean.len() <= 3 && clean.ends_with(":\\")) {
        clean.pop();
    }
    clean
}

/// Build the `/TR` command string for the per-user Windows sign-in scheduled task.
pub fn windows_task_tr(daemon_bin: &Path, data_dir: &Path) -> String {
    let bin = sanitize_windows_quoted_path(daemon_bin);
    let home = sanitize_windows_quoted_path(data_dir);
    format!("\"{bin}\" --home \"{home}\"")
}

/// Build the `schtasks` argument list to query whether Eva's default Windows sign-in task exists.
pub fn windows_query_task_args() -> Vec<String> {
    windows_query_task_args_for(WINDOWS_TASK_NAME)
}

/// Build the `schtasks` argument list to query a named Windows sign-in task.
pub fn windows_query_task_args_for(task_name: &str) -> Vec<String> {
    vec![
        "/Query".to_string(),
        "/TN".to_string(),
        task_name.to_string(),
    ]
}

/// Build the `schtasks` argument list to inspect a named Windows sign-in task in verbose list format.
pub fn windows_query_task_verbose_args_for(task_name: &str) -> Vec<String> {
    vec![
        "/Query".to_string(),
        "/TN".to_string(),
        task_name.to_string(),
        "/FO".to_string(),
        "LIST".to_string(),
        "/V".to_string(),
    ]
}

/// Build the `schtasks` argument list to create or update Eva's default per-user Windows sign-in task.
pub fn windows_create_task_args(daemon_bin: &Path, data_dir: &Path) -> Vec<String> {
    windows_create_task_args_for(WINDOWS_TASK_NAME, daemon_bin, data_dir)
}

/// Build the `schtasks` argument list to create a named per-user Windows sign-in task.
pub fn windows_create_task_args_for(
    task_name: &str,
    daemon_bin: &Path,
    data_dir: &Path,
) -> Vec<String> {
    vec![
        "/Create".to_string(),
        "/F".to_string(),
        "/SC".to_string(),
        "ONLOGON".to_string(),
        "/RL".to_string(),
        "LIMITED".to_string(),
        "/TN".to_string(),
        task_name.to_string(),
        "/TR".to_string(),
        windows_task_tr(daemon_bin, data_dir),
    ]
}

/// Build the `schtasks` argument list to remove Eva's default per-user Windows sign-in task.
pub fn windows_delete_task_args() -> Vec<String> {
    windows_delete_task_args_for(WINDOWS_TASK_NAME)
}

/// Build the `schtasks` argument list to remove a named per-user Windows sign-in task.
pub fn windows_delete_task_args_for(task_name: &str) -> Vec<String> {
    vec![
        "/Delete".to_string(),
        "/TN".to_string(),
        task_name.to_string(),
        "/F".to_string(),
    ]
}

/// Build the `schtasks` argument list to start Eva's default per-user Windows sign-in task.
pub fn windows_run_task_args() -> Vec<String> {
    windows_run_task_args_for(WINDOWS_TASK_NAME)
}

/// Build the `schtasks` argument list to start a named per-user Windows sign-in task.
pub fn windows_run_task_args_for(task_name: &str) -> Vec<String> {
    vec![
        "/Run".to_string(),
        "/TN".to_string(),
        task_name.to_string(),
    ]
}

/// Build the `schtasks` argument list to stop Eva's default per-user Windows sign-in task.
pub fn windows_end_task_args() -> Vec<String> {
    windows_end_task_args_for(WINDOWS_TASK_NAME)
}

/// Build the `schtasks` argument list to stop a named per-user Windows sign-in task.
pub fn windows_end_task_args_for(task_name: &str) -> Vec<String> {
    vec![
        "/End".to_string(),
        "/TN".to_string(),
        task_name.to_string(),
    ]
}

fn toml_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('"');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Render a safe first-time `eva.toml` configuration listening on the default port (`4310`).
///
/// The daemon listens on loopback only, has no chat services enabled, and writes the
/// `[[lanes]]` list with the local lane enabled only when a healthy local model server was
/// discovered.
pub fn render_default_config(local_model: Option<&LocalModelChoice>) -> String {
    render_default_config_on_port(local_model, DEFAULT_BIND_PORT)
}

/// Render a safe first-time `eva.toml` configuration listening on `127.0.0.1:<port>`.
pub fn render_default_config_on_port(local_model: Option<&LocalModelChoice>, port: u16) -> String {
    render_config_with_options(local_model, port, ChatEngineChoice::Harness, None)
}

/// Render a first-time `eva.toml` configuration with an explicit chat engine choice
/// (`"harness"` or `"freehand"`) and optional `[freehand]` configuration block.
pub fn render_config_with_options(
    local_model: Option<&LocalModelChoice>,
    port: u16,
    chat_engine: ChatEngineChoice,
    freehand: Option<&FreehandConfigOptions>,
) -> String {
    let local_lane = match local_model {
        Some(choice) => format!(
            "[[lanes]]\n\
             id = \"local\"\n\
             label = {}\n\
             kind = \"openai\"\n\
             enabled = true\n\
             base_url = {}\n\
             model = {}\n",
            toml_string(&choice.label),
            toml_string(&choice.base_url),
            toml_string(&choice.model),
        ),
        None => "[[lanes]]\n\
                 id = \"local\"\n\
                 label = \"Local model\"\n\
                 kind = \"openai\"\n\
                 enabled = false\n\
                 base_url = \"http://127.0.0.1:11434/v1\"\n\
                 model = \"\"\n"
            .to_string(),
    };

    let effective_freehand = match (chat_engine, freehand) {
        (_, Some(fh)) => Some(fh.clone()),
        (ChatEngineChoice::Freehand, None) => Some(FreehandConfigOptions {
            enabled: true,
            model: None,
            effort: None,
            provider: None,
            local_lane: local_model.map(|_| "local".to_string()),
        }),
        (ChatEngineChoice::Harness, None) => None,
    };

    let freehand_block = match effective_freehand {
        Some(fh) => {
            let mut block = format!("\n[freehand]\nenabled = {}\n", fh.enabled);
            if let Some(model) = fh.model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                block.push_str(&format!("model = {}\n", toml_string(model)));
            }
            if let Some(effort) = fh.effort.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                block.push_str(&format!("effort = {}\n", toml_string(effort)));
            }
            if let Some(provider) = fh.provider.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                block.push_str(&format!("provider = {}\n", toml_string(provider)));
            }
            if let Some(lane) = fh
                .local_lane
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                block.push_str(&format!("local_lane = {}\n", toml_string(lane)));
            }
            block
        }
        None => String::new(),
    };

    let engine_str = chat_engine.as_str();

    format!(
        "# Default Eva configuration created by first-time setup.\n\
         # Listening on this computer only; no chat services are connected.\n\
         \n\
         # Chat engine for conversations: \"harness\" uses Eva's own harness, \"freehand\" uses Microsoft FreeHand (\"classic\" is also supported).\n\
         chat_engine = \"{engine_str}\"\n\
         \n\
         # Extra words or names that start a live tool look-up (added to the built-in general words).\n\
         live_lookup_words = []\n\
         \n\
         [router]\n\
         # Extra seconds a command-line model lane may run past its own limit (0 stops at the limit).\n\
         cli_timeout_grace_secs = 0\n\
         \n\
         [evidence_gate]\n\
         # Number of final judge calls run by the automatic evidence check.\n\
         judges = 1\n\
         # Overall time limit in seconds for one evidence check before it holds the draft.\n\
         timeout_secs = 60\n\
         # Run the two extra Stage 1 small check agents before the final judge.\n\
         small_checks = false\n\
         \n\
         [server]\n\
         bind = \"{DEFAULT_BIND_HOST}:{port}\"\n\
         local_socket = true\n\
         \n\
         [telegram]\n\
         enabled = false\n\
         {freehand_block}\n\
         {local_lane}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_systemd_unit_text() {
        let unit = render_systemd_unit(
            Path::new("/usr/local/bin/eva-d"),
            Path::new("/home/user/.eva-runtime"),
        );
        let expected = "\
[Unit]
Description=Eva personal assistant daemon
After=network-online.target
Wants=network-online.target
ConditionPathExists=/usr/local/bin/eva-d

[Service]
Type=simple
ExecStart=/usr/local/bin/eva-d
Environment=\"EVA_HOME=/home/user/.eva-runtime\"
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
";
        assert_eq!(unit, expected);
    }

    #[test]
    fn quotes_systemd_paths_with_spaces() {
        let unit = render_systemd_unit(
            Path::new("/opt/My Apps/eva-d"),
            Path::new("/home/user/Eva Data"),
        );
        assert!(unit.contains("ExecStart=\"/opt/My Apps/eva-d\"\n"));
        assert!(unit.contains("Environment=\"EVA_HOME=/home/user/Eva Data\"\n"));
    }

    #[test]
    fn pins_launchd_plist_text() {
        let plist = render_launchd_plist(
            Path::new("/usr/local/bin/eva-d"),
            Path::new("/Users/user/.eva-runtime"),
        );
        let expected = "\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
\t<key>Label</key>
\t<string>dev.eva.daemon</string>
\t<key>ProgramArguments</key>
\t<array>
\t\t<string>/usr/local/bin/eva-d</string>
\t</array>
\t<key>EnvironmentVariables</key>
\t<dict>
\t\t<key>EVA_HOME</key>
\t\t<string>/Users/user/.eva-runtime</string>
\t</dict>
\t<key>RunAtLoad</key>
\t<true/>
\t<key>KeepAlive</key>
\t<true/>
</dict>
</plist>
";
        assert_eq!(plist, expected);
    }

    #[test]
    fn escapes_xml_in_launchd_plist() {
        let plist = render_launchd_plist(
            Path::new("/Applications/Eva & Co/eva-d"),
            Path::new("/Users/user/Eva <data>"),
        );
        assert!(plist.contains("<string>/Applications/Eva &amp; Co/eva-d</string>"));
        assert!(plist.contains("<string>/Users/user/Eva &lt;data&gt;</string>"));
    }

    #[test]
    fn default_config_without_local_model_disables_all_lanes() {
        let cfg = render_default_config(None);
        assert!(cfg.contains("chat_engine = \"harness\""));
        assert!(cfg.contains("\"classic\""));
        assert!(cfg.contains("bind = \"127.0.0.1:4310\""));
        assert!(cfg.contains("[telegram]\nenabled = false"));
        assert!(cfg.contains("[[lanes]]"));
        assert!(cfg.contains("id = \"local\""));
        assert!(cfg.contains("kind = \"openai\""));
        assert!(cfg.contains("enabled = false"));
        assert!(!cfg.contains("[models."));
    }

    #[cfg(unix)]
    #[test]
    fn paths_match_handles_symlinks_to_existing_and_pending_paths() {
        use std::os::unix::fs::symlink;
        use std::time::{SystemTime, UNIX_EPOCH};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "eva-setup-symlink-test-{}-{nanos}",
            std::process::id()
        ));
        let real_dir = root.join("real");
        let link_dir = root.join("link");
        std::fs::create_dir_all(&real_dir).unwrap();
        symlink(&real_dir, &link_dir).unwrap();

        assert!(paths_match(&real_dir, &link_dir));
        assert!(paths_match(
            &real_dir.join("pending-subdir"),
            &link_dir.join("pending-subdir")
        ));
        assert!(!paths_match(
            &real_dir.join("one"),
            &link_dir.join("two")
        ));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn default_config_with_local_model_enables_only_local_lane() {
        let choice = LocalModelChoice {
            label: "Ollama".into(),
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "qwen2.5:7b".into(),
        };
        let cfg = render_default_config(Some(&choice));
        assert!(cfg.contains("[[lanes]]"));
        assert!(cfg.contains("id = \"local\""));
        assert!(cfg.contains("kind = \"openai\""));
        assert!(cfg.contains("enabled = true"));
        assert!(cfg.contains("label = \"Ollama\""));
        assert!(cfg.contains("base_url = \"http://127.0.0.1:11434/v1\""));
        assert!(cfg.contains("model = \"qwen2.5:7b\""));
        assert!(!cfg.contains("[models."));
    }

    #[test]
    fn default_config_includes_compatibility_keys_with_comments() {
        let cfg = render_default_config(None);
        assert!(cfg.contains("live_lookup_words = []"), "{cfg}");
        assert!(cfg.contains("[router]\n# "), "{cfg}");
        assert!(cfg.contains("cli_timeout_grace_secs = 0"), "{cfg}");
        assert!(cfg.contains("[evidence_gate]\n# "), "{cfg}");
        assert!(cfg.contains("judges = 1"), "{cfg}");
        assert!(cfg.contains("timeout_secs = 60"), "{cfg}");
        assert!(cfg.contains("small_checks = false"), "{cfg}");
    }

    #[test]
    fn default_config_local_openai_lane_does_not_override_600s_silence_default() {
        let choice = LocalModelChoice {
            label: "Demo Server".into(),
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "demo-model".into(),
        };
        for cfg in [render_default_config(None), render_default_config(Some(&choice))] {
            let lane_section = cfg
                .split("[[lanes]]")
                .nth(1)
                .expect("expected [[lanes]] section in rendered default config");
            assert!(
                !lane_section.contains("timeout_secs =") || lane_section.contains("timeout_secs = 600"),
                "setup template must not override local lane silence default below 600s:\n{lane_section}"
            );
        }
    }

    #[test]
    fn pins_windows_schtasks_command_lines() {
        let bin = Path::new(r"C:\Program Files\Eva\eva-d.exe");
        let data = Path::new(r"C:\Users\user\.eva-runtime");

        assert_eq!(
            windows_query_task_args(),
            vec!["/Query", "/TN", WINDOWS_TASK_NAME]
        );
        assert_eq!(
            windows_create_task_args(bin, data),
            vec![
                "/Create",
                "/F",
                "/SC",
                "ONLOGON",
                "/RL",
                "LIMITED",
                "/TN",
                WINDOWS_TASK_NAME,
                "/TR",
                r#""C:\Program Files\Eva\eva-d.exe" --home "C:\Users\user\.eva-runtime""#,
            ]
        );
        assert_eq!(
            windows_delete_task_args(),
            vec!["/Delete", "/TN", WINDOWS_TASK_NAME, "/F"]
        );
    }

    #[test]
    fn parse_windows_task_target_accepts_direct_and_legacy_formats() {
        let bin = Path::new(r"C:\Program Files\Eva\eva-d.exe");
        let data = Path::new(r"C:\Users\user\Eva Data");

        let direct = format!("Task To Run:     {}\n", windows_task_tr(bin, data));
        assert!(parse_windows_task_target(&direct).matches_both(bin, data));

        let raw_tr = windows_task_tr(bin, data);
        assert!(parse_windows_task_target(&raw_tr).matches_both(bin, data));

        let legacy = format!(
            "Task To Run: cmd.exe /c \"set \\\"EVA_HOME={}\\\" && \\\"{}\\\"\"\n",
            data.display(),
            bin.display()
        );
        assert!(parse_windows_task_target(&legacy).matches_both(bin, data));
    }
}

//! Settings file loading and `eva settings show|set|unset`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use eva_model_vertex::{ThinkingLevel, DEFAULT_LOCATION, DEFAULT_THINKING_ROOM_TOKENS};
use eva_setup::{RealHost, SetupHost, CONFIG_FILE_NAME};
use serde::{Deserialize, Serialize};
use toml_edit::{Array, DocumentMut, Item};

use crate::setup_cmd::daemon_data_dir;
use crate::{emit_error, eva_data_dir, out_line, print_json, Style};

pub const SETTINGS_FILE_NAME: &str = "settings.toml";

const KNOWN_SETTING_NAMES: [&str; 10] = [
    "chat_engine",
    "model.provider",
    "vertex.project",
    "vertex.location",
    "vertex.model",
    "vertex.thinking_level",
    "vertex.thinking_room_tokens",
    "web.reader_url",
    "web.reader_key_env",
    "web.allow_hosts",
];

#[derive(Subcommand)]
pub enum SettingsAction {
    /// Print the settings currently in effect and where each value came from.
    Show,

    /// Set one setting in settings.toml, keeping existing comments.
    Set {
        /// Setting name from `eva settings show` (for example: model.provider).
        name: String,

        /// New value for the setting.
        value: String,
    },

    /// Remove one setting from settings.toml so it falls back to its default.
    Unset {
        /// Setting name from `eva settings show` (for example: vertex.model).
        name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Local,
    Vertex,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Local => "local",
            Provider::Vertex => "vertex",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Ok(Provider::Local),
            "vertex" => Ok(Provider::Vertex),
            other => Err(format!(
                "Invalid model provider `{other}`; expected \"local\" or \"vertex\"."
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueSource {
    Default,
    SettingsFile,
    Session,
    Flag,
}

impl ValueSource {
    pub fn label(self) -> &'static str {
        match self {
            ValueSource::Default => "default",
            ValueSource::SettingsFile => "settings file",
            ValueSource::Session => "session",
            ValueSource::Flag => "flag",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct SourcedValue<T> {
    pub value: T,
    pub source: ValueSource,
}

#[derive(Debug, Default, Deserialize)]
struct SettingsFile {
    #[serde(default)]
    model: ModelSection,
    #[serde(default)]
    vertex: VertexSection,
    #[serde(default)]
    web: WebSection,
}

#[derive(Debug, Default, Deserialize)]
struct WebSection {
    reader_url: Option<String>,
    reader_key_env: Option<String>,
    allow_hosts: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
struct ModelSection {
    provider: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct VertexSection {
    project: Option<String>,
    location: Option<String>,
    model: Option<String>,
    thinking_level: Option<String>,
    thinking_room_tokens: Option<u32>,
}

#[derive(Debug, Default, Clone)]
pub struct SettingsOverrides {
    pub provider: Option<Provider>,
    pub project: Option<String>,
    pub location: Option<String>,
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub session_provider: Option<Provider>,
    pub session_model: Option<String>,
}

#[derive(Debug, Clone)]
pub struct EffectiveSettings {
    pub settings_path: PathBuf,
    pub settings_file_exists: bool,
    pub provider: SourcedValue<Provider>,
    pub vertex_project: SourcedValue<Option<String>>,
    pub vertex_location: SourcedValue<String>,
    pub vertex_model: SourcedValue<Option<String>>,
    pub vertex_thinking_level: SourcedValue<ThinkingLevel>,
    pub vertex_thinking_room_tokens: SourcedValue<u32>,
    pub web_reader_url: SourcedValue<Option<String>>,
    pub web_reader_key_env: SourcedValue<Option<String>>,
    pub web_allow_hosts: SourcedValue<Vec<String>>,
}

#[derive(Serialize)]
struct SettingsShowOutput {
    settings_path: String,
    settings_file_exists: bool,
    chat_engine: SourcedValue<String>,
    model: ModelShowOutput,
    vertex: VertexShowOutput,
    web: WebShowOutput,
}

#[derive(Serialize)]
struct WebShowOutput {
    reader_url: SourcedValue<Option<String>>,
    reader_key_env: SourcedValue<Option<String>>,
    allow_hosts: SourcedValue<Vec<String>>,
}

#[derive(Serialize)]
struct ModelShowOutput {
    provider: SourcedValue<String>,
}

#[derive(Serialize)]
struct VertexShowOutput {
    project: SourcedValue<Option<String>>,
    location: SourcedValue<String>,
    model: SourcedValue<Option<String>>,
    thinking_level: SourcedValue<String>,
    thinking_room_tokens: SourcedValue<u32>,
}

pub fn settings_path() -> PathBuf {
    eva_data_dir().join(SETTINGS_FILE_NAME)
}
fn line_col_from_offset(txt: &str, byte_offset: usize) -> (usize, usize) {
    let mut line = 1usize;
    let mut col = 1usize;
    for (idx, ch) in txt.char_indices() {
        if idx >= byte_offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

fn format_settings_error_sentence(
    path: &Path,
    txt: &str,
    span_start: Option<usize>,
    raw_message: &str,
) -> String {
    let (line, col) = span_start
        .map(|offset| line_col_from_offset(txt, offset))
        .unwrap_or((1, 1));
    let reason = raw_message
        .replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let reason = reason.trim_end_matches('.');
    format!(
        "Settings file {} could not be read at line {line}, column {col}: {reason}.",
        path.display()
    )
}

pub(crate) fn format_toml_parse_error(path: &Path, txt: &str, err: &toml::de::Error) -> String {
    format_settings_error_sentence(path, txt, err.span().map(|s| s.start), err.message())
}

pub(crate) fn format_toml_edit_parse_error(
    path: &Path,
    txt: &str,
    err: &toml_edit::TomlError,
) -> String {
    format_settings_error_sentence(path, txt, err.span().map(|s| s.start), err.message())
}


pub fn load_settings(overrides: &SettingsOverrides) -> Result<EffectiveSettings, String> {
    load_settings_from_path(&settings_path(), overrides)
}

pub fn load_settings_from_path(
    path: &Path,
    overrides: &SettingsOverrides,
) -> Result<EffectiveSettings, String> {
    let (file, exists) = if path.is_file() {
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("Could not read settings file '{}': {e}", path.display()))?;
        let parsed: SettingsFile = toml::from_str(&raw)
            .map_err(|e| format_toml_parse_error(path, &raw, &e))?;
        (parsed, true)
    } else {
        (SettingsFile::default(), false)
    };

    // Provider: Flag > Session > SettingsFile > Default(Local)
    let provider = if let Some(p) = overrides.provider {
        SourcedValue {
            value: p,
            source: ValueSource::Flag,
        }
    } else if let Some(p) = overrides.session_provider {
        SourcedValue {
            value: p,
            source: ValueSource::Session,
        }
    } else if let Some(raw) = file.model.provider.as_deref() {
        SourcedValue {
            value: Provider::parse(raw)?,
            source: ValueSource::SettingsFile,
        }
    } else {
        SourcedValue {
            value: Provider::Local,
            source: ValueSource::Default,
        }
    };

    // Vertex project: Flag > SettingsFile > None
    let vertex_project = if let Some(p) = non_empty(overrides.project.as_deref()) {
        SourcedValue {
            value: Some(p),
            source: ValueSource::Flag,
        }
    } else if let Some(p) = non_empty(file.vertex.project.as_deref()) {
        SourcedValue {
            value: Some(p),
            source: ValueSource::SettingsFile,
        }
    } else {
        SourcedValue {
            value: None,
            source: ValueSource::Default,
        }
    };

    // Vertex location: Flag > SettingsFile > Default("global")
    let vertex_location = if let Some(loc) = non_empty(overrides.location.as_deref()) {
        SourcedValue {
            value: loc,
            source: ValueSource::Flag,
        }
    } else if let Some(loc) = non_empty(file.vertex.location.as_deref()) {
        SourcedValue {
            value: loc,
            source: ValueSource::SettingsFile,
        }
    } else {
        SourcedValue {
            value: DEFAULT_LOCATION.to_string(),
            source: ValueSource::Default,
        }
    };

    // Vertex model: Flag > Session (when session provider is Vertex) > SettingsFile > None
    let vertex_model = if let Some(m) = non_empty(overrides.model.as_deref()) {
        SourcedValue {
            value: Some(m),
            source: ValueSource::Flag,
        }
    } else if overrides.session_provider == Some(Provider::Vertex) {
        if let Some(m) = non_empty(overrides.session_model.as_deref()) {
            SourcedValue {
                value: Some(m),
                source: ValueSource::Session,
            }
        } else if let Some(m) = non_empty(file.vertex.model.as_deref()) {
            SourcedValue {
                value: Some(m),
                source: ValueSource::SettingsFile,
            }
        } else {
            SourcedValue {
                value: None,
                source: ValueSource::Default,
            }
        }
    } else if let Some(m) = non_empty(file.vertex.model.as_deref()) {
        SourcedValue {
            value: Some(m),
            source: ValueSource::SettingsFile,
        }
    } else {
        SourcedValue {
            value: None,
            source: ValueSource::Default,
        }
    };

    // Vertex thinking level: Flag > SettingsFile > Default
    let vertex_thinking_level = if let Some(raw) = overrides.thinking.as_deref() {
        SourcedValue {
            value: ThinkingLevel::parse(raw).map_err(|e| e.to_string())?,
            source: ValueSource::Flag,
        }
    } else if let Some(raw) = file.vertex.thinking_level.as_deref() {
        SourcedValue {
            value: ThinkingLevel::parse(raw).map_err(|e| e.to_string())?,
            source: ValueSource::SettingsFile,
        }
    } else {
        SourcedValue {
            value: ThinkingLevel::Default,
            source: ValueSource::Default,
        }
    };

    // Vertex thinking room tokens: SettingsFile > Default(8192)
    let vertex_thinking_room_tokens = if let Some(tokens) = file.vertex.thinking_room_tokens {
        SourcedValue {
            value: tokens,
            source: ValueSource::SettingsFile,
        }
    } else {
        SourcedValue {
            value: DEFAULT_THINKING_ROOM_TOKENS,
            source: ValueSource::Default,
        }
    };

    // Web reader URL: SettingsFile > Default(None -> built-in reader)
    let web_reader_url = if let Some(url) = non_empty(file.web.reader_url.as_deref()) {
        SourcedValue {
            value: Some(url),
            source: ValueSource::SettingsFile,
        }
    } else {
        SourcedValue {
            value: None,
            source: ValueSource::Default,
        }
    };

    // Web reader API key env var name: SettingsFile > Default(None)
    let web_reader_key_env = if let Some(env_name) = non_empty(file.web.reader_key_env.as_deref()) {
        SourcedValue {
            value: Some(env_name),
            source: ValueSource::SettingsFile,
        }
    } else {
        SourcedValue {
            value: None,
            source: ValueSource::Default,
        }
    };

    // Allowed non-public hostnames for read_page: SettingsFile > Default([])
    let web_allow_hosts = if let Some(hosts) = file.web.allow_hosts {
        let cleaned: Vec<String> = hosts
            .into_iter()
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty())
            .collect();
        if cleaned.is_empty() {
            SourcedValue {
                value: Vec::new(),
                source: ValueSource::Default,
            }
        } else {
            SourcedValue {
                value: cleaned,
                source: ValueSource::SettingsFile,
            }
        }
    } else {
        SourcedValue {
            value: Vec::new(),
            source: ValueSource::Default,
        }
    };

    Ok(EffectiveSettings {
        settings_path: path.to_path_buf(),
        settings_file_exists: exists,
        provider,
        vertex_project,
        vertex_location,
        vertex_model,
        vertex_thinking_level,
        vertex_thinking_room_tokens,
        web_reader_url,
        web_reader_key_env,
        web_allow_hosts,
    })
}

fn non_empty(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn thinking_level_display(level: ThinkingLevel) -> &'static str {
    match level {
        ThinkingLevel::Default => "",
        ThinkingLevel::Low => "low",
        ThinkingLevel::Medium => "medium",
        ThinkingLevel::High => "high",
        ThinkingLevel::XHigh => "xhigh",
        ThinkingLevel::Max => "max",
    }
}

#[derive(Serialize)]
struct SettingsSetOutput {
    settings_path: String,
    name: String,
    value: String,
}

#[derive(Serialize)]
struct SettingsUnsetOutput {
    settings_path: String,
    name: String,
    removed: bool,
}

pub(crate) fn daemon_config_path() -> PathBuf {
    let host = RealHost::new();
    daemon_data_dir(&host.home_dir()).join(CONFIG_FILE_NAME)
}

pub(crate) fn parse_chat_engine(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "harness" => Ok("harness"),
        "classic" => Ok("classic"),
        other => Err(format!(
            "Invalid chat_engine '{other}'; expected \"harness\" or \"classic\"."
        )),
    }
}

pub(crate) fn read_chat_engine_from_config(config_path: &Path) -> Result<SourcedValue<String>, String> {
    if !config_path.is_file() {
        return Ok(SourcedValue {
            value: "classic".to_string(),
            source: ValueSource::Default,
        });
    }
    let raw = fs::read_to_string(config_path)
        .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?;
    let parsed: toml::Value = toml::from_str(&raw)
        .map_err(|e| format_toml_parse_error(config_path, &raw, &e))?;
    match parsed.get("chat_engine") {
        None => Ok(SourcedValue {
            value: "classic".to_string(),
            source: ValueSource::Default,
        }),
        Some(toml::Value::String(s)) => {
            let canonical = parse_chat_engine(s)?;
            Ok(SourcedValue {
                value: canonical.to_string(),
                source: ValueSource::SettingsFile,
            })
        }
        Some(_) => Err(format!(
            "Invalid chat_engine in '{}'; expected \"harness\" or \"classic\".",
            config_path.display()
        )),
    }
}

/// The page-reading service Eva's own chat (`eva-d`) is set to use: `reader_url` and
/// `reader_key_env` under `[web]` in `eva.toml`. `eva-d` reads them from that file only, and
/// `eva chat` and `eva run` read theirs from `settings.toml` only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DaemonWebReader {
    pub reader_url: Option<String>,
    pub reader_key_env: Option<String>,
}

/// Read `[web].reader_url` and `[web].reader_key_env` from the daemon's `eva.toml`.
///
/// A missing file, a missing `[web]` table and empty values all mean "not set", as they do for
/// `eva-d`.
pub(crate) fn read_web_reader_from_config(config_path: &Path) -> Result<DaemonWebReader, String> {
    if !config_path.is_file() {
        return Ok(DaemonWebReader::default());
    }
    let raw = fs::read_to_string(config_path).map_err(|e| {
        format!(
            "Could not read config file '{}': {e}",
            config_path.display()
        )
    })?;
    let parsed: toml::Value =
        toml::from_str(&raw).map_err(|e| format_toml_parse_error(config_path, &raw, &e))?;
    let web = match parsed.get("web") {
        None => return Ok(DaemonWebReader::default()),
        Some(toml::Value::Table(table)) => table,
        Some(_) => {
            return Err(format!(
                "Invalid `web` in '{}'; expected a `[web]` section.",
                config_path.display()
            ))
        }
    };
    let text = |key: &str| -> Result<Option<String>, String> {
        match web.get(key) {
            None => Ok(None),
            Some(toml::Value::String(s)) => Ok(non_empty(Some(s))),
            Some(_) => Err(format!(
                "Invalid `{key}` under `[web]` in '{}'; expected text in quotes.",
                config_path.display()
            )),
        }
    };
    Ok(DaemonWebReader {
        reader_url: text("reader_url")?,
        reader_key_env: text("reader_key_env")?,
    })
}

/// The line `eva settings set web.reader_url` prints after a successful set, so nobody expects
/// it to change Eva's own chat.
pub(crate) fn reader_url_scope_note(daemon_config: &Path) -> String {
    format!(
        "This is for `eva chat` and `eva run`. Eva's own chat reads `[web]` in {}.",
        daemon_config.display()
    )
}

pub(crate) fn set_chat_engine_in_config(config_path: &Path, raw_value: &str) -> Result<String, String> {
    let canonical = parse_chat_engine(raw_value)?;
    let existing = if config_path.is_file() {
        fs::read_to_string(config_path)
            .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?
    } else {
        String::new()
    };
    let mut doc = existing
        .parse::<DocumentMut>()
        .map_err(|e| format_toml_edit_parse_error(config_path, &existing, &e))?;
    doc["chat_engine"] = toml_edit::value(canonical);

    if let Some(parent) = config_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Could not create config folder '{}': {e}",
                    parent.display()
                )
            })?;
        }
    }
    fs::write(config_path, doc.to_string())
        .map_err(|e| format!("Could not write config file '{}': {e}", config_path.display()))?;
    Ok(canonical.to_string())
}

pub(crate) fn unset_chat_engine_in_config(config_path: &Path) -> Result<bool, String> {
    if !config_path.is_file() {
        return Ok(false);
    }
    let existing = fs::read_to_string(config_path)
        .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?;
    let mut doc = existing
        .parse::<DocumentMut>()
        .map_err(|e| format_toml_edit_parse_error(config_path, &existing, &e))?;
    let removed = doc.remove("chat_engine").is_some();
    if removed {
        fs::write(config_path, doc.to_string())
            .map_err(|e| format!("Could not write config file '{}': {e}", config_path.display()))?;
    }
    Ok(removed)
}

pub fn run_settings(action: SettingsAction, json: bool, style: &Style) -> io::Result<ExitCode> {
    match action {
        SettingsAction::Show => run_settings_show(json, style),
        SettingsAction::Set { name, value } => {
            if name.trim() == "chat_engine" {
                run_chat_engine_set(&daemon_config_path(), &value, json, style)
            } else {
                run_settings_set(&settings_path(), &name, &value, json, style)
            }
        }
        SettingsAction::Unset { name } => {
            if name.trim() == "chat_engine" {
                run_chat_engine_unset(&daemon_config_path(), json, style)
            } else {
                run_settings_unset(&settings_path(), &name, json, style)
            }
        }
    }
}

fn run_chat_engine_set(
    config_path: &Path,
    value: &str,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let canonical = match set_chat_engine_in_config(config_path, value) {
        Ok(v) => v,
        Err(msg) => return emit_error(&msg, json, 2),
    };
    if json {
        return print_json(&SettingsSetOutput {
            settings_path: config_path.to_string_lossy().into_owned(),
            name: "chat_engine".to_string(),
            value: canonical,
        });
    }
    out_line(&style.green(&format!(
        "Set chat_engine = {canonical} in {}.",
        config_path.display()
    )))?;
    Ok(ExitCode::SUCCESS)
}

fn run_chat_engine_unset(
    config_path: &Path,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let removed = match unset_chat_engine_in_config(config_path) {
        Ok(r) => r,
        Err(msg) => return emit_error(&msg, json, 2),
    };
    if json {
        return print_json(&SettingsUnsetOutput {
            settings_path: config_path.to_string_lossy().into_owned(),
            name: "chat_engine".to_string(),
            removed,
        });
    }
    if removed {
        out_line(&style.green(&format!(
            "Unset chat_engine in {} (reverted to default).",
            config_path.display()
        )))?;
    } else {
        out_line(&format!(
            "chat_engine was not set in {}.",
            config_path.display()
        ))?;
    }
    Ok(ExitCode::SUCCESS)
}

enum SettingValue {
    Str(String),
    Int(i64),
    StrList(Vec<String>),
}

impl SettingValue {
    fn display_text(&self) -> String {
        match self {
            SettingValue::Str(s) => s.clone(),
            SettingValue::Int(n) => n.to_string(),
            SettingValue::StrList(list) => list.join(", "),
        }
    }

    fn to_toml_item(&self) -> Item {
        match self {
            SettingValue::Str(s) => toml_edit::value(s.as_str()),
            SettingValue::Int(n) => toml_edit::value(*n),
            SettingValue::StrList(list) => {
                let mut arr = Array::new();
                for item in list {
                    arr.push(item.as_str());
                }
                toml_edit::value(arr)
            }
        }
    }
}

fn parse_setting_key(name: &str) -> Result<(&'static str, &'static str), String> {
    match name.trim() {
        "model.provider" => Ok(("model", "provider")),
        "vertex.project" => Ok(("vertex", "project")),
        "vertex.location" => Ok(("vertex", "location")),
        "vertex.model" => Ok(("vertex", "model")),
        "vertex.thinking_level" => Ok(("vertex", "thinking_level")),
        "vertex.thinking_room_tokens" => Ok(("vertex", "thinking_room_tokens")),
        "web.reader_url" => Ok(("web", "reader_url")),
        "web.reader_key_env" => Ok(("web", "reader_key_env")),
        "web.allow_hosts" => Ok(("web", "allow_hosts")),
        other => Err(format!(
            "Unknown setting '{other}'. Valid settings are: {}.",
            KNOWN_SETTING_NAMES.join(", ")
        )),
    }
}

fn validate_setting_value(name: &str, raw: &str) -> Result<SettingValue, String> {
    let trimmed = raw.trim();
    match name.trim() {
        "model.provider" => {
            let p = Provider::parse(trimmed)?;
            Ok(SettingValue::Str(p.as_str().to_string()))
        }
        "vertex.project" | "vertex.location" | "vertex.model" => {
            if trimmed.is_empty() {
                return Err(format!(
                    "Setting '{name}' cannot be empty. Use `eva settings unset {name}` to clear it."
                ));
            }
            if trimmed.chars().any(char::is_control) {
                return Err(format!("Setting '{name}' must be a single line of text."));
            }
            Ok(SettingValue::Str(trimmed.to_string()))
        }
        "vertex.thinking_level" => {
            if trimmed.eq_ignore_ascii_case("default") || trimmed.is_empty() {
                return Ok(SettingValue::Str(String::new()));
            }
            let level = ThinkingLevel::parse(trimmed).map_err(|_| {
                format!(
                    "Invalid thinking level '{trimmed}'; expected \"low\", \"medium\", \"high\", \"xhigh\", \"max\", or \"default\"."
                )
            })?;
            Ok(SettingValue::Str(thinking_level_display(level).to_string()))
        }
        "vertex.thinking_room_tokens" => {
            let n: u32 = trimmed.parse().map_err(|_| {
                format!(
                    "Invalid value '{trimmed}' for vertex.thinking_room_tokens; expected a non-negative whole number."
                )
            })?;
            Ok(SettingValue::Int(i64::from(n)))
        }
        "web.reader_url" => {
            if trimmed.is_empty() {
                return Err(
                    "Setting 'web.reader_url' cannot be empty. Use `eva settings unset web.reader_url` to clear it.".to_string(),
                );
            }
            if trimmed.chars().any(char::is_control) {
                return Err("Setting 'web.reader_url' must be a single line of text.".to_string());
            }
            let lower = trimmed.to_ascii_lowercase();
            if !lower.starts_with("http://") && !lower.starts_with("https://") {
                return Err(
                    "Setting 'web.reader_url' must start with http:// or https://.".to_string(),
                );
            }
            Ok(SettingValue::Str(trimmed.to_string()))
        }
        "web.reader_key_env" => {
            if trimmed.is_empty() {
                return Err(
                    "Setting 'web.reader_key_env' cannot be empty. Use `eva settings unset web.reader_key_env` to clear it.".to_string(),
                );
            }
            let valid = trimmed
                .chars()
                .enumerate()
                .all(|(i, c)| {
                    if i == 0 {
                        c.is_ascii_alphabetic() || c == '_'
                    } else {
                        c.is_ascii_alphanumeric() || c == '_'
                    }
                });
            if !valid {
                return Err(
                    "Setting 'web.reader_key_env' must be an environment variable name (letters, digits, and underscores), not the secret key itself.".to_string(),
                );
            }
            Ok(SettingValue::Str(trimmed.to_string()))
        }
        "web.allow_hosts" => {
            if trimmed.is_empty() {
                return Err(
                    "Setting 'web.allow_hosts' cannot be empty. Use `eva settings unset web.allow_hosts` to clear it.".to_string(),
                );
            }
            if trimmed.chars().any(char::is_control) {
                return Err("Setting 'web.allow_hosts' must be a single line of text.".to_string());
            }
            let hosts: Vec<String> = trimmed
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
            if hosts.is_empty() {
                return Err(
                    "Setting 'web.allow_hosts' must contain at least one hostname or IP address."
                        .to_string(),
                );
            }
            for h in &hosts {
                if h.contains("://") || h.contains('/') || h.chars().any(char::is_whitespace) {
                    return Err(format!(
                        "Invalid host '{h}' in web.allow_hosts; pass hostnames or IP addresses separated by commas."
                    ));
                }
            }
            Ok(SettingValue::StrList(hosts))
        }
        other => Err(format!(
            "Unknown setting '{other}'. Valid settings are: {}.",
            KNOWN_SETTING_NAMES.join(", ")
        )),
    }
}

pub(crate) fn set_setting_in_file(path: &Path, name: &str, raw_value: &str) -> Result<String, String> {
    let (section, key) = parse_setting_key(name)?;
    let validated = validate_setting_value(name, raw_value)?;

    let existing = if path.is_file() {
        fs::read_to_string(path)
            .map_err(|e| format!("Could not read settings file '{}': {e}", path.display()))?
    } else {
        String::new()
    };

    let mut doc = existing
        .parse::<DocumentMut>()
        .map_err(|e| format_toml_edit_parse_error(path, &existing, &e))?;

    if !doc.contains_table(section) {
        doc[section] = toml_edit::table();
    }
    let Some(table) = doc[section].as_table_mut() else {
        return Err(format!(
            "Settings file '{}' has a non-table entry for [{section}].",
            path.display()
        ));
    };
    table[key] = validated.to_toml_item();

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|e| {
                format!(
                    "Could not create settings folder '{}': {e}",
                    parent.display()
                )
            })?;
        }
    }
    fs::write(path, doc.to_string())
        .map_err(|e| format!("Could not write settings file '{}': {e}", path.display()))?;

    Ok(validated.display_text())
}

pub(crate) fn unset_setting_in_file(path: &Path, name: &str) -> Result<bool, String> {
    let (section, key) = parse_setting_key(name)?;

    if !path.is_file() {
        return Ok(false);
    }

    let existing = fs::read_to_string(path)
        .map_err(|e| format!("Could not read settings file '{}': {e}", path.display()))?;
    let mut doc = existing
        .parse::<DocumentMut>()
        .map_err(|e| format_toml_edit_parse_error(path, &existing, &e))?;

    let removed = doc
        .get_mut(section)
        .and_then(Item::as_table_mut)
        .and_then(|t| t.remove(key))
        .is_some();

    if removed {
        fs::write(path, doc.to_string())
            .map_err(|e| format!("Could not write settings file '{}': {e}", path.display()))?;
    }

    Ok(removed)
}

fn run_settings_set(
    path: &Path,
    name: &str,
    value: &str,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let canonical = match set_setting_in_file(path, name, value) {
        Ok(v) => v,
        Err(msg) => return emit_error(&msg, json, 2),
    };

    if json {
        return print_json(&SettingsSetOutput {
            settings_path: path.to_string_lossy().into_owned(),
            name: name.trim().to_string(),
            value: canonical,
        });
    }

    let shown = if canonical.is_empty() {
        "(model default)"
    } else {
        canonical.as_str()
    };
    out_line(&style.green(&format!(
        "Set {} = {} in {}.",
        name.trim(),
        shown,
        path.display()
    )))?;
    if name.trim() == "web.reader_url" {
        out_line(&reader_url_scope_note(&daemon_config_path()))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn run_settings_unset(
    path: &Path,
    name: &str,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let removed = match unset_setting_in_file(path, name) {
        Ok(r) => r,
        Err(msg) => return emit_error(&msg, json, 2),
    };

    if json {
        return print_json(&SettingsUnsetOutput {
            settings_path: path.to_string_lossy().into_owned(),
            name: name.trim().to_string(),
            removed,
        });
    }

    if removed {
        out_line(&style.green(&format!(
            "Unset {} in {} (reverted to default).",
            name.trim(),
            path.display()
        )))?;
    } else {
        out_line(&format!(
            "{} was not set in {}.",
            name.trim(),
            path.display()
        ))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn run_settings_show(json: bool, style: &Style) -> io::Result<ExitCode> {
    let eff = match load_settings(&SettingsOverrides::default()) {
        Ok(s) => s,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let chat_engine = match read_chat_engine_from_config(&daemon_config_path()) {
        Ok(v) => v,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    if json {
        let out = SettingsShowOutput {
            settings_path: eff.settings_path.to_string_lossy().into_owned(),
            settings_file_exists: eff.settings_file_exists,
            chat_engine,
            model: ModelShowOutput {
                provider: SourcedValue {
                    value: eff.provider.value.as_str().to_string(),
                    source: eff.provider.source,
                },
            },
            vertex: VertexShowOutput {
                project: eff.vertex_project,
                location: eff.vertex_location,
                model: eff.vertex_model,
                thinking_level: SourcedValue {
                    value: thinking_level_display(eff.vertex_thinking_level.value).to_string(),
                    source: eff.vertex_thinking_level.source,
                },
                thinking_room_tokens: eff.vertex_thinking_room_tokens,
            },
            web: WebShowOutput {
                reader_url: eff.web_reader_url,
                reader_key_env: eff.web_reader_key_env,
                allow_hosts: eff.web_allow_hosts,
            },
        };
        return print_json(&out);
    }

    let file_note = if eff.settings_file_exists {
        eff.settings_path.display().to_string()
    } else {
        format!("{} (not created yet)", eff.settings_path.display())
    };
    out_line(&format!("Settings file: {file_note}"))?;
    out_line("")?;

    let rows: [(&str, String, ValueSource); 10] = [
        ("chat_engine", chat_engine.value, chat_engine.source),
        (
            "model.provider",
            eff.provider.value.as_str().to_string(),
            eff.provider.source,
        ),
        (
            "vertex.project",
            eff.vertex_project
                .value
                .unwrap_or_else(|| "(not set)".to_string()),
            eff.vertex_project.source,
        ),
        (
            "vertex.location",
            eff.vertex_location.value,
            eff.vertex_location.source,
        ),
        (
            "vertex.model",
            eff.vertex_model
                .value
                .unwrap_or_else(|| "(not set)".to_string()),
            eff.vertex_model.source,
        ),
        (
            "vertex.thinking_level",
            match eff.vertex_thinking_level.value {
                ThinkingLevel::Default => "(model default)".to_string(),
                other => thinking_level_display(other).to_string(),
            },
            eff.vertex_thinking_level.source,
        ),
        (
            "vertex.thinking_room_tokens",
            eff.vertex_thinking_room_tokens.value.to_string(),
            eff.vertex_thinking_room_tokens.source,
        ),
        (
            "web.reader_url",
            eff.web_reader_url
                .value
                .unwrap_or_else(|| "(built-in reader)".to_string()),
            eff.web_reader_url.source,
        ),
        (
            "web.reader_key_env",
            eff.web_reader_key_env
                .value
                .unwrap_or_else(|| "(not set)".to_string()),
            eff.web_reader_key_env.source,
        ),
        (
            "web.allow_hosts",
            if eff.web_allow_hosts.value.is_empty() {
                "(none)".to_string()
            } else {
                eff.web_allow_hosts.value.join(", ")
            },
            eff.web_allow_hosts.source,
        ),
    ];

    for (key, val, src) in rows {
        out_line(&format!(
            "{:<28} {:<20} {}",
            key,
            val,
            style.dim(&format!("({})", src.label()))
        ))?;
    }

    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "eva-settings-test-{tag}-{}-{nanos}.toml",
            std::process::id()
        ))
    }

    #[test]
    fn missing_settings_file_uses_defaults() {
        let path = temp_path("missing");
        let eff = load_settings_from_path(&path, &SettingsOverrides::default()).unwrap();
        assert!(!eff.settings_file_exists);
        assert_eq!(eff.provider.value, Provider::Local);
        assert_eq!(eff.provider.source, ValueSource::Default);
        assert_eq!(eff.vertex_project.value, None);
        assert_eq!(eff.vertex_location.value, "global");
        assert_eq!(eff.vertex_model.value, None);
        assert_eq!(eff.vertex_thinking_level.value, ThinkingLevel::Default);
        assert_eq!(eff.vertex_thinking_room_tokens.value, 8192);
    }

    #[test]
    fn settings_file_and_flag_overrides_track_sources() {
        let path = temp_path("file");
        fs::write(
            &path,
            r#"
[model]
provider = "vertex"

[vertex]
project = "demo-proj"
location = "europe-west4"
model = "demo-gemini"
thinking_level = "medium"
thinking_room_tokens = 10000
"#,
        )
        .unwrap();

        let eff = load_settings_from_path(&path, &SettingsOverrides::default()).unwrap();
        assert!(eff.settings_file_exists);
        assert_eq!(eff.provider.value, Provider::Vertex);
        assert_eq!(eff.provider.source, ValueSource::SettingsFile);
        assert_eq!(eff.vertex_project.value.as_deref(), Some("demo-proj"));
        assert_eq!(eff.vertex_project.source, ValueSource::SettingsFile);
        assert_eq!(eff.vertex_location.value, "europe-west4");
        assert_eq!(eff.vertex_model.value.as_deref(), Some("demo-gemini"));
        assert_eq!(eff.vertex_thinking_level.value, ThinkingLevel::Medium);
        assert_eq!(eff.vertex_thinking_room_tokens.value, 10000);

        let overridden = load_settings_from_path(
            &path,
            &SettingsOverrides {
                provider: Some(Provider::Local),
                project: Some("flag-proj".into()),
                location: Some("us-central1".into()),
                model: Some("flag-model".into()),
                thinking: Some("high".into()),
                ..SettingsOverrides::default()
            },
        )
        .unwrap();
        assert_eq!(overridden.provider.value, Provider::Local);
        assert_eq!(overridden.provider.source, ValueSource::Flag);
        assert_eq!(overridden.vertex_project.value.as_deref(), Some("flag-proj"));
        assert_eq!(overridden.vertex_project.source, ValueSource::Flag);
        assert_eq!(overridden.vertex_location.value, "us-central1");
        assert_eq!(overridden.vertex_model.value.as_deref(), Some("flag-model"));
        assert_eq!(overridden.vertex_thinking_level.value, ThinkingLevel::High);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn set_and_unset_preserve_comments_and_validate_values() {
        let path = temp_path("set-unset-comments");
        let initial = "\
# Top comment kept intact
[model]
# Provider comment kept
provider = \"local\"

[vertex]
# Project comment kept
project = \"old-project\"
";
        fs::write(&path, initial).unwrap();

        set_setting_in_file(&path, "model.provider", "vertex").unwrap();
        set_setting_in_file(&path, "vertex.project", "new-project").unwrap();
        set_setting_in_file(&path, "vertex.thinking_room_tokens", "12000").unwrap();

        let after_set = fs::read_to_string(&path).unwrap();
        assert!(after_set.contains("# Top comment kept intact"));
        assert!(after_set.contains("# Provider comment kept"));
        assert!(after_set.contains("# Project comment kept"));

        let eff = load_settings_from_path(&path, &SettingsOverrides::default()).unwrap();
        assert_eq!(eff.provider.value, Provider::Vertex);
        assert_eq!(eff.vertex_project.value.as_deref(), Some("new-project"));
        assert_eq!(eff.vertex_thinking_room_tokens.value, 12000);

        // Validation errors are plain and leave file unchanged.
        assert!(set_setting_in_file(&path, "model.provider", "bogus").is_err());
        assert!(set_setting_in_file(&path, "vertex.thinking_room_tokens", "not-a-number").is_err());
        assert!(set_setting_in_file(&path, "vertex.thinking_level", "ultra").is_err());
        assert!(set_setting_in_file(&path, "unknown.key", "val").is_err());

        // Unset removes the key while preserving comments.
        assert!(unset_setting_in_file(&path, "vertex.project").unwrap());
        assert!(!unset_setting_in_file(&path, "vertex.project").unwrap());
        let after_unset = fs::read_to_string(&path).unwrap();
        assert!(after_unset.contains("# Top comment kept intact"));
        let eff2 = load_settings_from_path(&path, &SettingsOverrides::default()).unwrap();
        assert_eq!(eff2.vertex_project.value, None);
        assert_eq!(eff2.vertex_project.source, ValueSource::Default);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn web_allow_hosts_and_chat_engine_roundtrip_and_validate() {
        let settings_file = temp_path("allow-hosts");
        let saved = set_setting_in_file(
            &settings_file,
            "web.allow_hosts",
            "127.0.0.1, internal.example.com",
        )
        .unwrap();
        assert_eq!(saved, "127.0.0.1, internal.example.com");
        let eff = load_settings_from_path(&settings_file, &SettingsOverrides::default()).unwrap();
        assert_eq!(
            eff.web_allow_hosts.value,
            vec!["127.0.0.1".to_string(), "internal.example.com".to_string()]
        );
        assert_eq!(eff.web_allow_hosts.source, ValueSource::SettingsFile);
        assert!(set_setting_in_file(&settings_file, "web.allow_hosts", "http://127.0.0.1").is_err());
        assert!(unset_setting_in_file(&settings_file, "web.allow_hosts").unwrap());
        let _ = fs::remove_file(&settings_file);

        let eva_toml = temp_path("chat-engine");
        let default_engine = read_chat_engine_from_config(&eva_toml).unwrap();
        assert_eq!(default_engine.value, "classic");
        assert_eq!(default_engine.source, ValueSource::Default);

        fs::write(&eva_toml, "# keep comment\n[server]\nbind = \"127.0.0.1:4310\"\n").unwrap();
        assert_eq!(set_chat_engine_in_config(&eva_toml, "harness").unwrap(), "harness");
        let raw = fs::read_to_string(&eva_toml).unwrap();
        assert!(raw.contains("# keep comment"));
        let loaded = read_chat_engine_from_config(&eva_toml).unwrap();
        assert_eq!(loaded.value, "harness");
        assert_eq!(loaded.source, ValueSource::SettingsFile);
        assert!(set_chat_engine_in_config(&eva_toml, "invalid").is_err());
        assert!(unset_chat_engine_in_config(&eva_toml).unwrap());
        let reverted = read_chat_engine_from_config(&eva_toml).unwrap();
        assert_eq!(reverted.value, "classic");
        assert_eq!(reverted.source, ValueSource::Default);
        let _ = fs::remove_file(&eva_toml);
    }

    #[test]
    fn web_reader_is_read_from_the_daemon_config_only() {
        let eva_toml = temp_path("daemon-web-reader");

        // No file, no `[web]` section, and empty values all mean "not set".
        assert_eq!(
            read_web_reader_from_config(&eva_toml).unwrap(),
            DaemonWebReader::default()
        );
        fs::write(&eva_toml, "chat_engine = \"harness\"\n").unwrap();
        assert_eq!(
            read_web_reader_from_config(&eva_toml).unwrap(),
            DaemonWebReader::default()
        );
        fs::write(
            &eva_toml,
            "[web]\nreader_url = \"  \"\nreader_key_env = \"\"\n",
        )
        .unwrap();
        assert_eq!(
            read_web_reader_from_config(&eva_toml).unwrap(),
            DaemonWebReader::default()
        );

        fs::write(
            &eva_toml,
            "[web]\nreader_url = \" http://127.0.0.1:3002 \"\nreader_key_env = \"DEMO_READER_KEY\"\n",
        )
        .unwrap();
        let read = read_web_reader_from_config(&eva_toml).unwrap();
        assert_eq!(read.reader_url.as_deref(), Some("http://127.0.0.1:3002"));
        assert_eq!(read.reader_key_env.as_deref(), Some("DEMO_READER_KEY"));

        // Setting web.reader_url writes settings.toml, never the daemon's file.
        let settings_file = temp_path("daemon-web-reader-settings");
        set_setting_in_file(&settings_file, "web.reader_url", "http://127.0.0.1:3999").unwrap();
        assert_eq!(
            read_web_reader_from_config(&eva_toml)
                .unwrap()
                .reader_url
                .as_deref(),
            Some("http://127.0.0.1:3002")
        );

        // A value of the wrong kind, or a file that is not TOML, is an error, not "not set".
        fs::write(&eva_toml, "[web]\nreader_url = 3002\n").unwrap();
        let err = read_web_reader_from_config(&eva_toml).unwrap_err();
        assert!(err.contains("reader_url"), "{err}");
        fs::write(&eva_toml, "web = \"http://127.0.0.1:3002\"\n").unwrap();
        assert!(read_web_reader_from_config(&eva_toml).is_err());
        fs::write(&eva_toml, "[web\n").unwrap();
        assert!(read_web_reader_from_config(&eva_toml).is_err());

        let _ = fs::remove_file(&eva_toml);
        let _ = fs::remove_file(&settings_file);
    }

    #[test]
    fn reader_url_scope_note_names_both_programs_and_the_daemon_file() {
        let note = reader_url_scope_note(Path::new("/home/user/.eva-runtime/eva.toml"));
        assert_eq!(
            note,
            "This is for `eva chat` and `eva run`. Eva's own chat reads `[web]` in /home/user/.eva-runtime/eva.toml."
        );
    }
}

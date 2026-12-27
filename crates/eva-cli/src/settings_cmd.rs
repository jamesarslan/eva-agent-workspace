//! Settings file loading and `eva settings show|set|unset`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use eva_model_vertex::{ThinkingLevel, DEFAULT_LOCATION, DEFAULT_THINKING_ROOM_TOKENS};
use serde::{Deserialize, Serialize};
use toml_edit::{Array, DocumentMut, Item};

use crate::base::{self, CONFIG_FILE_NAME};
use crate::{emit_error, eva_data_dir, full_access, own_programs, terminal, out_line, print_json, web_search_cmd, Style};

pub const SETTINGS_FILE_NAME: &str = "settings.toml";

pub(crate) const KNOWN_SETTING_NAMES: &[&str] = &[
    #[cfg(feature = "full")]
    "chat_engine",
    "model.provider",
    "local.thinking_level",
    "vertex.project",
    "vertex.location",
    "vertex.model",
    "vertex.thinking_level",
    "vertex.thinking_room_tokens",
    "web.reader_url",
    "web.reader_key_env",
    "web.allow_hosts",
    "chats.put_away_after",
    web_search_cmd::SEARCH,
    web_search_cmd::SEARXNG,
    full_access::NAMES[0],
    full_access::NAMES[1],
    full_access::NAMES[2],
    own_programs::POINTS[0].0,
    own_programs::POINTS[1].0,
    own_programs::POINTS[2].0,
    own_programs::POINTS[3].0,
    terminal::NAMES[0],
    terminal::NAMES[1],
    terminal::NAMES[2],
    terminal::NAMES[3],
    terminal::NAMES[4],
    terminal::NAMES[5],
    terminal::NAMES[6],
    terminal::NAMES[7],
    terminal::NAMES[8],
    terminal::NAMES[9],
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
    /// Your ChatGPT plan, through the sign-in that Codex has.
    #[value(name = "chatgpt")]
    ChatGpt,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Local => "local",
            Provider::Vertex => "vertex",
            Provider::ChatGpt => "chatgpt",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Ok(Provider::Local),
            "vertex" => Ok(Provider::Vertex),
            "chatgpt" => Ok(Provider::ChatGpt),
            other => Err(format!(
                "Invalid model provider `{other}`; expected \"local\", \"vertex\" or \"chatgpt\"."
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
    local: LocalSection,
    #[serde(default)]
    vertex: VertexSection,
    #[serde(default)]
    web: WebSection,
    #[serde(default)]
    chats: ChatsSection,
}

#[derive(Debug, Default, Deserialize)]
struct ChatsSection {
    put_away_after: Option<toml::Value>,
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

/// For models on a person's own server.
#[derive(Debug, Default, Deserialize)]
struct LocalSection {
    thinking_level: Option<String>,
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
    /// Empty when nobody chose one, `default` for the model's own level.
    pub local_thinking_level: SourcedValue<String>,
    pub vertex_project: SourcedValue<Option<String>>,
    pub vertex_location: SourcedValue<String>,
    pub vertex_model: SourcedValue<Option<String>>,
    pub vertex_thinking_level: SourcedValue<ThinkingLevel>,
    pub vertex_thinking_room_tokens: SourcedValue<u32>,
    pub web_reader_url: SourcedValue<Option<String>>,
    pub web_reader_key_env: SourcedValue<Option<String>>,
    pub web_allow_hosts: SourcedValue<Vec<String>>,
    pub chats_put_away_after: SourcedValue<eva_agent::chats::PutAwayAfter>,
}

#[derive(Serialize)]
struct ChatsShowOutput {
    put_away_after: SourcedValue<String>,
}

#[derive(Serialize)]
struct SettingsShowOutput {
    settings_path: String,
    settings_file_exists: bool,
    chat_engine: SourcedValue<String>,
    model: ModelShowOutput,
    local: LocalShowOutput,
    vertex: VertexShowOutput,
    web: WebShowOutput,
    chats: ChatsShowOutput,
    full_access: FullAccessShowOutput,
    programs: ProgramsShowOutput,
    terminal: std::collections::BTreeMap<&'static str, SourcedValue<String>>,
}

#[derive(Serialize)]
struct FullAccessShowOutput {
    understood: SourcedValue<bool>,
    always: SourcedValue<bool>,
    folders: SourcedValue<Vec<String>>,
}

#[derive(Serialize)]
struct ProgramsShowOutput {
    before_step: SourcedValue<Option<String>>,
    after_step: SourcedValue<Option<String>>,
    when_done: SourcedValue<Option<String>>,
    status_line: SourcedValue<Option<String>>,
}

#[derive(Serialize)]
struct WebShowOutput {
    reader_url: SourcedValue<Option<String>>,
    reader_key_env: SourcedValue<Option<String>>,
    allow_hosts: SourcedValue<Vec<String>>,
    search: SourcedValue<String>,
    searxng_url: SourcedValue<Option<String>>,
}

#[derive(Serialize)]
struct ModelShowOutput {
    provider: SourcedValue<String>,
}

#[derive(Serialize)]
struct LocalShowOutput {
    thinking_level: SourcedValue<String>,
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

    // Thinking level of a person's own server: Flag > SettingsFile > Default(none chosen)
    let local_thinking_level = match (overrides.thinking.as_deref(), file.local.thinking_level.as_deref()) {
        (Some(raw), _) => SourcedValue { value: local_thinking_level(raw)?, source: ValueSource::Flag },
        (None, Some(raw)) => SourcedValue { value: local_thinking_level(raw)?, source: ValueSource::SettingsFile },
        (None, None) => SourcedValue { value: String::new(), source: ValueSource::Default },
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
            value: ThinkingLevel::High,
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

    let chats_put_away_after = match &file.chats.put_away_after {
        Some(toml::Value::Integer(n)) => SourcedValue {
            value: eva_agent::chats::PutAwayAfter::parse(&n.to_string())?,
            source: ValueSource::SettingsFile,
        },
        Some(toml::Value::String(raw)) => SourcedValue {
            value: eva_agent::chats::PutAwayAfter::parse(raw)?,
            source: ValueSource::SettingsFile,
        },
        Some(_) => {
            return Err("Invalid chats.put_away_after: expected a number of days (for example 14) or \"never\".".into());
        }
        None => SourcedValue {
            value: eva_agent::chats::PutAwayAfter::default(),
            source: ValueSource::Default,
        },
    };

    Ok(EffectiveSettings {
        settings_path: path.to_path_buf(),
        settings_file_exists: exists,
        provider,
        local_thinking_level,
        vertex_project,
        vertex_location,
        vertex_model,
        vertex_thinking_level,
        vertex_thinking_room_tokens,
        web_reader_url,
        web_reader_key_env,
        web_allow_hosts,
        chats_put_away_after,
    })
}

/// Read `chats.put_away_after` from `<data>/settings.toml`, defaulting to 14 days on missing/broken file.
pub(crate) fn put_away_after_in(data: &Path) -> eva_agent::chats::PutAwayAfter {
    let path = data.join(SETTINGS_FILE_NAME);
    load_settings_from_path(&path, &SettingsOverrides::default())
        .map(|s| s.chats_put_away_after.value)
        .unwrap_or_default()
}

fn non_empty(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// A level for a model on a person's own server. Its server says later whether it takes this one.
fn local_thinking_level(raw: &str) -> Result<String, String> {
    let level = ThinkingLevel::parse(raw).map_err(|e| e.to_string())?;
    Ok(level.as_api_str().unwrap_or("default").to_string())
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
    base::resolve_eva_home().join(CONFIG_FILE_NAME)
}

// Keep in sync with the daemon's ChatEngine choices, including engines saved by the web UI.
fn chat_engines() -> Vec<&'static str> {
    let mut all = vec!["harness", "freehand", "omp", "pi", "claude", "codex", "agy"];
    all.extend(eva_acp::Program::ALL.map(eva_acp::Program::id));
    all.push("classic");
    all
}

pub(crate) fn parse_chat_engine(raw: &str) -> Result<&'static str, String> {
    let value = raw.trim();
    chat_engines()
        .into_iter()
        .find(|engine| engine.eq_ignore_ascii_case(value))
        .ok_or_else(|| format!("Invalid chat_engine '{value}'. Choose one of {}.", chat_engines().join(", ")))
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
            "Invalid chat_engine in '{}'. Choose one of {}.",
            config_path.display(),
            chat_engines().join(", ")
        )),
    }
}

#[cfg(feature = "full")]
/// The page-reading service Eva's own chat (`eva-d`) is set to use: `reader_url` and
/// `reader_key_env` under `[web]` in `eva.toml`. `eva-d` reads them from that file only, and
/// `eva chat` and `eva run` read theirs from `settings.toml` only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DaemonWebReader {
    pub reader_url: Option<String>,
    pub reader_key_env: Option<String>,
}

#[cfg(feature = "full")]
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

#[cfg(feature = "full")]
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
    let _held = crate::lanes_cmd::hold_settings(config_path);
    crate::doctor_repair::refuse_unusable_settings(config_path)?;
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
            crate::make_folder_of_settings(parent).map_err(|e| {
                format!(
                    "Could not create config folder '{}': {e}",
                    parent.display()
                )
            })?;
        }
    }
    crate::lanes_cmd::write_file_atomic(config_path, &doc.to_string())?;
    Ok(canonical.to_string())
}

pub(crate) fn unset_chat_engine_in_config(config_path: &Path) -> Result<bool, String> {
    if !config_path.is_file() {
        return Ok(false);
    }
    let _held = crate::lanes_cmd::hold_settings(config_path);
    crate::doctor_repair::refuse_unusable_settings(config_path)?;
    let existing = fs::read_to_string(config_path)
        .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?;
    let mut doc = existing
        .parse::<DocumentMut>()
        .map_err(|e| format_toml_edit_parse_error(config_path, &existing, &e))?;
    let removed = doc.remove("chat_engine").is_some();
    if removed {
        crate::lanes_cmd::write_file_atomic(config_path, &doc.to_string())?;
    }
    Ok(removed)
}

pub fn run_settings(action: SettingsAction, json: bool, style: &Style) -> io::Result<ExitCode> {
    match action {
        SettingsAction::Show => run_settings_show(json, style),
        SettingsAction::Set { name, value } => {
            if is_web_search(&name) {
                run_web_search_set(&name, &value, json, style)
            } else if name.trim() == "chat_engine" {
                run_chat_engine_set(&daemon_config_path(), &value, json, style)
            } else if full_access::NAMES.contains(&name.trim()) {
                say_set(&settings_path(), &name, full_access::set(name.trim(), &value), json, style)
            } else if own_programs::is_ours(name.trim()) {
                say_set(&settings_path(), &name, own_programs::set(name.trim(), &value), json, style)
            } else {
                run_settings_set(&settings_path(), &name, &value, json, style)
            }
        }
        SettingsAction::Unset { name } => {
            if is_web_search(&name) {
                run_web_search_unset(&name, json, style)
            } else if name.trim() == "chat_engine" {
                run_chat_engine_unset(&daemon_config_path(), json, style)
            } else if full_access::NAMES.contains(&name.trim()) {
                say_unset(&settings_path(), &name, full_access::unset(name.trim()), json, style)
            } else if own_programs::is_ours(name.trim()) {
                say_unset(&settings_path(), &name, own_programs::unset(name.trim()), json, style)
            } else {
                run_settings_unset(&settings_path(), &name, json, style)
            }
        }
    }
}

/// The search choice has its own file in the data folder, shared with the running Eva.
fn is_web_search(name: &str) -> bool {
    [web_search_cmd::SEARCH, web_search_cmd::SEARXNG].contains(&name.trim())
}

fn web_search_file() -> PathBuf {
    base::resolve_eva_home().join(eva_webtools::search::SEARCH_FILE)
}

fn run_web_search_set(name: &str, value: &str, json: bool, style: &Style) -> io::Result<ExitCode> {
    let (name, path) = (name.trim(), web_search_file());
    if let Err(why) = eva_worklevel::begin(&base::resolve_eva_home()) {
        return emit_error(&format!("Could not save that: {why}"), json, 1);
    }
    let saved = match web_search_cmd::change(&base::resolve_eva_home(), name, Some(value)) {
        Ok(saved) => saved,
        Err(msg) => return emit_error(&msg, json, 2),
    };
    if json {
        return print_json(&SettingsSetOutput {
            settings_path: path.to_string_lossy().into_owned(),
            name: name.to_string(),
            value: saved,
        });
    }
    out_line(&style.green(&format!("Set {name} = {saved} in {}.", path.display())))?;
    #[cfg(feature = "full")]
    out_line("Eva's chat, routines, Work and this command line use it from the next message.")?;
    #[cfg(not(feature = "full"))]
    out_line("Eva uses it from the next message.")?;
    Ok(ExitCode::SUCCESS)
}

fn run_web_search_unset(name: &str, json: bool, style: &Style) -> io::Result<ExitCode> {
    let (name, path) = (name.trim(), web_search_file());
    let removed = path.is_file();
    if removed {
        if let Err(msg) = web_search_cmd::change(&base::resolve_eva_home(), name, None) {
            return emit_error(&msg, json, 2);
        }
    }
    if json {
        let settings_path = path.to_string_lossy().into_owned();
        return print_json(&SettingsUnsetOutput { settings_path, name: name.to_string(), removed });
    }
    out_line(&style.green(&format!("{name} has its default value again.")))?;
    Ok(ExitCode::SUCCESS)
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
    if let Some(key) = terminal::key(name) {
        return Ok(("terminal", key));
    }
    match name.trim() {
        "model.provider" => Ok(("model", "provider")),
        "local.thinking_level" => Ok(("local", "thinking_level")),
        "vertex.project" => Ok(("vertex", "project")),
        "vertex.location" => Ok(("vertex", "location")),
        "vertex.model" => Ok(("vertex", "model")),
        "vertex.thinking_level" => Ok(("vertex", "thinking_level")),
        "vertex.thinking_room_tokens" => Ok(("vertex", "thinking_room_tokens")),
        "web.reader_url" => Ok(("web", "reader_url")),
        "web.reader_key_env" => Ok(("web", "reader_key_env")),
        "web.allow_hosts" => Ok(("web", "allow_hosts")),
        "chats.put_away_after" => Ok(("chats", "put_away_after")),
        other => Err(format!(
            "Unknown setting '{other}'. Valid settings are: {}.",
            KNOWN_SETTING_NAMES.join(", ")
        )),
    }
}

fn invalid_level(level: &str) -> String {
    format!(
        "Invalid thinking level '{level}'; expected \"low\", \"medium\", \"high\", \"xhigh\", \"max\", or \"default\"."
    )
}

fn validate_setting_value(name: &str, raw: &str) -> Result<SettingValue, String> {
    let trimmed = raw.trim();
    if let Some(key) = terminal::key(name) {
        let value = terminal::checked(key, trimmed, &eva_data_dir())?;
        return Ok(value.parse().map_or(SettingValue::Str(value), SettingValue::Int));
    }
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
            let level = ThinkingLevel::parse(trimmed).map_err(|_| invalid_level(trimmed))?;
            Ok(SettingValue::Str(thinking_level_display(level).to_string()))
        }
        "local.thinking_level" => local_thinking_level(trimmed).map(SettingValue::Str).map_err(|_| invalid_level(trimmed)),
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
        "chats.put_away_after" => {
            let parsed = eva_agent::chats::PutAwayAfter::parse(trimmed)?;
            Ok(match parsed {
                eva_agent::chats::PutAwayAfter::Days(d) => SettingValue::Int(i64::from(d)),
                eva_agent::chats::PutAwayAfter::Never => SettingValue::Str("never".into()),
            })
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

    let _held = crate::lanes_cmd::hold_settings(path);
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
            crate::make_folder_of_settings(parent).map_err(|e| {
                format!(
                    "Could not create settings folder '{}': {e}",
                    parent.display()
                )
            })?;
        }
    }
    crate::lanes_cmd::write_file_atomic(path, &doc.to_string())?;

    Ok(validated.display_text())
}

pub(crate) fn unset_setting_in_file(path: &Path, name: &str) -> Result<bool, String> {
    let (section, key) = parse_setting_key(name)?;

    if !path.is_file() {
        return Ok(false);
    }

    let _held = crate::lanes_cmd::hold_settings(path);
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
        crate::lanes_cmd::write_file_atomic(path, &doc.to_string())?;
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
    say_set(path, name, set_setting_in_file(path, name, value), json, style)
}

fn say_set(path: &Path, name: &str, written: Result<String, String>, json: bool, style: &Style) -> io::Result<ExitCode> {
    let canonical = match written {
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
    #[cfg(feature = "full")]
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
    say_unset(path, name, unset_setting_in_file(path, name), json, style)
}

fn say_unset(path: &Path, name: &str, done: Result<bool, String>, json: bool, style: &Style) -> io::Result<ExitCode> {
    let removed = match done {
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
    let (search, searxng_url) = match web_search_cmd::shown(&base::resolve_eva_home()) {
        Ok(v) => v,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let wishes = terminal::Wishes::here();
    let source = |set| if set { ValueSource::SettingsFile } else { ValueSource::Default };
    // What stands in the file, and what of it counts because a person chose it.
    let (written, full) = (full_access::Written::here(), full_access::Standing::here());
    let full_understood = SourcedValue { value: full.understood, source: source(written.understood.is_some()) };
    let full_always = SourcedValue { value: full.always, source: source(written.always.is_some()) };
    let full_folders = SourcedValue {
        value: full.folders.iter().map(|folder| folder.display().to_string()).collect(),
        source: source(written.folders.is_some()),
    };
    let own = own_programs::all();
    if json {
        let program_of = |name: &str| {
            let val = own.iter().find(|(k, _)| *k == name).and_then(|(_, v)| v.clone());
            SourcedValue { source: source(val.is_some()), value: val }
        };
        let terminal = wishes
            .all()
            .filter_map(|(name, value, set)| Some((terminal::key(&name)?, SourcedValue { value: value.to_string(), source: source(set) })))
            .collect();
        let out = SettingsShowOutput {
            terminal,
            settings_path: eff.settings_path.to_string_lossy().into_owned(),
            settings_file_exists: eff.settings_file_exists,
            chat_engine,
            model: ModelShowOutput {
                provider: SourcedValue {
                    value: eff.provider.value.as_str().to_string(),
                    source: eff.provider.source,
                },
            },
            local: LocalShowOutput { thinking_level: eff.local_thinking_level },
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
                search,
                searxng_url,
            },
            chats: ChatsShowOutput {
                put_away_after: SourcedValue {
                    value: eff.chats_put_away_after.value.to_config_value(),
                    source: eff.chats_put_away_after.source,
                },
            },
            full_access: FullAccessShowOutput {
                understood: full_understood,
                always: full_always,
                folders: full_folders,
            },
            programs: ProgramsShowOutput {
                before_step: program_of("programs.before_step"),
                after_step: program_of("programs.after_step"),
                when_done: program_of("programs.when_done"),
                status_line: program_of("programs.status_line"),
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

    let rows = match shown() {
        Ok(rows) => rows,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    for (key, val, src) in rows {
        out_line(&format!(
            "{:<28} {:<20} {}",
            key,
            val,
            style.dim(&format!("({})", src.label()))
        ))?;
    }
    for mistake in &wishes.mistakes {
        out_line(&style.yellow(mistake))?;
    }
    if written.asks_for_more_than(&full) {
        out_line(&style.yellow(full_access::NOT_CHOSEN))?;
    }

    Ok(ExitCode::SUCCESS)
}

/// What a setting does, and its values when there are only some. The rows of /settings that have a
/// command of their own are not here.
pub(crate) fn about(name: &str) -> (&'static str, Vec<&'static str>) {
    let levels = || std::iter::once("default").chain(eva_router::EFFORT_LEVELS).collect();
    match name {
        "chat_engine" => ("the program that answers chats of the running Eva", chat_engines()),
        "model.provider" => ("where eva run and folder chats look for a model", [Provider::Local, Provider::Vertex, Provider::ChatGpt].map(Provider::as_str).to_vec()),
        "local.thinking_level" => ("how hard a model on your own server thinks", levels()),
        "vertex.project" => ("the Google Cloud project for a Google sign-in or service account", Vec::new()),
        "vertex.location" => ("the region of that project, usually global", Vec::new()),
        "vertex.model" => ("the Gemini model with that sign-in", eva_model_vertex::GEMINI_CHOICES.to_vec()),
        "vertex.thinking_level" => ("how hard that Gemini model thinks", levels()),
        "vertex.thinking_room_tokens" => ("tokens that Gemini may think with on top of its answer, a whole number", Vec::new()),
        "web.reader_url" => ("the address of your own page reader, http:// or https://", Vec::new()),
        "web.reader_key_env" => ("the name of the variable with the key of that reader, never the key", Vec::new()),
        "web.allow_hosts" => ("computers in your own network that Eva may read pages from, with commas", Vec::new()),
        "chats.put_away_after" => ("days of inactivity before a conversation is put away (or never)", vec!["14", "30", "never"]),
        web_search_cmd::SEARXNG => ("the address of your own SearXNG server", Vec::new()),
        _ => (own_programs::POINTS.iter().find(|(known, _)| *known == name).map_or("", |(_, about)| about), Vec::new()),
    }
}

/// Every setting with its value and where that comes from, as `eva settings` prints them.
pub(crate) fn shown() -> Result<Vec<(String, String, ValueSource)>, String> {
    let eff = load_settings(&SettingsOverrides::default())?;
    let chat_engine = read_chat_engine_from_config(&daemon_config_path())?;
    let (search, searxng_url) = web_search_cmd::shown(&base::resolve_eva_home())?;
    let wishes = terminal::Wishes::here();
    let source = |set| if set { ValueSource::SettingsFile } else { ValueSource::Default };
    let (written, full) = (full_access::Written::here(), full_access::Standing::here());
    let folders: Vec<String> = full.folders.iter().map(|folder| folder.display().to_string()).collect();
    let own = own_programs::all();
    let rows: [(&str, String, ValueSource); 14] = [
        ("chat_engine", chat_engine.value, chat_engine.source),
        (
            "model.provider",
            eff.provider.value.as_str().to_string(),
            eff.provider.source,
        ),
        (
            "local.thinking_level",
            match eff.local_thinking_level.value.as_str() {
                "" => "(high, or the nearest lower level the server takes)".to_string(),
                "default" => "(the model's own)".to_string(),
                level => level.to_string(),
            },
            eff.local_thinking_level.source,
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
        (web_search_cmd::SEARCH, search.value, search.source),
        (
            web_search_cmd::SEARXNG,
            searxng_url.value.unwrap_or_else(|| "(not set)".to_string()),
            searxng_url.source,
        ),
        (
            "chats.put_away_after",
            eff.chats_put_away_after.value.to_string(),
            eff.chats_put_away_after.source,
        ),
    ];

    let yes = |on: bool| if on { "yes".to_string() } else { "no".into() };
    let folders = if folders.is_empty() { "(none)".into() } else { folders.join(", ") };
    let full_rows = [
        (full_access::NAMES[0].to_string(), yes(full.understood), source(written.understood.is_some())),
        (full_access::NAMES[1].to_string(), yes(full.always), source(written.always.is_some())),
        (full_access::NAMES[2].to_string(), folders, source(written.folders.is_some())),
    ];
    let rows = rows.into_iter().map(|(name, value, from)| (name.to_string(), value, from)).chain(full_rows);
    #[cfg(not(feature = "full"))]
    let rows = rows.filter(|(name, ..)| *name != "chat_engine");
    let own_rows = own.into_iter().map(|(name, line)| {
        let from = source(line.is_some());
        (name.to_string(), line.unwrap_or_else(|| "(none)".into()), from)
    });
    let rows = rows.chain(own_rows);
    Ok(rows.chain(wishes.all().map(|(name, value, set)| (name.to_string(), value.to_string(), source(set)))).collect())
}

/// Change one setting, or put it back to its default. Returns what counts now.
pub(crate) fn change(name: &str, value: Option<&str>) -> Result<String, String> {
    if is_web_search(name) {
        return web_search_cmd::change(&base::resolve_eva_home(), name, value);
    }
    let (config, own) = (daemon_config_path(), own_programs::is_ours(name));
    match value {
        Some(value) if name == "chat_engine" => set_chat_engine_in_config(&config, value),
        Some(value) if own => own_programs::set(name, value),
        Some(value) => set_setting_in_file(&settings_path(), name, value),
        None => match name {
            "chat_engine" => unset_chat_engine_in_config(&config),
            _ if own => own_programs::unset(name),
            _ => unset_setting_in_file(&settings_path(), name),
        }
        .map(|_| "its default".into()),
    }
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
        assert_eq!(eff.vertex_thinking_level.value, ThinkingLevel::High);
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
        for engine in ["freehand", "omp", "pi", "claude", "codex", "agy", "classic"] {
            assert_eq!(set_chat_engine_in_config(&eva_toml, &engine.to_uppercase()).unwrap(), engine);
            assert_eq!(read_chat_engine_from_config(&eva_toml).unwrap().value, engine);
        }
        assert!(set_chat_engine_in_config(&eva_toml, "invalid").is_err());
        assert!(unset_chat_engine_in_config(&eva_toml).unwrap());
        let reverted = read_chat_engine_from_config(&eva_toml).unwrap();
        assert_eq!(reverted.value, "classic");
        assert_eq!(reverted.source, ValueSource::Default);
        let _ = fs::remove_file(&eva_toml);

        // chats.put_away_after setting: default 14 days, custom days, never, invalid, unset.
        let put_away_file = temp_path("chats-put-away");
        let eff = load_settings_from_path(&put_away_file, &SettingsOverrides::default()).unwrap();
        assert_eq!(eff.chats_put_away_after.value, eva_agent::chats::PutAwayAfter::Days(14));
        assert_eq!(eff.chats_put_away_after.source, ValueSource::Default);
        assert_eq!(set_setting_in_file(&put_away_file, "chats.put_away_after", "30").unwrap(), "30");
        let eff = load_settings_from_path(&put_away_file, &SettingsOverrides::default()).unwrap();
        assert_eq!(eff.chats_put_away_after.value, eva_agent::chats::PutAwayAfter::Days(30));
        assert_eq!(eff.chats_put_away_after.source, ValueSource::SettingsFile);
        assert_eq!(set_setting_in_file(&put_away_file, "chats.put_away_after", "never").unwrap(), "never");
        let eff = load_settings_from_path(&put_away_file, &SettingsOverrides::default()).unwrap();
        assert_eq!(eff.chats_put_away_after.value, eva_agent::chats::PutAwayAfter::Never);
        assert!(set_setting_in_file(&put_away_file, "chats.put_away_after", "0").is_err());
        assert!(unset_setting_in_file(&put_away_file, "chats.put_away_after").unwrap());
        let _ = fs::remove_file(&put_away_file);
    }

    #[cfg(feature = "full")]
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

    #[cfg(feature = "full")]
    #[test]
    fn reader_url_scope_note_names_both_programs_and_the_daemon_file() {
        let note = reader_url_scope_note(Path::new("/home/user/.eva-runtime/eva.toml"));
        assert_eq!(
            note,
            "This is for `eva chat` and `eva run`. Eva's own chat reads `[web]` in /home/user/.eva-runtime/eva.toml."
        );
    }
}

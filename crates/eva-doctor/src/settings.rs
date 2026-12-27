//! Whether `eva.toml` can be used, and the copy of the last settings that worked.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::checks;
use crate::{HostEnv, RealEnv};

/// Name of the owner-only copy `eva-d` keeps of the settings it last started with.
pub const LAST_GOOD_SETTINGS_FILE: &str = "eva.toml.last-good";

/// The settings that `eva-d` last started with, in `data_dir`.
pub fn last_good_path(data_dir: &Path) -> PathBuf {
    data_dir.join(LAST_GOOD_SETTINGS_FILE)
}

/// Answer of the daemon's own settings reader, when a caller can ask it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsCheck {
    /// `eva-d` can start with this file.
    Usable,
    /// `eva-d` refuses this file. One plain sentence says where and why.
    Refused(String),
    /// Nobody could be asked, so only the syntax is known.
    NotAsked,
}

/// How long `eva-d` may take to read a settings file.
const DAEMON_ANSWER_TIME: Duration = Duration::from_secs(5);

/// Ask the `eva-d` beside this program whether it can start with the file. Only `eva-d` knows
/// every setting. It reads the file, answers and exits.
pub fn ask_eva_d(settings: &Path) -> SettingsCheck {
    #[derive(Deserialize)]
    struct Answer {
        ok: bool,
        message: String,
    }
    let name = if cfg!(windows) { "eva-d.exe" } else { "eva-d" };
    let beside = std::env::current_exe().ok().map(|exe| exe.with_file_name(name)).filter(|path| path.is_file());
    let Some(program) = beside else {
        return SettingsCheck::NotAsked;
    };
    let (program, settings) = (program.to_string_lossy(), settings.to_string_lossy());
    let (_, text) = RealEnv::new().run(&[&program, "check-settings", &settings], DAEMON_ANSWER_TIME);
    match serde_json::from_str::<Answer>(text.trim()) {
        Ok(answer) if answer.ok => SettingsCheck::Usable,
        Ok(answer) => SettingsCheck::Refused(answer.message),
        Err(_) => SettingsCheck::NotAsked,
    }
}

/// The settings file that the Eva of this data folder runs on: `eva.toml`, or the last settings
/// that worked while `eva.toml` cannot be used. `None` when there is no `eva.toml`.
pub fn path_in_use(env: &dyn HostEnv) -> Option<PathBuf> {
    let data_dir = env.data_dir();
    let path = data_dir.join(checks::SETTINGS_FILE);
    let text = env.read_raw_file(&path);
    if text.is_none() && !env.is_file(&path) {
        return None;
    }
    let last_good = last_good_path(&data_dir);
    let copy = env.read_raw_file(&last_good);
    // Without a copy there is no other choice, and the same text has already worked.
    if copy.is_none() || copy == text {
        return Some(path);
    }
    let readable = text.is_some_and(|text| toml::from_str::<checks::EvaToml>(&text).is_ok());
    if readable && problem_with(env, &path).is_none() {
        return Some(path);
    }
    Some(last_good)
}

/// Why `eva-d` cannot use a settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsProblem {
    /// The file's owner is not allowed to read it.
    NoPermission { mode: u32 },
    /// It is not text, has a mistake in it, or was emptied.
    Unusable(String),
}

/// The problem that stops `eva-d` from using the settings file at `path`, if there is one.
/// A missing file is no problem: Eva then uses its defaults.
pub fn problem_with(env: &dyn HostEnv, path: &Path) -> Option<SettingsProblem> {
    let Some(text) = env.read_raw_file(path) else {
        if !env.is_file(path) {
            return None;
        }
        if let Some(mode) = env.file_mode(path).filter(|m| m & 0o400 == 0) {
            return Some(SettingsProblem::NoPermission { mode });
        }
        return Some(SettingsProblem::Unusable(format!(
            "Settings file {} could not be read. It is not plain UTF-8 text.",
            path.display()
        )));
    };
    if let Err(err) = toml::from_str::<toml::Value>(&text) {
        return Some(SettingsProblem::Unusable(checks::format_settings_parse_error(path, &text, &err)));
    }
    let last_good = last_good_path(&env.data_dir());
    if text.trim().is_empty() && path != last_good && was_emptied(env.read_raw_file(&last_good).as_deref()) {
        return Some(SettingsProblem::Unusable(emptied_message(path)));
    }
    match env.settings_check(path) {
        SettingsCheck::Refused(reason) => Some(SettingsProblem::Unusable(reason)),
        SettingsCheck::Usable | SettingsCheck::NotAsked => None,
    }
}

/// Whether an empty settings file means lost settings: the last working copy had some.
pub fn was_emptied(last_good: Option<&str>) -> bool {
    last_good.is_some_and(|text| !text.trim().is_empty())
}

/// Plain sentence for a settings file that lost its content.
pub fn emptied_message(path: &Path) -> String {
    format!("Settings file {} is empty, but Eva had settings in it before.", path.display())
}

/// Structural facts about an existing `eva.toml` needed by setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFacts {
    pub has_chat_engine: bool,
    pub bind: Option<String>,
    pub has_server_table: bool,
}

/// Parse an existing `eva.toml` and report whether top-level `chat_engine` and `[server].bind`
/// are present. Returns `None` when the file is not valid TOML.
pub fn inspect_config(raw: &str) -> Option<ConfigFacts> {
    let table: toml::Table = toml::from_str(raw).ok()?;
    let has_chat_engine = table.contains_key("chat_engine");
    let server = table.get("server").and_then(|v| v.as_table());
    let has_server_table = server.is_some();
    let bind = server
        .and_then(|s| s.get("bind"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Some(ConfigFacts {
        has_chat_engine,
        bind,
        has_server_table,
    })
}

/// How a parser's message starts to quote a value, and the plain words that take its place.
const QUOTED_VALUES: [(&str, char, &str); 5] = [
    ("string \"", '"', "text"),
    ("character `", '`', "text"),
    ("integer `", '`', "a whole number"),
    ("floating point `", '`', "a number"),
    ("boolean `", '`', "true or false"),
];

/// Hide the values in a parser's message, because a setting can hold a key or an address, and
/// name kinds of values in plain words. Names of settings and allowed choices stay.
pub fn hide_values(reason: &str) -> String {
    const CHOICE: &str = "unknown variant `";
    if let Some((before, rest)) = reason.split_once(CHOICE) {
        let choices = rest.rfind("`, expected ").and_then(|end| rest.get(end + 1..)).unwrap_or("");
        return format!("{before}unknown choice{choices}");
    }
    let mut out = String::with_capacity(reason.len());
    let mut rest = reason;
    while let Some((start, (opening, quote, words))) =
        QUOTED_VALUES.iter().filter_map(|value| Some((rest.find(value.0)?, value))).min_by_key(|(start, _)| *start)
    {
        out.push_str(&rest[..start]);
        out.push_str(words);
        rest = after_quote(&rest[start + opening.len()..], *quote).unwrap_or("");
    }
    out.push_str(rest);
    let out = out.replace("invalid type: ", "wrong kind of value: ");
    match out.rsplit_once(", expected ") {
        Some((before, kind)) => format!("{before}, expected {}", plain_kind(kind)),
        None => out,
    }
}

/// What follows the first unescaped `quote` in `text`.
fn after_quote(text: &str, quote: char) -> Option<&str> {
    let mut escaped = false;
    for (at, ch) in text.char_indices() {
        match ch {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            _ if ch == quote => return text.get(at + ch.len_utf8()..),
            _ => {}
        }
    }
    None
}

fn plain_kind(kind: &str) -> &str {
    match kind {
        "u8" | "u16" | "u32" | "u64" | "usize" | "i8" | "i16" | "i32" | "i64" | "isize" => "a whole number",
        "f32" | "f64" => "a number",
        "a boolean" => "true or false",
        "a string" | "string" => "text",
        "a sequence" => "a list",
        "a map" => "a section",
        _ if kind.starts_with("struct ") => "a section",
        _ => kind,
    }
}

/// Names of the settings that differ between two files that can both be parsed. Never their values.
pub(crate) fn differing_keys(env: &dyn HostEnv, a: &Path, b: &Path) -> Vec<String> {
    let parse = |path| env.read_raw_file(path).and_then(|t| toml::from_str::<toml::Value>(&t).ok());
    let (Some(a), Some(b)) = (parse(a), parse(b)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    collect_differing(&a, &b, "", &mut out);
    out
}

fn collect_differing(a: &toml::Value, b: &toml::Value, at: &str, out: &mut Vec<String>) {
    let (Some(ta), Some(tb)) = (a.as_table(), b.as_table()) else {
        if a != b {
            out.push(at.to_string());
        }
        return;
    };
    let mut keys: Vec<&String> = ta.keys().chain(tb.keys().filter(|k| !ta.contains_key(*k))).collect();
    keys.sort();
    for key in keys {
        let name = if at.is_empty() { key.clone() } else { format!("{at}.{key}") };
        match (ta.get(key), tb.get(key)) {
            (Some(va), Some(vb)) => collect_differing(va, vb, &name, out),
            _ => out.push(name),
        }
    }
}

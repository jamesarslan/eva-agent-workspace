use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

use crate::env::HostEnv;
use crate::front_matter::skill_description;
use crate::paths::{
    clean_text, inside, inside_folder, is_local_path, is_printable_str, is_valid_segment,
    peek_regular, plain, unix_newlines,
};
use crate::types::{
    BuiltinEntry, DetectRules, InstalledCheck, Kit, KitError, McpEntry, McpRow, PlatformCommand,
    PlatformsSpec, Rule, ServerEntry, SkillData, SkillMeta, SkillSpec, SkillSummary, CAPS,
    CODEX_DOC_CAP, HERMES_CHAR_FLOOR, LINE_GUIDE, MAX_KIT, MAX_KIT_FILE, MAX_NESTING, MAX_RULES,
    MAX_SERVERS, MAX_SKILLS, MAX_SKILL_FILES, NO_KIT, ORDER, PLATFORMS, PROJECT_FILE, TOOLS,
};

include!(concat!(env!("OUT_DIR"), "/bundled_kits.rs"));

const KIT_KEYS: &[&str] = &[
    "schema",
    "id",
    "label",
    "summary",
    "works_with",
    "version",
    "priority",
    "detect",
    "skills",
    "mcp",
];

pub const LAUNCH_KEYS: &[&str] = &[
    "transport",
    "command",
    "args",
    "env",
    "env_from",
    "url",
    "header_env",
    "bearer_env",
    "platforms",
];

const SERVER_NEEDS: &[&str] = &[
    "name",
    "label",
    "publisher",
    "source",
    "license",
    "version",
    "checked",
    "transport",
    "default",
    "network",
    "warning",
];

const SERVER_KEYS: &[&str] = &[
    "name",
    "label",
    "publisher",
    "source",
    "license",
    "version",
    "checked",
    "transport",
    "default",
    "network",
    "warning",
    "command",
    "args",
    "env",
    "env_from",
    "url",
    "header_env",
    "bearer_env",
    "platforms",
    "requires",
    "when",
    "installed",
    "runs_code",
];

const BUILTIN_NEEDS: &[&str] = &["builtin", "label", "default", "network", "warning"];
const BUILTIN_KEYS: &[&str] = &[
    "builtin", "label", "default", "network", "warning", "when", "requires",
];
const CHECKED: &[&str] = &["registry", "launched"];
const RULES: &[&str] = &[
    "file",
    "dir",
    "glob",
    "package_dep",
    "mostly",
    "all",
    "any",
    "none",
];
const RESERVED_ENV: &[&str] = &[
    "EVA_SESSION_KEY",
    "EVA_API_KEY",
    "WORKBENCH_SESSION_KEY",
    "WORKBENCH_API_KEY",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "PI_CODING_AGENT_DIR",
    "PATH",
    "HOME",
    "USERPROFILE",
];
const SECRET_WORDS: &[&str] = &[
    "TOKEN",
    "SECRET",
    "PASSWORD",
    "PASSWD",
    "CREDENTIAL",
    "API_KEY",
    "APIKEY",
];
const LOOPBACK: &[&str] = &["localhost", "127.0.0.1", "::1"];

/// Normalized project MCP server representation (matching `project_setup.clean_server`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanServer {
    pub name: String,
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub env_from: Vec<String>,
    pub url: String,
    pub header_env: BTreeMap<String, String>,
    pub bearer_env: String,
    pub platforms: BTreeMap<String, PlatformCommand>,
    pub enabled: bool,
}

impl CleanServer {
    pub fn launch_eq(&self, other: &CleanServer) -> bool {
        self.transport == other.transport
            && self.command == other.command
            && self.args == other.args
            && self.env == other.env
            && self.env_from == other.env_from
            && self.url == other.url
            && self.header_env == other.header_env
            && self.bearer_env == other.bearer_env
            && self.platforms == other.platforms
    }

    pub fn summary(&self) -> String {
        if !self.platforms.is_empty() && self.command.is_empty() {
            return format!("Only on {}", platform_names(&self.platforms));
        }
        let text = if !self.command.is_empty() {
            let mut parts = Vec::with_capacity(1 + self.args.len());
            parts.push(self.command.as_str());
            for a in &self.args {
                parts.push(a.as_str());
            }
            parts.join(" ")
        } else {
            self.url.clone()
        };
        clean_text(&text, 120)
    }

    pub fn receives(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for name in &self.env_from {
            if !name.is_empty() && seen.insert(name.clone()) {
                out.push(name.clone());
            }
        }
        for name in self.header_env.values() {
            if !name.is_empty() && seen.insert(name.clone()) {
                out.push(name.clone());
            }
        }
        if !self.bearer_env.is_empty() && seen.insert(self.bearer_env.clone()) {
            out.push(self.bearer_env.clone());
        }
        out
    }
}

pub fn platform_names(platforms: &BTreeMap<String, PlatformCommand>) -> String {
    PLATFORMS
        .iter()
        .filter(|(k, _)| platforms.contains_key(*k))
        .map(|(_, label)| *label)
        .collect::<Vec<_>>()
        .join(" and ")
}

pub fn is_valid_kit_id(kit_id: &str) -> bool {
    let bytes = kit_id.as_bytes();
    if bytes.is_empty() || bytes.len() > 32 {
        return false;
    }
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    bytes[1..]
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn is_valid_skill_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    for part in name.split('-') {
        if part.is_empty()
            || !part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        {
            return false;
        }
    }
    true
}

fn is_valid_version(v: &str) -> bool {
    let parts: Vec<&str> = v.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn is_valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 48
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && !CAPS.contains(&name)
}

fn is_valid_env_name(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_uppercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b'_')
        && !RESERVED_ENV.contains(&value)
}

fn is_secret_like(key: &str) -> bool {
    key.ends_with("_KEY") || SECRET_WORDS.iter().any(|w| key.contains(w))
}

fn is_valid_program(command: &str) -> bool {
    !command.is_empty()
        && command.len() <= 64
        && !command.starts_with('-')
        && !command.trim_matches('.').is_empty()
        && command
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-'))
}

fn is_valid_arg(arg: &str) -> bool {
    !arg.is_empty()
        && arg.len() <= 300
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b' ' | b'_'
                        | b'.'
                        | b','
                        | b':'
                        | b'/'
                        | b'@'
                        | b'='
                        | b'+'
                        | b'#'
                        | b'~'
                        | b'-'
                )
        })
}

fn is_valid_env_value(val: &str) -> bool {
    val.len() <= 200
        && val.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b' ' | b'_' | b'.' | b',' | b':' | b'/' | b'@' | b'=' | b'+' | b'-'
                )
        })
}

fn is_valid_header_name(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 64
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_valid_source_url(s: &str) -> bool {
    s.len() <= 200
        && s.starts_with("https://")
        && s.len() > "https://".len()
        && s["https://".len()..].bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'.' | b'_'
                        | b'~'
                        | b':'
                        | b'/'
                        | b'?'
                        | b'#'
                        | b'@'
                        | b'!'
                        | b'$'
                        | b'&'
                        | b'\''
                        | b'('
                        | b')'
                        | b'*'
                        | b'+'
                        | b','
                        | b';'
                        | b'='
                        | b'%'
                        | b'-'
                )
        })
}

fn is_valid_project_url(url: &str) -> bool {
    if url.is_empty() || url.len() > 300 {
        return false;
    }
    if !url.bytes().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'.' | b'_' | b'~' | b':' | b'/' | b'@' | b'=' | b'+' | b',' | b'[' | b']' | b'-'
            )
    }) {
        return false;
    }
    if url.contains('?') || url.contains('#') {
        return false;
    }
    let (scheme, after_scheme) = if let Some(rest) = url.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        ("http", rest)
    } else {
        return false;
    };
    let authority = after_scheme.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let (host, port_str) = if let Some(rest) = authority.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return false;
        };
        let h = &rest[..end];
        let after = &rest[end + 1..];
        let p = if after.is_empty() {
            None
        } else if let Some(p) = after.strip_prefix(':') {
            Some(p)
        } else {
            return false;
        };
        (h, p)
    } else if let Some(colon) = authority.rfind(':') {
        (&authority[..colon], Some(&authority[colon + 1..]))
    } else {
        (authority, None)
    };
    if let Some(p) = port_str {
        if !p.is_empty() && p.parse::<u16>().is_err() {
            return false;
        }
    }
    let host_lower = host.to_ascii_lowercase();
    let scheme_ok = scheme == "https" || (scheme == "http" && LOOPBACK.contains(&host_lower.as_str()));
    let host_ok = host == "::1"
        || (!host.is_empty()
            && host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'));
    scheme_ok && host_ok
}

fn is_unset(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        Some(Value::Object(m)) => m.is_empty(),
        _ => false,
    }
}

fn server_fail(name: &str, reason: &str) -> String {
    let shown = clean_text(name, 48);
    let label = if shown.is_empty() {
        "This server"
    } else {
        shown.as_str()
    };
    format!("{label}: {reason} Fix {PROJECT_FILE} or remove that server.")
}

fn check_variants(
    name: &str,
    value: &Value,
) -> Result<BTreeMap<String, PlatformCommand>, String> {
    let wrong = "platforms must map darwin, linux or win32 to a command and its arguments; \
                 a command is a program name or a full path.";
    let Some(obj) = value.as_object() else {
        return Err(server_fail(name, wrong));
    };
    if obj.is_empty()
        || !obj
            .keys()
            .all(|k| PLATFORMS.iter().any(|(p, _)| *p == k.as_str()))
    {
        return Err(server_fail(name, wrong));
    }
    let mut found = BTreeMap::new();
    let mut keys: Vec<&String> = obj.keys().collect();
    keys.sort();
    for system in keys {
        let Some(entry) = obj[system].as_object() else {
            return Err(server_fail(name, wrong));
        };
        if !entry.keys().all(|k| k == "command" || k == "args") {
            return Err(server_fail(name, wrong));
        }
        let Some(cmd) = entry.get("command").and_then(Value::as_str) else {
            return Err(server_fail(name, wrong));
        };
        if !(is_valid_program(cmd) || is_local_path(cmd)) {
            return Err(server_fail(name, wrong));
        }
        let args = match entry.get("args") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(arr)) if arr.len() <= 32 => {
                let mut out = Vec::with_capacity(arr.len());
                for item in arr {
                    let Some(s) = item.as_str() else {
                        return Err(server_fail(
                            name,
                            "an argument has characters a shared project file cannot carry.",
                        ));
                    };
                    if !(is_valid_arg(s) || is_local_path(s)) {
                        return Err(server_fail(
                            name,
                            "an argument has characters a shared project file cannot carry.",
                        ));
                    }
                    out.push(s.to_string());
                }
                out
            }
            _ => {
                return Err(server_fail(
                    name,
                    "an argument has characters a shared project file cannot carry.",
                ));
            }
        };
        found.insert(
            system.clone(),
            PlatformCommand {
                command: cmd.to_string(),
                args,
            },
        );
    }
    Ok(found)
}

/// Validate and normalize an MCP server object (port of `project_setup.clean_server`).
pub fn clean_server(name: &str, raw: &Value, platform: &str) -> Result<CleanServer, String> {
    if !is_valid_server_name(name) {
        return Err(server_fail(
            name,
            "the name must use letters, numbers, dashes or underscores \
             and must not be a built-in tool name.",
        ));
    }
    let Some(obj) = raw.as_object() else {
        return Err(server_fail(name, "the entry must be an object."));
    };
    let Some(transport) = obj.get("transport").and_then(Value::as_str) else {
        return Err(server_fail(name, "the transport must be stdio or http."));
    };
    if transport != "stdio" && transport != "http" {
        return Err(server_fail(name, "the transport must be stdio or http."));
    }
    let stdio = transport == "stdio";
    let wrong: &[&str] = if stdio {
        &["url", "header_env", "bearer_env"]
    } else {
        &["command", "args", "env", "env_from", "platforms"]
    };
    for &field in wrong {
        if !is_unset(obj.get(field)) {
            return Err(server_fail(
                name,
                &format!(
                    "{field} does not belong to {} server.",
                    if stdio { "a stdio" } else { "an http" }
                ),
            ));
        }
    }
    let enabled = match obj.get("enabled") {
        None => false,
        Some(Value::Bool(b)) => *b,
        _ => return Err(server_fail(name, "enabled must be true or false.")),
    };

    if stdio {
        let mut platforms = BTreeMap::new();
        let command;
        let args;
        if !is_unset(obj.get("platforms")) {
            if !is_unset(obj.get("command")) || !is_unset(obj.get("args")) {
                return Err(server_fail(
                    name,
                    "give either a command or platforms, not both.",
                ));
            }
            platforms = check_variants(name, &obj["platforms"])?;
            if let Some(here) = platforms.get(platform) {
                command = here.command.clone();
                args = here.args.clone();
            } else {
                command = String::new();
                args = Vec::new();
            }
        } else {
            let Some(cmd) = obj.get("command").and_then(Value::as_str) else {
                return Err(server_fail(
                    name,
                    "the command must be a program name such as npx, uvx or docker.",
                ));
            };
            if !is_valid_program(cmd) {
                return Err(server_fail(
                    name,
                    "the command must be a program name such as npx, uvx or docker.",
                ));
            }
            command = cmd.to_string();
            args = match obj.get("args") {
                None | Some(Value::Null) => Vec::new(),
                Some(Value::Array(arr)) if arr.len() <= 32 => {
                    let mut out = Vec::with_capacity(arr.len());
                    for item in arr {
                        let Some(s) = item.as_str() else {
                            return Err(server_fail(
                                name,
                                "an argument has characters a shared project file cannot carry.",
                            ));
                        };
                        if !is_valid_arg(s) {
                            return Err(server_fail(
                                name,
                                "an argument has characters a shared project file cannot carry.",
                            ));
                        }
                        out.push(s.to_string());
                    }
                    out
                }
                _ => {
                    return Err(server_fail(
                        name,
                        "an argument has characters a shared project file cannot carry.",
                    ));
                }
            };
        }

        let refused = "an environment entry is not allowed.";
        let mut env = BTreeMap::new();
        match obj.get("env") {
            None | Some(Value::Null) => {}
            Some(Value::Object(m)) if m.len() <= 16 => {
                for (k, v) in m {
                    if !is_valid_env_name(k) {
                        return Err(server_fail(name, refused));
                    }
                    if is_secret_like(k) {
                        return Err(server_fail(
                            name,
                            &format!("put {k} under env_from so its value stays out of the project file."),
                        ));
                    }
                    let Some(s) = v.as_str() else {
                        return Err(server_fail(name, refused));
                    };
                    if !is_valid_env_value(s) {
                        return Err(server_fail(name, refused));
                    }
                    env.insert(k.clone(), s.to_string());
                }
            }
            _ => return Err(server_fail(name, refused)),
        }

        let mut env_from = Vec::new();
        let mut seen_ef = BTreeSet::new();
        match obj.get("env_from") {
            None | Some(Value::Null) => {}
            Some(Value::Array(arr)) if arr.len() <= 16 => {
                for item in arr {
                    let Some(s) = item.as_str() else {
                        return Err(server_fail(
                            name,
                            "env_from must list environment variable names.",
                        ));
                    };
                    if !is_valid_env_name(s) || !seen_ef.insert(s.to_string()) || env.contains_key(s)
                    {
                        return Err(server_fail(
                            name,
                            "env_from must list environment variable names.",
                        ));
                    }
                    env_from.push(s.to_string());
                }
            }
            _ => {
                return Err(server_fail(
                    name,
                    "env_from must list environment variable names.",
                ));
            }
        }

        Ok(CleanServer {
            name: name.to_string(),
            transport: "stdio".to_string(),
            command,
            args,
            env,
            env_from,
            url: String::new(),
            header_env: BTreeMap::new(),
            bearer_env: String::new(),
            platforms,
            enabled,
        })
    } else {
        let Some(url) = obj.get("url").and_then(Value::as_str) else {
            return Err(server_fail(
                name,
                "the URL must be https://, or http:// on this computer, with no query string.",
            ));
        };
        if !is_valid_project_url(url) {
            return Err(server_fail(
                name,
                "the URL must be https://, or http:// on this computer, with no query string.",
            ));
        }
        let wrong_h = "header_env must map a header name to an environment variable name.";
        let mut header_env = BTreeMap::new();
        match obj.get("header_env") {
            None | Some(Value::Null) => {}
            Some(Value::Object(m)) if m.len() <= 8 => {
                for (k, v) in m {
                    let Some(vs) = v.as_str() else {
                        return Err(server_fail(name, wrong_h));
                    };
                    if !is_valid_header_name(k) || !is_valid_env_name(vs) {
                        return Err(server_fail(name, wrong_h));
                    }
                    header_env.insert(k.clone(), vs.to_string());
                }
            }
            _ => return Err(server_fail(name, wrong_h)),
        }
        let bearer_env = match obj.get("bearer_env") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(s)) if s.is_empty() || is_valid_env_name(s) => s.clone(),
            _ => return Err(server_fail(name, wrong_h)),
        };

        Ok(CleanServer {
            name: name.to_string(),
            transport: "http".to_string(),
            command: String::new(),
            args: Vec::new(),
            env: BTreeMap::new(),
            env_from: Vec::new(),
            url: url.to_string(),
            header_env,
            bearer_env,
            platforms: BTreeMap::new(),
            enabled,
        })
    }
}

pub fn clean_server_from_entry(entry: &ServerEntry, platform: &str) -> CleanServer {
    let mut map = Map::new();
    map.insert("transport".into(), Value::String(entry.transport.clone()));
    if !entry.command.is_empty() {
        map.insert("command".into(), Value::String(entry.command.clone()));
    }
    if !entry.args.is_empty() {
        map.insert(
            "args".into(),
            Value::Array(entry.args.iter().cloned().map(Value::String).collect()),
        );
    }
    if !entry.env.is_empty() {
        let mut em = Map::new();
        for (k, v) in &entry.env {
            em.insert(k.clone(), Value::String(v.clone()));
        }
        map.insert("env".into(), Value::Object(em));
    }
    if !entry.env_from.is_empty() {
        map.insert(
            "env_from".into(),
            Value::Array(entry.env_from.iter().cloned().map(Value::String).collect()),
        );
    }
    if !entry.url.is_empty() {
        map.insert("url".into(), Value::String(entry.url.clone()));
    }
    if !entry.header_env.is_empty() {
        let mut hm = Map::new();
        for (k, v) in &entry.header_env {
            hm.insert(k.clone(), Value::String(v.clone()));
        }
        map.insert("header_env".into(), Value::Object(hm));
    }
    if !entry.bearer_env.is_empty() {
        map.insert("bearer_env".into(), Value::String(entry.bearer_env.clone()));
    }
    if let Some(PlatformsSpec::PerSystem(ps)) = &entry.platforms {
        let mut pm = Map::new();
        for (sys, cmd) in ps {
            let mut cm = Map::new();
            cm.insert("command".into(), Value::String(cmd.command.clone()));
            if !cmd.args.is_empty() {
                cm.insert(
                    "args".into(),
                    Value::Array(cmd.args.iter().cloned().map(Value::String).collect()),
                );
            }
            pm.insert(sys.clone(), Value::Object(cm));
        }
        map.insert("platforms".into(), Value::Object(pm));
    }
    clean_server(&entry.name, &Value::Object(map), platform)
        .expect("validated ServerEntry must produce a valid CleanServer")
}

/// Check AGENTS.md portability issues (port of `project_setup.portable_issues`).
pub fn portable_issues(text: &str) -> Vec<String> {
    let mut issues = Vec::new();
    let mut fenced = false;
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
        } else if !fenced
            && line.starts_with('@')
            && line.chars().nth(1).is_some_and(|c| !c.is_whitespace())
            && issues.len() < 10
        {
            issues.push(format!(
                "Line {} is an @import; only some agents expand it.",
                idx + 1
            ));
        }
    }
    if text.len() > CODEX_DOC_CAP {
        issues.push("AGENTS.md is larger than 32 KiB; Codex stops reading there.".to_string());
    }
    if text.chars().count() > HERMES_CHAR_FLOOR {
        issues.push(
            "AGENTS.md has more than 20,000 characters; \
             Hermes may shorten it on small context windows."
                .to_string(),
        );
    }
    if lines.len() > LINE_GUIDE {
        issues.push(format!(
            "AGENTS.md has {} lines; agents follow shorter files better (under 200).",
            lines.len()
        ));
    }
    issues
}

fn check_line(value: &Value, limit: usize, what: &str, empty: bool) -> Result<String, String> {
    let Some(s) = value.as_str() else {
        return Err(format!(
            "{what} must be {}text of at most {limit} characters",
            if empty { "" } else { "non-empty " }
        ));
    };
    if s.chars().count() <= limit && is_printable_str(s) && (empty || !s.trim().is_empty()) {
        Ok(s.to_string())
    } else {
        Err(format!(
            "{what} must be {}text of at most {limit} characters",
            if empty { "" } else { "non-empty " }
        ))
    }
}

fn check_keys<'a>(
    value: &'a Value,
    allowed: &[&str],
    needed: &[&str],
    what: &str,
) -> Result<&'a Map<String, Value>, String> {
    let Some(obj) = value.as_object() else {
        return Err(format!("{what} must be an object"));
    };
    let mut keys: Vec<&String> = obj.keys().collect();
    keys.sort();
    for key in keys {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("{what} has the unknown key {}", plain(key, 60)));
        }
    }
    for &key in needed {
        if !obj.contains_key(key) {
            return Err(format!("{what} needs the key {key}"));
        }
    }
    Ok(obj)
}

fn as_whole(v: Option<&Value>, least: u64) -> Option<u64> {
    let n = v?.as_u64()?;
    if n >= least {
        Some(n)
    } else {
        None
    }
}

fn check_rule(value: &Value, depth: usize) -> Result<Rule, String> {
    if depth > MAX_NESTING {
        return Err(format!("a rule nests more than {MAX_NESTING} deep"));
    }
    let Some(obj) = value.as_object() else {
        return Err("a rule must be an object".to_string());
    };
    let Some(&kind) = RULES.iter().find(|&&name| obj.contains_key(name)) else {
        return Err(format!("a rule needs one of {}", RULES.join(", ")));
    };
    let mut allowed = vec![kind];
    if kind == "package_dep" {
        allowed.push("min_major");
    } else if kind == "mostly" {
        allowed.push("share");
        allowed.push("min_files");
    }
    check_keys(value, &allowed, &[], &format!("the {kind} rule"))?;
    let inner = &obj[kind];

    match kind {
        "file" | "dir" | "glob" => {
            let Some(s) = inner.as_str() else {
                return Err(format!(
                    "the {kind} rule needs a path inside the folder, with no .. and no leading /"
                ));
            };
            if !inside_folder(s) {
                return Err(format!(
                    "the {kind} rule needs a path inside the folder, with no .. and no leading /"
                ));
            }
            Ok(match kind {
                "file" => Rule::File {
                    file: s.to_string(),
                },
                "dir" => Rule::Dir { dir: s.to_string() },
                _ => Rule::Glob {
                    glob: s.to_string(),
                },
            })
        }
        "package_dep" => {
            let Some(arr) = inner.as_array() else {
                return Err("the package_dep rule needs a list of package names".to_string());
            };
            if arr.is_empty() || arr.len() > 32 {
                return Err("the package_dep rule needs a list of package names".to_string());
            }
            let mut names = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(s) = item.as_str() else {
                    return Err("the package_dep rule needs a list of package names".to_string());
                };
                if s.is_empty() || s.chars().count() > 100 || !is_printable_str(s) {
                    return Err("the package_dep rule needs a list of package names".to_string());
                }
                names.push(s.to_string());
            }
            let min_major = if let Some(mm) = obj.get("min_major") {
                match as_whole(Some(mm), 0) {
                    Some(n) => Some(n),
                    None => return Err("min_major must be a whole number".to_string()),
                }
            } else {
                None
            };
            Ok(Rule::PackageDep {
                package_dep: names,
                min_major,
            })
        }
        "mostly" => {
            let Some(arr) = inner.as_array() else {
                return Err("the mostly rule needs a list of file suffixes such as .md".to_string());
            };
            if arr.is_empty() || arr.len() > 16 {
                return Err("the mostly rule needs a list of file suffixes such as .md".to_string());
            }
            let mut suffixes = Vec::with_capacity(arr.len());
            for item in arr {
                let Some(s) = item.as_str() else {
                    return Err(
                        "the mostly rule needs a list of file suffixes such as .md".to_string()
                    );
                };
                let valid = s.starts_with('.')
                    && s.len() >= 2
                    && s.len() <= 17
                    && s[1..].bytes().all(|b| b.is_ascii_alphanumeric());
                if !valid {
                    return Err(
                        "the mostly rule needs a list of file suffixes such as .md".to_string()
                    );
                }
                suffixes.push(s.to_string());
            }
            let share = obj.get("share").and_then(Value::as_f64);
            let min_files = as_whole(obj.get("min_files"), 1);
            match (share, min_files) {
                (Some(sh), Some(mf)) if sh > 0.0 && sh <= 1.0 => Ok(Rule::Mostly {
                    mostly: suffixes,
                    share: sh,
                    min_files: mf,
                }),
                _ => Err(
                    "the mostly rule needs a share between 0 and 1 and a min_files count"
                        .to_string(),
                ),
            }
        }
        _ => {
            let Some(arr) = inner.as_array() else {
                return Err(format!("the {kind} rule needs a list of rules"));
            };
            if arr.is_empty() || arr.len() > MAX_RULES {
                return Err(format!("the {kind} rule needs a list of rules"));
            }
            let mut sub = Vec::with_capacity(arr.len());
            for item in arr {
                sub.push(check_rule(item, depth + 1)?);
            }
            Ok(match kind {
                "all" => Rule::All { all: sub },
                "any" => Rule::Any { any: sub },
                _ => Rule::None { none: sub },
            })
        }
    }
}

fn check_installed(val: &Value, what: &str) -> Result<InstalledCheck, String> {
    let Some(obj) = val.as_object() else {
        return Err(format!(
            "{what}: installed needs app and a path for darwin, linux or win32"
        ));
    };
    if !obj.contains_key("app")
        || obj.len() <= 1
        || !obj
            .keys()
            .all(|k| k == "app" || PLATFORMS.iter().any(|(p, _)| *p == k.as_str()))
    {
        return Err(format!(
            "{what}: installed needs app and a path for darwin, linux or win32"
        ));
    }
    let app = check_line(&obj["app"], 40, &format!("{what}: installed app"), false)?;
    let mut paths = BTreeMap::new();
    for &(system, _) in PLATFORMS {
        if let Some(p) = obj.get(system) {
            let Some(ps) = p.as_str() else {
                return Err(format!(
                    "{what}: installed {system} must be a full path such as \
                     /Applications/… or %LOCALAPPDATA%\\…"
                ));
            };
            if !is_local_path(ps) {
                return Err(format!(
                    "{what}: installed {system} must be a full path such as \
                     /Applications/… or %LOCALAPPDATA%\\…"
                ));
            }
            paths.insert(system.to_string(), ps.to_string());
        }
    }
    Ok(InstalledCheck { app, paths })
}

fn check_entry(entry: &Value) -> Result<McpEntry, String> {
    let Some(obj) = entry.as_object() else {
        return Err("each mcp entry must be an object".to_string());
    };
    let is_builtin = obj.contains_key("builtin");
    let what_initial = if is_builtin {
        "a built-in mcp entry"
    } else {
        "an mcp entry"
    };

    if is_builtin {
        check_keys(entry, BUILTIN_KEYS, BUILTIN_NEEDS, what_initial)?;
        let Some(b) = obj["builtin"].as_str() else {
            return Err(format!("builtin must be one of {}", CAPS.join(", ")));
        };
        if !CAPS.contains(&b) {
            return Err(format!("builtin must be one of {}", CAPS.join(", ")));
        }
        let what = format!("built-in {b}");
        let label = check_line(&obj["label"], 60, &format!("{what}: label"), false)?;
        let network = check_line(&obj["network"], 200, &format!("{what}: network"), false)?;
        let warning = check_line(&obj["warning"], 200, &format!("{what}: warning"), true)?;
        let Some(default) = obj["default"].as_bool() else {
            return Err(format!("{what}: default must be true or false"));
        };
        let requires = check_requires(obj.get("requires"), &what)?;
        let when = match obj.get("when") {
            Some(w) => Some(check_rule(w, 1)?),
            None => None,
        };
        Ok(McpEntry::Builtin(BuiltinEntry {
            builtin: b.to_string(),
            label,
            default,
            network,
            warning,
            requires,
            when,
        }))
    } else {
        check_keys(entry, SERVER_KEYS, SERVER_NEEDS, what_initial)?;
        let per_system = obj.get("platforms").is_some_and(Value::is_object);
        let mut launch_map = Map::new();
        for &k in LAUNCH_KEYS {
            if let Some(v) = obj.get(k) {
                if k != "platforms" || per_system {
                    launch_map.insert(k.to_string(), v.clone());
                }
            }
        }
        let name_str = obj["name"].as_str().unwrap_or("");
        let cleaned = clean_server(name_str, &Value::Object(launch_map), "linux").map_err(|err| {
            let trimmed = err.split(" Fix ").next().unwrap_or(&err).trim_end_matches('.');
            format!("server {trimmed}")
        })?;
        let what = format!("server {}", cleaned.name);
        let publisher = check_line(&obj["publisher"], 60, &format!("{what}: publisher"), false)?;
        let license = check_line(&obj["license"], 40, &format!("{what}: license"), false)?;
        let version = check_line(&obj["version"], 40, &format!("{what}: version"), false)?;
        let Some(source) = obj["source"].as_str() else {
            return Err(format!(
                "{what}: source must be an https:// address of at most 200 characters"
            ));
        };
        if !is_valid_source_url(source) {
            return Err(format!(
                "{what}: source must be an https:// address of at most 200 characters"
            ));
        }
        let Some(checked) = obj["checked"].as_str() else {
            return Err(format!("{what}: checked must be registry or launched"));
        };
        if !CHECKED.contains(&checked) {
            return Err(format!("{what}: checked must be registry or launched"));
        }
        let platforms = if per_system {
            Some(PlatformsSpec::PerSystem(cleaned.platforms.clone()))
        } else if let Some(pv) = obj.get("platforms") {
            let Some(arr) = pv.as_array() else {
                return Err(format!(
                    "{what}: platforms must list some of {}",
                    PLATFORMS
                        .iter()
                        .map(|(k, _)| *k)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            };
            let mut list = Vec::with_capacity(arr.len());
            let mut seen = BTreeSet::new();
            for item in arr {
                let Some(s) = item.as_str() else {
                    return Err(format!(
                        "{what}: platforms must list some of {}",
                        PLATFORMS
                            .iter()
                            .map(|(k, _)| *k)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                };
                if !PLATFORMS.iter().any(|(k, _)| *k == s) || !seen.insert(s.to_string()) {
                    return Err(format!(
                        "{what}: platforms must list some of {}",
                        PLATFORMS
                            .iter()
                            .map(|(k, _)| *k)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                list.push(s.to_string());
            }
            if list.is_empty() {
                return Err(format!(
                    "{what}: platforms must list some of {}",
                    PLATFORMS
                        .iter()
                        .map(|(k, _)| *k)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            Some(PlatformsSpec::List(list))
        } else {
            None
        };
        let installed = match obj.get("installed") {
            Some(iv) => Some(check_installed(iv, &what)?),
            None => None,
        };
        let runs_code = match obj.get("runs_code") {
            None => false,
            Some(Value::Bool(b)) => *b,
            _ => return Err(format!("{what}: runs_code must be true or false")),
        };
        let label = check_line(&obj["label"], 60, &format!("{what}: label"), false)?;
        let network = check_line(&obj["network"], 200, &format!("{what}: network"), false)?;
        let warning = check_line(&obj["warning"], 200, &format!("{what}: warning"), true)?;
        let Some(default) = obj["default"].as_bool() else {
            return Err(format!("{what}: default must be true or false"));
        };
        let requires = check_requires(obj.get("requires"), &what)?;
        let when = match obj.get("when") {
            Some(w) => Some(check_rule(w, 1)?),
            None => None,
        };

        Ok(McpEntry::Server(ServerEntry {
            name: cleaned.name,
            label,
            publisher,
            source: source.to_string(),
            license,
            version,
            checked: checked.to_string(),
            transport: cleaned.transport,
            command: if per_system {
                String::new()
            } else {
                cleaned.command
            },
            args: if per_system { Vec::new() } else { cleaned.args },
            env: cleaned.env,
            env_from: cleaned.env_from,
            url: cleaned.url,
            header_env: cleaned.header_env,
            bearer_env: cleaned.bearer_env,
            platforms,
            requires,
            default,
            network,
            warning,
            when,
            installed,
            runs_code,
        }))
    }
}

fn check_requires(val: Option<&Value>, what: &str) -> Result<Vec<String>, String> {
    let Some(v) = val else {
        return Ok(Vec::new());
    };
    let tool_list = TOOLS.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", ");
    let Some(arr) = v.as_array() else {
        return Err(format!("{what}: requires may list {tool_list}"));
    };
    let mut out = Vec::with_capacity(arr.len());
    let mut seen = BTreeSet::new();
    for item in arr {
        let Some(s) = item.as_str() else {
            return Err(format!("{what}: requires may list {tool_list}"));
        };
        if !TOOLS.iter().any(|(k, _)| *k == s) || !seen.insert(s.to_string()) {
            return Err(format!("{what}: requires may list {tool_list}"));
        }
        out.push(s.to_string());
    }
    Ok(out)
}

fn check_kit_data(kit_id: &str, data: &Value) -> Result<Kit, String> {
    let obj = check_keys(data, KIT_KEYS, KIT_KEYS, "kit.json")?;
    if obj["schema"].as_u64() != Some(1) {
        return Err("schema must be 1".to_string());
    }
    if obj["id"].as_str() != Some(kit_id) {
        return Err("id must equal the folder name".to_string());
    }
    let label = check_line(&obj["label"], 60, "label", false)?;
    let summary = check_line(&obj["summary"], 200, "summary", false)?;
    let works_with = check_line(&obj["works_with"], 120, "works_with", true)?;
    let Some(version) = obj["version"].as_str() else {
        return Err("version must look like 0.4.0".to_string());
    };
    if !is_valid_version(version) {
        return Err("version must look like 0.4.0".to_string());
    }
    let Some(priority) = obj["priority"].as_u64().filter(|&p| p <= 100) else {
        return Err("priority must be a whole number from 0 to 100".to_string());
    };

    let Some(detect_obj) = obj["detect"].as_object() else {
        return Err(format!(
            "detect needs strong and weak lists of at most {MAX_RULES} rules each"
        ));
    };
    if detect_obj.len() != 2
        || !detect_obj.contains_key("strong")
        || !detect_obj.contains_key("weak")
    {
        return Err(format!(
            "detect needs strong and weak lists of at most {MAX_RULES} rules each"
        ));
    }
    let (Some(strong_arr), Some(weak_arr)) = (
        detect_obj["strong"].as_array(),
        detect_obj["weak"].as_array(),
    ) else {
        return Err(format!(
            "detect needs strong and weak lists of at most {MAX_RULES} rules each"
        ));
    };
    if strong_arr.len() > MAX_RULES || weak_arr.len() > MAX_RULES {
        return Err(format!(
            "detect needs strong and weak lists of at most {MAX_RULES} rules each"
        ));
    }
    let mut strong = Vec::with_capacity(strong_arr.len());
    for r in strong_arr {
        strong.push(check_rule(r, 1)?);
    }
    let mut weak = Vec::with_capacity(weak_arr.len());
    for r in weak_arr {
        weak.push(check_rule(r, 1)?);
    }

    let Some(skills_arr) = obj["skills"].as_array() else {
        return Err(format!(
            "skills must be a list of at most {MAX_SKILLS} entries"
        ));
    };
    if skills_arr.len() > MAX_SKILLS {
        return Err(format!(
            "skills must be a list of at most {MAX_SKILLS} entries"
        ));
    }
    let mut skills = Vec::with_capacity(skills_arr.len());
    let mut seen_skills = BTreeSet::new();
    for s in skills_arr {
        let sobj = check_keys(s, &["name", "when"], &["name"], "a skills entry")?;
        let Some(name) = sobj["name"].as_str() else {
            return Err(
                "a skill name must use lowercase letters, digits and single dashes, at most 64 characters"
                    .to_string(),
            );
        };
        if !is_valid_skill_name(name) {
            return Err(
                "a skill name must use lowercase letters, digits and single dashes, at most 64 characters"
                    .to_string(),
            );
        }
        let when = match sobj.get("when") {
            Some(w) => Some(check_rule(w, 1)?),
            None => None,
        };
        if !seen_skills.insert(name.to_string()) {
            return Err("skills lists the same skill twice".to_string());
        }
        skills.push(SkillSpec {
            name: name.to_string(),
            when,
        });
    }

    let Some(mcp_arr) = obj["mcp"].as_array() else {
        return Err(format!(
            "mcp must be a list of at most {MAX_SERVERS} entries"
        ));
    };
    if mcp_arr.len() > MAX_SERVERS {
        return Err(format!(
            "mcp must be a list of at most {MAX_SERVERS} entries"
        ));
    }
    let mut mcp = Vec::with_capacity(mcp_arr.len());
    let mut seen_idents = BTreeSet::new();
    for entry in mcp_arr {
        let parsed = check_entry(entry)?;
        if !seen_idents.insert(parsed.ident()) {
            return Err("mcp lists the same entry twice".to_string());
        }
        mcp.push(parsed);
    }

    Ok(Kit {
        schema: 1,
        id: kit_id.to_string(),
        label,
        summary,
        works_with,
        version: version.to_string(),
        priority: priority as u32,
        detect: DetectRules { strong, weak },
        skills,
        mcp,
        agents_md: String::new(),
        skill_files: BTreeMap::new(),
        skill_meta: BTreeMap::new(),
    })
}

pub fn strip_valid_placeholders(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find("{{") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let matched = [
            "{{project}}",
            "{{cmd:install}}",
            "{{cmd:dev}}",
            "{{cmd:test}}",
            "{{cmd:lint}}",
            "{{cmd:build}}",
            "{{cmd:typecheck}}",
        ]
        .iter()
        .find(|&&p| after.starts_with(p));
        if let Some(p) = matched {
            rest = &after[p.len()..];
        } else {
            out.push_str("{{");
            rest = &after[2..];
        }
    }
    out.push_str(rest);
    out
}

fn check_template(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("AGENTS.md is empty".to_string());
    }
    let left = strip_valid_placeholders(text);
    if left.contains("{{") || left.contains("}}") {
        return Err("AGENTS.md uses a placeholder Eva does not fill".to_string());
    }
    let issues = portable_issues(text);
    if let Some(first) = issues.first() {
        return Err(format!(
            "AGENTS.md is not portable: {}",
            first.trim_end_matches('.')
        ));
    }
    Ok(())
}

fn decode_kit_text(raw: &[u8], cap: usize, label: &str) -> Result<String, String> {
    if raw.len() > cap {
        return Err(format!("{label} is larger than {} KiB", cap / 1024));
    }
    let bytes = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(raw);
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{label} is not UTF-8 text"))?;
    if text.contains('\0') {
        return Err(format!("{label} is not UTF-8 text"));
    }
    Ok(unix_newlines(text))
}

fn read_kit_text(path: &Path, cap: usize, label: &str) -> Result<Option<String>, String> {
    let Some(raw) = peek_regular(path, cap) else {
        return Ok(None);
    };
    decode_kit_text(&raw, cap, label).map(Some)
}

fn sorted_non_dot_entries(folder: &Path) -> Vec<fs::DirEntry> {
    let Ok(rd) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut entries: Vec<fs::DirEntry> = rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .collect();
    entries.sort_by_key(|e| e.file_name());
    entries
}

fn skill_paths_on_disk(folder: &Path, where_path: &str) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    for entry in sorted_non_dot_entries(folder) {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ft = entry
            .file_type()
            .map_err(|_| format!("{where_path}/{name} must be a plain file"))?;
        if ft.is_dir() && !ft.is_symlink() {
            for inner in sorted_non_dot_entries(&folder.join(&name)) {
                let iname = inner.file_name().to_string_lossy().into_owned();
                let ift = inner.file_type().map_err(|_| {
                    format!("{where_path}/{name}/{iname} must be a plain file, one folder level deep")
                })?;
                if !ift.is_file() || ift.is_symlink() {
                    return Err(format!(
                        "{where_path}/{name}/{iname} must be a plain file, one folder level deep"
                    ));
                }
                found.push(format!("{name}/{iname}"));
            }
        } else {
            if !ft.is_file() || ft.is_symlink() {
                return Err(format!("{where_path}/{name} must be a plain file"));
            }
            found.push(name);
        }
    }
    Ok(found)
}

fn load_skill_from_folder(
    folder: &Path,
    name: &str,
) -> Result<Option<(BTreeMap<String, String>, String)>, String> {
    let where_path = format!("skills/{name}");
    let meta = match fs::symlink_metadata(folder) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(format!("{where_path} must be a real folder")),
    };
    if !meta.file_type().is_dir() || meta.file_type().is_symlink() {
        return Err(format!("{where_path} must be a real folder"));
    }
    let listed = skill_paths_on_disk(folder, &where_path)?;
    if !listed.iter().any(|p| p == "SKILL.md") {
        return Err(format!("{where_path} has no SKILL.md"));
    }
    if listed.len() > MAX_SKILL_FILES {
        return Err(format!(
            "{where_path} holds more than {MAX_SKILL_FILES} files"
        ));
    }
    let mut files = BTreeMap::new();
    for rel in listed {
        let file = inside(folder, &rel).map_err(|_| {
            format!(
                "{where_path}/{} has a name that cannot be written into a project",
                plain(&rel, 120)
            )
        })?;
        let text = read_kit_text(&file, MAX_KIT_FILE, &format!("{where_path}/{rel}"))?
            .ok_or_else(|| format!("{where_path}/{rel} cannot be read"))?;
        files.insert(rel, text);
    }
    let desc = skill_description(name, &files["SKILL.md"], &where_path)?;
    Ok(Some((files, desc)))
}

fn load_kit_from_disk_inner(kit_id: &str, folder: &Path) -> Result<Kit, KitError> {
    let raw = match read_kit_text(&folder.join("kit.json"), MAX_KIT, "kit.json") {
        Ok(Some(text)) => text,
        Ok(None) => return Err(KitError::new(NO_KIT)),
        Err(flaw) => return Err(KitError::new(format!("kits/{kit_id}: {flaw}."))),
    };
    let result = (|| -> Result<Kit, String> {
        let data: Value =
            serde_json::from_str(&raw).map_err(|_| "kit.json is not valid JSON".to_string())?;
        let mut kit = check_kit_data(kit_id, &data)?;
        if let Some(template) = read_kit_text(&folder.join("AGENTS.md"), MAX_KIT_FILE, "AGENTS.md")?
        {
            check_template(&template)?;
            kit.agents_md = template;
        }
        let names: Vec<String> = kit.skills.iter().map(|s| s.name.clone()).collect();
        for entry in sorted_non_dot_entries(&folder.join("skills")) {
            let ename = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().is_ok_and(|ft| ft.is_dir()) && !names.contains(&ename) {
                return Err(format!(
                    "skills/{} is not listed in kit.json",
                    plain(&ename, 80)
                ));
            }
        }
        for name in &names {
            if let Some((files, desc)) = load_skill_from_folder(&folder.join("skills").join(name), name)? {
                kit.skill_files.insert(name.clone(), files);
                kit.skill_meta
                    .insert(name.clone(), SkillMeta { description: desc });
            }
        }
        Ok(kit)
    })();
    result.map_err(|flaw| KitError::new(format!("kits/{kit_id}: {flaw}.")))
}

fn load_bundled_kit_inner(bundled: &BundledKit) -> Result<Kit, KitError> {
    let kit_id = bundled.id;
    let result = (|| -> Result<Kit, String> {
        let raw = decode_kit_text(bundled.kit_json.as_bytes(), MAX_KIT, "kit.json")?;
        let data: Value =
            serde_json::from_str(&raw).map_err(|_| "kit.json is not valid JSON".to_string())?;
        let mut kit = check_kit_data(kit_id, &data)?;
        if let Some(agents) = bundled.agents_md {
            let template = decode_kit_text(agents.as_bytes(), MAX_KIT_FILE, "AGENTS.md")?;
            check_template(&template)?;
            kit.agents_md = template;
        }
        let names: Vec<String> = kit.skills.iter().map(|s| s.name.clone()).collect();
        for bs in bundled.skills {
            if !names.iter().any(|n| n == bs.name) {
                return Err(format!(
                    "skills/{} is not listed in kit.json",
                    plain(bs.name, 80)
                ));
            }
        }
        for name in &names {
            if let Some(bs) = bundled.skills.iter().find(|s| s.name == name) {
                let where_path = format!("skills/{name}");
                if !bs.files.iter().any(|(rel, _)| *rel == "SKILL.md") {
                    return Err(format!("{where_path} has no SKILL.md"));
                }
                if bs.files.len() > MAX_SKILL_FILES {
                    return Err(format!(
                        "{where_path} holds more than {MAX_SKILL_FILES} files"
                    ));
                }
                let mut files = BTreeMap::new();
                for &(rel, content) in bs.files {
                    if !rel.split('/').all(is_valid_segment) {
                        return Err(format!(
                            "{where_path}/{} has a name that cannot be written into a project",
                            plain(rel, 120)
                        ));
                    }
                    let text =
                        decode_kit_text(content.as_bytes(), MAX_KIT_FILE, &format!("{where_path}/{rel}"))?;
                    files.insert(rel.to_string(), text);
                }
                let desc = skill_description(name, &files["SKILL.md"], &where_path)?;
                kit.skill_files.insert(name.clone(), files);
                kit.skill_meta
                    .insert(name.clone(), SkillMeta { description: desc });
            }
        }
        Ok(kit)
    })();
    result.map_err(|flaw| KitError::new(format!("kits/{kit_id}: {flaw}.")))
}

/// Load a bundled starter kit by ID.
pub fn load_kit(kit_id: &str) -> Result<Kit, KitError> {
    if !is_valid_kit_id(kit_id) {
        return Err(KitError::new(NO_KIT));
    }
    let Some(bundled) = BUNDLED_KITS.iter().find(|k| k.id == kit_id) else {
        return Err(KitError::new(NO_KIT));
    };
    load_bundled_kit_inner(bundled)
}

/// Load a starter kit from a directory containing `<kit_id>/kit.json`.
pub fn load_kit_from_dir(root: &Path, kit_id: &str) -> Result<Kit, KitError> {
    if !is_valid_kit_id(kit_id) {
        return Err(KitError::new(NO_KIT));
    }
    load_kit_from_disk_inner(kit_id, &root.join(kit_id))
}

/// Load every valid bundled kit in `ORDER`, then remaining IDs alphabetically.
pub fn catalog_bundled() -> Vec<Kit> {
    let mut names: BTreeSet<&str> = BUNDLED_KITS.iter().map(|k| k.id).collect();
    let mut ordered: Vec<&str> = ORDER
        .iter()
        .copied()
        .filter(|id| names.remove(id))
        .collect();
    ordered.extend(names.into_iter().filter(|id| is_valid_kit_id(id)));
    ordered
        .into_iter()
        .filter_map(|id| load_kit(id).ok())
        .collect()
}

/// Load every valid kit under `root` in `ORDER`, then remaining valid IDs alphabetically.
pub fn catalog_from_dir(root: &Path) -> Vec<Kit> {
    let Ok(rd) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: BTreeSet<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|ft| ft.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    let mut ordered: Vec<String> = ORDER
        .iter()
        .filter(|&&id| names.remove(id))
        .map(|&id| id.to_string())
        .collect();
    ordered.extend(names.into_iter().filter(|id| is_valid_kit_id(id)));
    ordered
        .into_iter()
        .filter_map(|id| load_kit_from_dir(root, &id).ok())
        .collect()
}

pub fn offered_skills(kit: &Kit) -> Vec<&SkillSpec> {
    kit.skills
        .iter()
        .filter(|s| kit.skill_files.contains_key(&s.name))
        .collect()
}

pub fn skill_row(kit: &Kit, skill: &SkillSpec) -> SkillSummary {
    SkillSummary {
        name: skill.name.clone(),
        description: kit
            .skill_meta
            .get(&skill.name)
            .map(|m| m.description.clone())
            .unwrap_or_default(),
    }
}

pub fn list_skills_of_kit(kit: &Kit) -> Vec<SkillSummary> {
    offered_skills(kit)
        .into_iter()
        .map(|s| skill_row(kit, s))
        .collect()
}

pub fn resolve_skill_name<'a>(kit: &'a Kit, skill_name: &'a str) -> Option<&'a str> {
    if kit.skill_files.contains_key(skill_name) {
        return Some(skill_name);
    }
    if let Some(stripped) = skill_name.strip_prefix("workbench-") {
        if kit.skill_files.contains_key(stripped) {
            return Some(stripped);
        }
    }
    None
}

pub fn load_skill_from_kit(kit: &Kit, skill_name: &str) -> Result<SkillData, KitError> {
    let Some(resolved) = resolve_skill_name(kit, skill_name) else {
        return Err(KitError::new(format!(
            "That kit does not include {}.",
            plain(skill_name, 80)
        )));
    };
    let files = &kit.skill_files[resolved];
    let description = kit
        .skill_meta
        .get(resolved)
        .map(|m| m.description.clone())
        .unwrap_or_default();
    Ok(SkillData {
        name: resolved.to_string(),
        description,
        files: files.clone(),
    })
}

pub fn entry_visible(entry: &McpEntry, env: &dyn HostEnv) -> bool {
    match entry {
        McpEntry::Builtin(_) => true,
        McpEntry::Server(s) => match &s.platforms {
            None => true,
            Some(PlatformsSpec::PerSystem(_)) => true,
            Some(PlatformsSpec::List(list)) => list.iter().any(|p| p == env.platform()),
        },
    }
}

pub fn entry_available(entry: &McpEntry, env: &dyn HostEnv) -> bool {
    match entry {
        McpEntry::Builtin(_) => true,
        McpEntry::Server(s) => match &s.platforms {
            Some(PlatformsSpec::PerSystem(map)) => map.contains_key(env.platform()),
            Some(PlatformsSpec::List(list)) => list.iter().any(|p| p == env.platform()),
            None => true,
        },
    }
}

pub fn entry_installed(entry: &McpEntry, env: &dyn HostEnv) -> bool {
    let McpEntry::Server(s) = entry else {
        return true;
    };
    let Some(installed) = &s.installed else {
        return true;
    };
    let Some(where_path) = installed.paths.get(env.platform()) else {
        return false;
    };
    let Some(expanded) = crate::env::local_path(where_path, env) else {
        return false;
    };
    env.is_file(&expanded)
}

pub fn entry_note(entry: &McpEntry, env: &dyn HostEnv) -> String {
    if !entry_available(entry, env) {
        if let McpEntry::Server(s) = entry {
            if let Some(PlatformsSpec::PerSystem(map)) = &s.platforms {
                let systems = platform_names(map);
                let here = PLATFORMS
                    .iter()
                    .find(|(k, _)| *k == env.platform())
                    .map(|(_, label)| *label)
                    .unwrap_or("this system");
                return format!("Not available on {here}; it runs on {systems}.");
            }
        }
    }
    if !entry_installed(entry, env) {
        if let McpEntry::Server(s) = entry {
            if let Some(inst) = &s.installed {
                return format!("Install {} to use this.", inst.app);
            }
        }
    }
    String::new()
}

pub fn mcp_row(entry: &McpEntry, env: &dyn HostEnv) -> McpRow {
    let available = entry_available(entry, env);
    let installed = if available {
        entry_installed(entry, env)
    } else {
        false
    };
    let note = entry_note(entry, env);
    match entry {
        McpEntry::Builtin(b) => McpRow {
            name: None,
            builtin: Some(b.builtin.clone()),
            label: b.label.clone(),
            publisher: "Eva".to_string(),
            license: String::new(),
            version: String::new(),
            checked: String::new(),
            transport: "builtin".to_string(),
            summary: String::new(),
            requires: b.requires.clone(),
            default: b.default,
            network: b.network.clone(),
            warning: b.warning.clone(),
            source: String::new(),
            needs: Vec::new(),
            note,
            runs_code: false,
            available,
            installed,
        },
        McpEntry::Server(s) => {
            let cleaned = clean_server_from_entry(s, env.platform());
            McpRow {
                name: Some(s.name.clone()),
                builtin: None,
                label: s.label.clone(),
                publisher: s.publisher.clone(),
                license: s.license.clone(),
                version: s.version.clone(),
                checked: s.checked.clone(),
                transport: s.transport.clone(),
                summary: cleaned.summary(),
                requires: s.requires.clone(),
                default: s.default,
                network: s.network.clone(),
                warning: s.warning.clone(),
                source: s.source.clone(),
                needs: cleaned.receives(),
                note,
                runs_code: s.runs_code,
                available,
                installed,
            }
        }
    }
}

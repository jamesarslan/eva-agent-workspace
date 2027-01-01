//! One box for every way to name a tool server: an address, a command, the JSON or TOML of a
//! README, an install link, or the name of an app in the catalogue.
//!
//! Reading text starts nothing and contacts nobody. It only says what Eva would connect to and
//! what is still missing.

pub mod found;
mod link;
pub use link::offers_full_access;
mod page;
mod refusal;
mod server;
pub mod sign_in;
mod text;

use std::collections::BTreeMap;
use std::fmt;

use base64::Engine as _;
use serde_json::{Map, Value};
use url::Url;

use crate::catalog::{Catalog, ServiceEntry, Transport};
pub use link::Trouble;
pub use refusal::{about_the_key, No};
use server::Written;

/// Longest text the box takes.
pub const MAX_TEXT: usize = 64 * 1024;
/// Most servers taken from one text.
const MAX_SERVERS: usize = 40;

const PROGRAMS: &[&str] = &[
    "npx", "uvx", "docker", "podman", "node", "python", "python3", "py", "bunx", "bun", "deno", "pipx", "uv", "npm",
    "pnpm", "yarn", "dnx",
];

/// What Eva understood about one server.
#[derive(Clone, PartialEq, Eq)]
pub struct Understood {
    /// The plugin this becomes: one of the catalogue, or a new one with its own fields.
    pub entry: ServiceEntry,
    /// The plugin is one of the shipped catalogue.
    pub known: bool,
    /// Keys that were in the text, by field. They go to the vault and nowhere else.
    pub given: BTreeMap<String, String>,
    /// Things the person should know before connecting.
    pub notes: Vec<String>,
}

impl fmt::Debug for Understood {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let given: Vec<&String> = self.given.keys().collect();
        f.debug_struct("Understood").field("entry", &self.entry.id).field("known", &self.known)
            .field("given", &given).field("notes", &self.notes).finish()
    }
}

/// Read what a person pasted or typed.
pub fn understand(text: &str, catalog: &Catalog) -> Result<Vec<Understood>, String> {
    if text.len() > MAX_TEXT {
        return Err("This text is too long. Paste only the part about the server.".into());
    }
    let text = without_fence(text);
    if text.is_empty() {
        return Err("Paste a link, a command or JSON, or type a name.".into());
    }
    if !text.contains(['\n', ' ']) {
        if let Some(written) = install_link(text)? {
            return each(written, catalog);
        }
    }
    let written = if text.starts_with('{') || text.starts_with("//") || (text.starts_with('"') && text.contains(':')) {
        servers_in(&text::json(text)?)?
    } else if text.lines().any(|l| l.trim_start().starts_with("[mcp_servers")) {
        let table: toml::Value = toml::from_str(text).map_err(|e| format!("This Codex setting has a mistake: {}.", e.message()))?;
        servers_in(&serde_json::to_value(table).unwrap_or(Value::Null))?
    } else if let Some(written) = command(text)? {
        vec![written]
    } else {
        return names(text, catalog);
    };
    each(written, catalog)
}

fn each(written: Vec<Written>, catalog: &Catalog) -> Result<Vec<Understood>, String> {
    if written.len() > MAX_SERVERS {
        return Err(format!("This text has more than {MAX_SERVERS} servers. Paste fewer at a time."));
    }
    let one = written.len() == 1;
    let mut found = Vec::new();
    let mut problem = None;
    for item in written {
        let name = item.name.clone();
        match server::understand(item, catalog) {
            Ok(understood) => found.push(understood),
            Err(e) => problem = Some(if one || name.is_empty() { e } else { format!("{name}: {e}") }),
        }
    }
    match (found.is_empty(), problem) {
        (true, Some(problem)) => Err(problem),
        (true, None) => Err("There is no server in this text.".into()),
        (false, problem) => {
            if let Some(problem) = problem {
                found[0].notes.push(problem);
            }
            Ok(found)
        }
    }
}

/// The inside of the first code block, or the text itself, without a prompt sign in front.
fn without_fence(text: &str) -> &str {
    let text = text.trim();
    let inner = text.split_once("```").and_then(|(_, rest)| Some(rest.split_once('\n')?.1.split("```").next().unwrap_or("")));
    let text = inner.map(str::trim).filter(|t| !t.is_empty()).unwrap_or(text);
    let text = text.strip_prefix("$ ").or_else(|| text.strip_prefix("> ")).unwrap_or(text);
    text.trim_matches('`').trim()
}

/// Every server in one of the shapes that programs keep them in.
pub(crate) fn servers_in(data: &Value) -> Result<Vec<Written>, String> {
    const LISTS: &[&str] = &["mcpServers", "servers", "mcp_servers", "mcp.servers", "amp.mcpServers", "context_servers", "extensions", "mcp"];
    let none = "Eva found no server in this JSON. It needs a \"command\" or a \"url\". Copy the whole block from the page of the server.";
    let map = data.as_object().ok_or(none)?;
    let inputs = inputs(map.get("inputs"));
    let is_server = |v: &Value| v.as_object().is_some_and(|o| ["command", "cmd", "url", "httpUrl", "serverUrl", "uri"].iter().any(|k| o.contains_key(*k)));
    let mut out = Vec::new();
    let mut add = |servers: &Map<String, Value>| {
        out.extend(servers.iter().filter(|(_, v)| is_server(v)).map(|(name, v)| written(name, v, &inputs)));
    };
    if is_server(data) {
        let name = map.get("name").and_then(Value::as_str).unwrap_or_default();
        return Ok(vec![written(name, data, &inputs)]);
    }
    match LISTS.iter().find_map(|key| map.get(*key)?.as_object()) {
        // VS Code and others put the list one step deeper: "mcp": { "servers": { … } }.
        Some(list) => match LISTS.iter().find_map(|key| list.get(*key)?.as_object().filter(|_| !is_server(&list[*key]))) {
            Some(inner) => add(inner),
            None => add(list),
        },
        None => add(map),
    }
    if out.is_empty() { Err(none.into()) } else { Ok(out) }
}

fn inputs(list: Option<&Value>) -> BTreeMap<String, (String, bool)> {
    list.and_then(Value::as_array).into_iter().flatten().filter_map(|input| {
        let text = input["description"].as_str().unwrap_or_default().trim_end_matches(['.', ':']).to_string();
        Some((input["id"].as_str()?.to_string(), (text, input["password"].as_bool() == Some(true))))
    }).collect()
}

fn pairs(server: &Value, keys: &[&str]) -> Vec<(String, String)> {
    keys.iter().filter_map(|k| server[*k].as_object()).flatten().filter_map(|(k, v)| {
        let text = match v {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            Value::Bool(_) | Value::Number(_) => v.to_string(),
            _ => return None,
        };
        Some((k.clone(), text))
    }).collect()
}

fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(|v| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(_) | Value::Bool(_) => Some(v.to_string()),
        _ => None,
    }).collect()
}

fn written(name: &str, server: &Value, inputs: &BTreeMap<String, (String, bool)>) -> Written {
    let text = |keys: &[&str]| keys.iter().find_map(|k| server[*k].as_str()).unwrap_or_default().trim().to_string();
    let mut out = Written {
        name: name.to_string(),
        url: text(&["url", "httpUrl", "serverUrl", "uri"]),
        env: pairs(server, &["env", "environment", "envs"]),
        headers: pairs(server, &["headers", "http_headers"]),
        inputs: inputs.clone(),
        ..Written::default()
    };
    // goose lists the keys it asks for by name only.
    out.env.extend(strings(&server["env_keys"]).into_iter().map(|k| (k, String::new())));
    if let Some(var) = server["bearer_token_env_var"].as_str() {
        out.headers.push(("Authorization".into(), format!("Bearer ${{{var}}}")));
    }
    out.headers.extend(pairs(server, &["env_http_headers"]).into_iter().map(|(k, var)| (k, format!("${{{var}}}"))));
    let mut line = strings(&server["command"]);
    if line.is_empty() {
        let command = text(&["command", "cmd"]);
        // Some pages put the whole line in "command".
        line = match text::words(&command) {
            Ok(words) if words.len() > 1 && PROGRAMS.contains(&words[0].as_str()) => words,
            _ if command.is_empty() => Vec::new(),
            _ => vec![command],
        };
    }
    line.extend(strings(&server["args"]));
    if !line.is_empty() {
        out.command = line.remove(0);
        out.args = line;
    }
    if server["type"] == "sse" || server["transport"] == "sse" {
        out.notes.push("This entry asks for the older kind of connection (SSE). Eva tries the newer one at the same address.".into());
    }
    if server["cwd"].as_str().is_some_and(|c| !c.is_empty()) {
        out.notes.push("Eva starts it in its own folder and not in the one this entry names.".into());
    }
    out
}

/// A typed command, an address, or the command with which another agent adds a server.
fn command(text: &str) -> Result<Option<Written>, String> {
    let first = text.split_whitespace().next().unwrap_or_default();
    if first.contains("://") {
        if text.contains(char::is_whitespace) {
            return Err("Paste only the address of the server, without other text.".into());
        }
        return web_page(first).map(Some);
    }
    let assigned = first.split_once('=').is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
    let adds = ["claude mcp add", "codex mcp add", "gemini mcp add", "amp mcp add", "eva mcp add", "code --add-mcp"].iter().any(|a| text.starts_with(a));
    let path = first.starts_with(['/', '~']) || first.get(1..3) == Some(":\\");
    let short = first.rsplit(['/', '\\']).next().unwrap_or(first);
    if !(assigned || adds || path || PROGRAMS.contains(&short) || text.split_whitespace().skip(1).any(|w| w.starts_with("--"))) {
        return Ok(None);
    }
    let mut line = text::words(text)?;
    if adds {
        return other_agent(line).map(Some);
    }
    let mut out = Written::default();
    while let Some((name, value)) = line.first().and_then(|w| w.split_once('=')).filter(|(n, _)| !n.contains(['-', '/'])) {
        out.env.push((name.to_string(), value.to_string()));
        line.remove(0);
    }
    if line.is_empty() {
        return Err("Eva sees settings but no command after them. Paste the whole line.".into());
    }
    out.command = line.remove(0);
    out.args = line;
    Ok(Some(out))
}

/// `claude mcp add --transport http linear https://… --header "…"` and its relatives.
fn other_agent(line: Vec<String>) -> Result<Written, String> {
    if line.get(1).is_some_and(|w| w == "--add-mcp") || line.get(2).is_some_and(|w| w == "add-json") {
        let json = line.iter().find(|w| w.trim_start().starts_with('{')).ok_or("Eva found no JSON in this command.")?;
        let mut found = servers_in(&text::json(json)?)?.into_iter().next().ok_or("Eva found no server in this command.")?;
        if found.name.is_empty() {
            found.name = line.get(3).filter(|w| !w.starts_with('{')).cloned().unwrap_or_default();
        }
        return Ok(found);
    }
    let mut out = Written::default();
    let mut plain = Vec::new();
    let mut rest = line.into_iter().skip(3);
    while let Some(word) = rest.next() {
        match word.as_str() {
            "--" => {
                plain.extend(rest.by_ref());
            }
            "-e" | "--env" => {
                if let Some((k, v)) = rest.next().as_deref().and_then(|p| p.split_once('=')) {
                    out.env.push((k.into(), v.into()));
                }
            }
            "-H" | "--header" => {
                if let Some((k, v)) = rest.next().as_deref().and_then(|p| p.split_once(':')) {
                    out.headers.push((k.trim().into(), v.trim().into()));
                }
            }
            "--url" => plain.extend(rest.next()),
            "--bearer-token-env-var" => {
                if let Some(var) = rest.next() {
                    out.headers.push(("Authorization".into(), format!("Bearer ${{{var}}}")));
                }
            }
            "-s" | "--scope" | "-t" | "--transport" => {
                rest.next();
            }
            // Once the command has begun, its own options belong to it.
            _ if word.starts_with('-') && plain.len() < 2 => {}
            _ => plain.push(word),
        }
    }
    if plain.len() < 2 {
        return Err("This command names no server address and no program. Copy the whole line.".into());
    }
    out.name = plain.remove(0);
    if plain[0].contains("://") {
        out.url = plain.remove(0);
    } else {
        out.command = plain.remove(0);
        out.args = plain;
    }
    Ok(out)
}

/// A link to a package page starts that package. Any other page is not a server.
fn web_page(link: &str) -> Result<Written, String> {
    let page = |what: &str| Err(format!("This link opens {what}, not a server. Open it, then copy the address, the command or the JSON it shows."));
    let url = Url::parse(link).map_err(|_| "This address has a mistake. Copy it again.")?;
    let steps: Vec<&str> = url.path_segments().into_iter().flatten().filter(|s| !s.is_empty()).collect();
    let run = |command: &str, args: &[&str]| Ok(Written { command: command.into(), args: args.iter().map(|a| a.to_string()).collect(), ..Written::default() });
    match (url.host_str().unwrap_or_default().trim_start_matches("www."), steps.as_slice()) {
        ("npmjs.com", ["package", scope, name, ..]) if scope.starts_with('@') => run("npx", &["-y", &format!("{scope}/{name}")]),
        ("npmjs.com", ["package", name, ..]) => run("npx", &["-y", name]),
        ("pypi.org", ["project", name, ..]) => run("uvx", &[name]),
        ("github.com" | "gitlab.com" | "npmjs.com" | "pypi.org", _) => page("a page about software"),
        ("smithery.ai" | "mcp.so" | "glama.ai" | "pulsemcp.com" | "hub.docker.com", _) => page("a page in a directory"),
        _ => Ok(Written { url: link.to_string(), ..Written::default() }),
    }
}

/// Links with which Cursor, VS Code and goose install a server.
fn install_link(text: &str) -> Result<Option<Vec<Written>>, String> {
    let Ok(url) = Url::parse(text) else { return Ok(None) };
    let query = |key: &str| url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned());
    let broken = "This install link has no server Eva can read. Copy the command or the JSON from the page.";
    let host = url.host_str().unwrap_or_default();
    let named = |data: Value| -> Result<Option<Vec<Written>>, String> {
        let mut found = servers_in(&data).map_err(|_| broken.to_string())?;
        if let (Some(name), [one]) = (query("name"), found.as_mut_slice()) {
            one.name = name;
        }
        Ok(Some(found))
    };
    match url.scheme() {
        "vscode" | "vscode-insiders" if url.path().starts_with("mcp/install") => {
            let raw = format!("v={}", url.query().unwrap_or_default().replace('+', "%2B").replace('&', "%26"));
            let data = url::form_urlencoded::parse(raw.as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default();
            named(text::json(&data).map_err(|_| broken)?)
        }
        "goose" => {
            let all = |key: &str| url.query_pairs().filter(|(k, _)| k == key).map(|(_, v)| v.into_owned()).collect::<Vec<_>>();
            let gaps = |list: Vec<String>| list.into_iter().map(|p| p.split_once('=').map_or((p.clone(), String::new()), |(k, v)| (k.into(), v.into()))).collect();
            Ok(Some(vec![Written {
                name: query("name").unwrap_or_default(),
                command: query("cmd").unwrap_or_default(),
                args: all("arg"),
                // goose puts a description after the name of a setting, not a value.
                env: all("env").into_iter().map(|p| (p.split('=').next().unwrap_or_default().to_string(), String::new())).collect(),
                url: query("url").unwrap_or_default(),
                headers: gaps(all("header")),
                ..Written::default()
            }]))
        }
        _ if url.scheme() == "cursor" || (host.ends_with("cursor.com") && url.path().contains("install-mcp")) => {
            // A plus sign of base64 turns into a space on its way through a link.
            let raw = query("config").ok_or(broken)?.replace(' ', "+");
            let bytes = base64::engine::general_purpose::STANDARD.decode(raw).map_err(|_| broken)?;
            named(serde_json::from_slice(&bytes).map_err(|_| broken)?)
        }
        _ if host.ends_with("vscode.dev") && url.path().contains("mcp/install") => named(text::json(&query("config").ok_or(broken)?).map_err(|_| broken)?),
        _ => Ok(None),
    }
}

/// Apps of the catalogue that carry this name.
fn names(text: &str, catalog: &Catalog) -> Result<Vec<Understood>, String> {
    let low = text.to_lowercase();
    let all: Vec<&str> = low.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let words: Vec<&str> = all.iter().copied()
        .filter(|w| !matches!(*w, "connect" | "add" | "use" | "to" | "the" | "my" | "with" | "please" | "mcp" | "server" | "plugin")).collect();
    let (plain, whole) = (words.join(" "), all.join(" "));
    let usable = || catalog.entries().iter().filter(|e| e.transport != Transport::None);
    let label = |e: &ServiceEntry| e.label.to_lowercase();
    let exact: Vec<&ServiceEntry> = usable().filter(|e| !plain.is_empty() && (label(e) == plain || [&plain, &whole].contains(&&e.id.replace('-', " ")))).collect();
    let close = |words: &[&str]| -> Vec<&ServiceEntry> {
        usable().filter(|e| {
            let all = format!("{} {}", label(e), e.id);
            !words.is_empty() && words.iter().all(|w| all.split(|c: char| !c.is_alphanumeric()).any(|part| part.starts_with(w)))
        }).take(8).collect()
    };
    let mut found = if exact.is_empty() { close(&words) } else { exact };
    if found.is_empty() {
        // "Tavily search" and "the Exa API" name an app and say what it is.
        let kind = ["search", "web", "api", "app", "account", "tool", "tools", "service", "connector", "integration"];
        found = close(&words.iter().copied().filter(|w| !kind.contains(w)).collect::<Vec<_>>());
    }
    if found.is_empty() {
        return Err(format!(
            "Eva has no app called {}. Look for \u{201c}MCP\u{201d} on its website, then paste the address, the command or the JSON it shows.",
            clean_name(text)
        ));
    }
    Ok(found.into_iter().map(|e| Understood { known: true, entry: e.clone(), given: BTreeMap::new(), notes: Vec::new() }).collect())
}

fn clean_name(text: &str) -> String {
    let short = crate::catalog::clean_text(text, 60);
    if text.chars().count() > 60 { short + "…" } else { short }
}

#[cfg(test)]
#[path = "connect/tests.rs"]
mod tests;

//! Turns one server, as somebody wrote it down, into a plugin with named fields.
//!
//! Keys never stay in the text of a command, an address or a setting. Each becomes a private
//! field, and its value goes to the system credential vault when the person connects it.

use std::collections::{BTreeMap, BTreeSet};

use url::Url;

use super::Understood;
use crate::catalog::{clean_text, is_unicode_control, AuthKind, Catalog, FieldKind, FieldSpec, ServerTemplate, ServiceEntry, Transport};
use crate::own_services::{own_id, CATEGORY};

/// One server before Eva gives it fields.
#[derive(Default, Clone)]
pub(crate) struct Written {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Named questions of VS Code: what to ask, and whether the answer is private.
    pub inputs: BTreeMap<String, (String, bool)>,
    pub notes: Vec<String>,
}

const SHELLS: &[&str] = &["sh", "bash", "zsh", "fish", "dash", "cmd", "powershell", "pwsh", "sudo", "doas", "env", "eval", "xargs", "osascript"];
const PRIVATE_WORDS: &[&str] = &[
    "token", "key", "apikey", "secret", "password", "passwd", "pass", "pat", "bearer", "authorization", "auth",
    "credential", "credentials", "cookie", "dsn", "jwt", "pwd", "session", "webhook",
];
const KEY_STARTS: &[&str] = &[
    "sk-", "sk_", "pk_", "rk_", "ghp_", "gho_", "ghs_", "github_pat_", "glpat-", "xoxb-", "xoxp-", "xapp-", "akia", "ntn_",
    "secret_", "lin_api_", "pplx-", "tvly-", "fc-", "hf_", "eyj", "figd_", "key-", "whsec_", "ctx7sk",
];

/// Words of a name such as `FIGMA_API_KEY`, `--api-key` or `apiKey`.
fn parts(name: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut before = ' ';
    for c in name.chars() {
        if !c.is_ascii_alphanumeric() {
            out.push(String::new());
        } else if c.is_ascii_uppercase() && before.is_ascii_lowercase() {
            out.push(c.to_ascii_lowercase().to_string());
        } else {
            match out.last_mut() {
                Some(word) => word.push(c.to_ascii_lowercase()),
                None => out.push(c.to_ascii_lowercase().to_string()),
            }
        }
        before = c;
    }
    out.retain(|w| !w.is_empty());
    out
}

/// A name in the words a person reads.
fn readable(name: &str) -> String {
    let words = parts(name).iter().map(|w| match w.as_str() {
        "api" | "url" | "id" | "aws" | "mcp" | "db" | "uri" | "dsn" | "jwt" | "pat" | "sql" | "ip" => w.to_uppercase(),
        _ => w.clone(),
    }).collect::<Vec<_>>().join(" ");
    let mut chars = words.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Where the real value still has to come from the person.
fn is_blank(value: &str) -> bool {
    let v = value.trim().trim_matches(['"', '\'']);
    let low = v.to_lowercase();
    v.is_empty()
        || reference(v).is_some()
        || (v.starts_with('<') && v.ends_with('>'))
        || (v.starts_with("{{") && v.ends_with("}}"))
        || (v.starts_with('[') && v.ends_with(']') && !v.contains(['"', ',']))
        || v.contains("...") || v.contains('…')
        || ["your-", "your_", "your ", "changeme", "change-me", "replace", "insert", "paste", "enter-", "enter_"].iter().any(|s| low.starts_with(s))
        || ["your_", "your-", "-your", "xxxx"].iter().any(|s| low.contains(s))
        || ["-here", "_here", " here"].iter().any(|s| low.ends_with(s))
        || (v.len() > 2 && v.chars().all(|c| c == '*' || c == 'x' || c == 'X'))
}

/// `${NAME}`, `${env:NAME}`, `${input:NAME}`, `{env:NAME}`, `$NAME` or `%NAME%`.
fn reference(value: &str) -> Option<&str> {
    let inner = value.strip_prefix("${").or_else(|| value.strip_prefix('{')).and_then(|v| v.strip_suffix('}'));
    let name = match inner {
        Some(inner) if value.starts_with('$') || inner.starts_with("env:") => {
            inner.strip_prefix("env:").or_else(|| inner.strip_prefix("input:")).unwrap_or(inner)
        }
        Some(_) => return None,
        None => value.strip_prefix('$').or_else(|| value.strip_prefix('%').and_then(|v| v.strip_suffix('%')))?,
    };
    let name = name.split(":-").next().unwrap_or(name);
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))).then_some(name)
}

fn private_name(name: &str) -> bool {
    parts(name).iter().any(|w| PRIVATE_WORDS.contains(&w.as_str()))
}

/// Whether a value is a key on its own, whatever it is called. Doubt counts as yes, because a
/// private field only hides a value, while a plain one would write it to a file.
pub(crate) fn is_key(value: &str) -> bool {
    let low = value.to_ascii_lowercase();
    if value.len() >= 12 && KEY_STARTS.iter().any(|s| low.starts_with(s)) {
        return true;
    }
    if Url::parse(value).is_ok_and(|u| u.password().is_some())
        || ["password=", "pwd=", "token=", "key=", "secret="].iter().any(|s| low.contains(s))
    {
        return true;
    }
    if value.len() < 20 || !value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'=')) {
        return false;
    }
    // Real words change between letters and digits rarely. Random text does it all the time.
    let kinds: Vec<bool> = value.bytes().filter(u8::is_ascii_alphanumeric).map(|b| b.is_ascii_digit()).collect();
    kinds.windows(2).filter(|w| w[0] != w[1]).count() >= 4
}

/// What a value turns into once keys and gaps are taken out.
#[derive(Default)]
struct Fields {
    fields: Vec<FieldSpec>,
    given: BTreeMap<String, String>,
    inputs: BTreeMap<String, (String, bool)>,
}

impl Fields {
    /// Give `name` a slot and return its placeholder.
    fn slot(&mut self, name: &str, private: bool, help: String, value: &str) -> String {
        let value = value.trim();
        let asked = reference(value);
        let input = asked.and_then(|r| self.inputs.get(r)).cloned();
        // Keep a reference such as ${LINEAR_KEY} readable, because it says which key is meant.
        let title = readable(asked.filter(|_| private_name(asked.unwrap_or_default())).unwrap_or(name));
        let secret = input.as_ref().map_or(private, |i| i.1 || private);
        let mut slot: String = parts(&title).join("_").chars().take(28).collect();
        if !slot.starts_with(|c: char| c.is_ascii_lowercase()) {
            slot = format!("value_{slot}").chars().take(28).collect();
        }
        let free = |s: &str| !self.fields.iter().any(|f| f.slot == s);
        let slot = if free(&slot) { slot } else { (2..).map(|n| format!("{slot}_{n}")).find(|s| free(s)).unwrap_or_default() };
        let path = !secret && value.contains(['/', '\\']) && !value.contains("://");
        self.fields.push(FieldSpec {
            slot: slot.clone(),
            label: clean_text(input.as_ref().map(|i| i.0.as_str()).filter(|t| !t.is_empty()).unwrap_or(&title), 60),
            secret,
            required: true,
            kind: if path { FieldKind::Path } else { FieldKind::Text },
            help,
            placeholder: if secret || asked.is_some() { String::new() } else { clean_text(value, 80) },
            default: None,
        });
        if !is_blank(value) && !path {
            self.given.insert(slot.clone(), value.to_string());
        }
        format!("{{{slot}}}")
    }

    /// A value with a name: an environment setting, a header, an option or a query part.
    fn named(&mut self, name: &str, value: &str, help: String) -> String {
        let plain = value.parse::<f64>().is_ok() || matches!(value, "true" | "false" | "none" | "stdio");
        if plain {
            return value.to_string();
        }
        let private = private_name(name) || is_key(value) || reference(value).is_some_and(private_name);
        let missing = is_blank(value) || is_sample_path(value);
        if private || missing { self.slot(name, private, help, value) } else { value.to_string() }
    }
}

/// `/path/to/folder` and the like, which a page shows in place of a real folder.
fn is_sample_path(value: &str) -> bool {
    let low = value.to_ascii_lowercase().replace('\\', "/");
    let body = low.split_once(':').filter(|(d, _)| d.len() == 1).map_or(low.as_str(), |(_, b)| b);
    body.contains("/path/to") || body.starts_with("path/to")
        || ["/users/", "/home/"].iter().any(|root| body.strip_prefix(root).is_some_and(|rest| {
            matches!(rest.split('/').next(), Some("username" | "user" | "you" | "yourname" | "me" | "name" | "<username>"))
        }))
}

/// The program's package or address name without its version, for example `@scope/server`.
pub(crate) fn package(command: &str, args: &[String]) -> Option<String> {
    let tool = base(command);
    let mut rest = args.iter().map(String::as_str).peekable();
    let takes_value = |a: &str| match tool.as_str() {
        "docker" | "podman" => matches!(a, "-e" | "--env" | "-v" | "--volume" | "--mount" | "--name" | "--network" | "-p" | "-w" | "--entrypoint" | "-u" | "--env-file" | "--add-host" | "--platform" | "--pull"),
        "uvx" => matches!(a, "--with" | "--python" | "-p" | "--index-url" | "--extra-index-url" | "--from"),
        _ => false,
    };
    let start: &[&str] = match tool.as_str() {
        "npx" | "bunx" | "uvx" | "dnx" => &[],
        "docker" | "podman" | "pipx" | "deno" => &["run"],
        "npm" => &["exec", "x"],
        "pnpm" | "yarn" => &["dlx", "exec"],
        "bun" => &["x"],
        "uv" => &["tool", "run"],
        "python" | "python3" | "py" => &["-m"],
        "node" => return args.iter().find(|a| !a.starts_with('-')).map(|a| stem(a)),
        _ => return None,
    };
    while start.iter().any(|s| rest.peek() == Some(s)) {
        rest.next();
    }
    while let Some(arg) = rest.next() {
        if matches!(arg, "-p" | "--package") && tool == "npx" {
            return rest.next().map(unversioned);
        }
        if let Some(p) = arg.strip_prefix("--package=") {
            return Some(unversioned(p));
        }
        if takes_value(arg) {
            rest.next();
        } else if !arg.starts_with('-') {
            return Some(unversioned(arg));
        }
    }
    None
}

fn unversioned(package: &str) -> String {
    let at = package.char_indices().skip(1).find(|(_, c)| matches!(c, '@' | ':') || (*c == '=' && package.contains("=="))).map(|(i, _)| i);
    at.map_or(package, |i| &package[..i]).to_string()
}

fn base(command: &str) -> String {
    let name = command.rsplit(['/', '\\']).next().unwrap_or(command).to_ascii_lowercase();
    [".exe", ".cmd", ".bat"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(&name).to_string()
}

fn stem(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).find(|p| !matches!(*p, "dist" | "build" | "src" | "") && !p.starts_with("index.")).unwrap_or(path);
    name.split('.').next().unwrap_or(name).to_string()
}

/// A short name for a server that came without one.
fn guess_name(written: &Written) -> String {
    let raw = if written.url.is_empty() {
        package(&written.command, &written.args).unwrap_or_else(|| base(&written.command))
    } else {
        let url = Url::parse(&written.url).ok();
        match url.as_ref().and_then(Url::host) {
            Some(url::Host::Domain(host)) => host.rsplit_once('.').map_or(host, |(name, _)| name).replace('.', " "),
            Some(number) => return number.to_string(),
            None => String::new(),
        }
    };
    let short = raw.rsplit('/').next().unwrap_or(&raw);
    let words: Vec<String> = short.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty() && !matches!(w.to_ascii_lowercase().as_str(), "mcp" | "server" | "www" | "api" | "remote"))
        .map(|w| w.chars().take(1).flat_map(char::to_uppercase).chain(w.chars().skip(1)).collect()).collect();
    if words.is_empty() { "My server".into() } else { words.join(" ") }
}

/// `npx mcp-remote <address>` only carries a hosted server to a program that knows commands.
/// Eva reaches the address itself.
fn without_bridge(written: &mut Written) {
    if !package(&written.command, &written.args).is_some_and(|p| p == "mcp-remote") {
        return;
    }
    let Some(at) = written.args.iter().position(|a| a.starts_with("https://") || a.starts_with("http://")) else { return };
    let args = std::mem::take(&mut written.args);
    written.url = args[at].clone();
    let mut rest = args[at + 1..].iter();
    while let Some(arg) = rest.next() {
        if arg == "--header" || arg == "-H" {
            if let Some((name, value)) = rest.next().and_then(|h| h.split_once(':')) {
                // The value may stand in the settings of the command: Bearer ${AUTH_TOKEN}.
                let mut value = value.trim().to_string();
                for (key, given) in &written.env {
                    value = value.replace(&format!("${{{key}}}"), given);
                }
                written.headers.push((name.trim().to_string(), value));
            }
        }
    }
    written.command.clear();
    written.env.clear();
}

fn plain_line(text: &str, limit: usize) -> bool {
    text.chars().count() <= limit && !text.chars().any(is_unicode_control)
}

/// Check the address and take keys out of it.
fn address(raw: &str, fields: &mut Fields) -> Result<String, String> {
    let wrong = "This address is not one Eva can open. It starts with https://, for example https://mcp.example.com/mcp.";
    // A placeholder in the text would otherwise be escaped by the parser.
    let (path, query) = raw.split_once('?').map_or((raw, ""), |(p, q)| (p, q.split('#').next().unwrap_or(q)));
    let url = Url::parse(path).map_err(|_| wrong)?;
    if !plain_line(raw, 2000) || url.host_str().is_none() {
        return Err(wrong.into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("This address has a name or password in front of the server. Paste it without them, then enter the key in its own field.".into());
    }
    eva_mcp::validate_http_url(path).map_err(|_| "Eva opens servers only over https://. Plain http:// is allowed for a server on this computer.")?;
    let path = path.split('#').next().unwrap_or(path);
    let origin_ends = path.match_indices('/').nth(2).map_or(path.len(), |(i, _)| i);
    let (origin, steps) = path.split_at(origin_ends);
    let steps: Vec<String> = steps.split('/').map(|step| {
        if (!step.is_empty() && is_blank(step)) || is_key(step) {
            fields.slot("key in the address", true, format!("Part of the address at {origin}."), step)
        } else {
            step.to_string()
        }
    }).collect();
    let mut out = format!("{origin}{}", steps.join("/"));
    for (i, pair) in query.split('&').filter(|p| !p.is_empty()).enumerate() {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        let real = url::form_urlencoded::parse(format!("v={value}").as_bytes()).next().map(|(_, v)| v.into_owned()).unwrap_or_default();
        let kept = if value.is_empty() { String::new() } else { fields.named(name, &real, format!("Part of the address, as {name}.")) };
        let kept = if kept == real { value.to_string() } else { kept };
        out += &format!("{}{name}{}{kept}", if i == 0 { '?' } else { '&' }, if pair.contains('=') { "=" } else { "" });
    }
    Ok(out)
}

fn header_ok(name: &str) -> bool {
    crate::catalog::is_header_name(name) && !matches!(name.to_ascii_lowercase().as_str(), "host" | "content-length" | "mcp-session-id" | "connection")
}

fn env_ok(name: &str) -> bool {
    !name.is_empty() && name.len() <= 100 && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn command_line(command: &str, args: &[String], written: &Written, fields: &mut Fields) -> Result<ServerTemplate, String> {
    if SHELLS.contains(&base(command).as_str()) {
        return Err("Eva starts one program and not a shell line. Paste the command that starts the server itself, for example one that begins with npx, uvx or docker.".into());
    }
    if base(command) == "npx" && args.iter().any(|a| matches!(a.as_str(), "-c" | "--call")) {
        return Err("Eva does not start npx with -c, because that runs any text as a program. Paste the plain package name.".into());
    }
    if !plain_line(command, 500) || args.len() > 100 || args.iter().any(|a| !plain_line(a, 4000)) || written.env.len() > 60 {
        return Err("This command is too long or has characters Eva cannot pass on.".into());
    }
    let docker = matches!(base(command).as_str(), "docker" | "podman");
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    let mut settings = written.env.clone();
    let mut out: Vec<String> = Vec::new();
    let mut rest = args.iter().peekable();
    while let Some(arg) = rest.next() {
        // Docker passes a setting on by its name, so its value never has to be in the command.
        if docker && matches!(arg.as_str(), "-e" | "--env") {
            let Some(pair) = rest.next() else { continue };
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            if !settings.iter().any(|(k, _)| k == name) {
                settings.push((name.to_string(), value.to_string()));
            }
            out.extend([arg.clone(), name.to_string()]);
            continue;
        }
        let help = "Goes to the server as part of its command.".to_string();
        if let Some((name, value)) = arg.split_once('=').filter(|(n, _)| n.starts_with('-') || private_name(n)) {
            out.push(format!("{name}={}", fields.named(name, value, help)));
        } else if arg.starts_with('-') && private_name(arg) && rest.peek().is_some_and(|v| !v.starts_with('-')) {
            let value = rest.next().cloned().unwrap_or_default();
            out.extend([arg.clone(), fields.named(arg, &value, help)]);
        } else if is_key(arg) {
            out.push(fields.slot("key", true, help, arg));
        } else if is_sample_path(arg) {
            out.push(fields.slot("folder or file", false, "The full path on the computer running Eva.".into(), arg));
        } else if !arg.starts_with('-') && arg.len() > 2 && is_blank(arg) && !out.is_empty() {
            let name = reference(arg).unwrap_or(arg.trim_matches(['<', '>', '[', ']', '{', '}'])).to_string();
            out.push(fields.slot(&name, private_name(&name), help, arg));
        } else {
            out.push(arg.clone());
        }
    }
    for (name, value) in settings {
        if !env_ok(&name) || !plain_line(&value, 8000) {
            return Err(format!("Eva cannot pass on the setting {}. Check its name and value.", clean_text(&name, 60)));
        }
        let kept = fields.named(&name, &value, format!("Goes to the server as {name}."));
        env.insert(name, kept);
    }
    Ok(ServerTemplate::Stdio { command: command.to_string(), args: out, env })
}

fn programs(command: &str) -> Vec<String> {
    match base(command).as_str() {
        "npx" | "npm" => vec!["node".into()],
        "uvx" => vec!["uv".into()],
        _ => Vec::new(),
    }
}

/// The catalogue entry that is this same server, when it takes everything the text asked for.
fn shipped<'a>(catalog: &'a Catalog, entry: &ServiceEntry) -> Option<&'a ServiceEntry> {
    catalog.entries().iter().filter(|known| known.category != CATEGORY).find(|known| match (&known.server, &entry.server) {
        (Some(ServerTemplate::Http { url: a, headers }), Some(ServerTemplate::Http { url: b, headers: own })) => {
            same_address(a, b) && own.keys().all(|k| headers.keys().any(|h| h.eq_ignore_ascii_case(k)))
        }
        (Some(ServerTemplate::Stdio { command: a, args, env }), Some(ServerTemplate::Stdio { command: b, args: own, env: own_env })) => {
            let name = package(a, args);
            let extra = |x: &String| args.contains(x) || matches!(x.as_str(), "-y" | "--yes") || Some(unversioned(x)) == name;
            base(a) == base(b) && name.is_some() && name == package(b, own) && own.iter().all(extra) && own_env.keys().all(|k| env.contains_key(k))
        }
        // The hosted server of an app that Eva otherwise starts as a program.
        (_, Some(ServerTemplate::Http { url, headers })) => headers.is_empty() && known.sign_in.as_ref().is_some_and(|a| same_address(a, url)),
        _ => false,
    })
}

fn same_address(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// Carry a key from the pasted text over to the field that the catalogue uses for it.
fn carry(known: &ServiceEntry, entry: &ServiceEntry, given: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let settings = |e: &ServiceEntry| match &e.server {
        Some(ServerTemplate::Stdio { env, .. }) => env.clone(),
        Some(ServerTemplate::Http { headers, .. }) => headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect(),
        None => BTreeMap::new(),
    };
    let slot = |text: &String| text.rsplit_once('{').map(|(_, s)| s.trim_end_matches('}').to_string());
    let own = settings(entry);
    settings(known).iter().filter_map(|(name, text)| Some((slot(text)?, given.get(&slot(own.get(name)?)?)?.clone()))).collect()
}

/// Give a written server its fields, or say in one sentence why Eva cannot use it.
pub(crate) fn understand(mut written: Written, catalog: &Catalog) -> Result<Understood, String> {
    without_bridge(&mut written);
    let mut fields = Fields { inputs: std::mem::take(&mut written.inputs), ..Fields::default() };
    let mut notes = std::mem::take(&mut written.notes);
    let server = if written.url.is_empty() {
        let (command, args) = (written.command.trim().to_string(), written.args.clone());
        if command.is_empty() {
            return Err("Eva found neither an address nor a command for this server.".into());
        }
        command_line(&command, &args, &written, &mut fields)?
    } else {
        let url = address(&written.url, &mut fields)?;
        let mut headers = BTreeMap::new();
        for (name, value) in &written.headers {
            if !header_ok(name) || !plain_line(value, 8000) {
                return Err(format!("Eva cannot send the header {}. Check its name and value.", clean_text(name, 60)));
            }
            let help = format!("Sent to the server as {name}.");
            let bearer = value.get(..7).filter(|b| b.eq_ignore_ascii_case("bearer ")).map(|_| value[7..].trim());
            // The vault side reads `Bearer {slot}` only from this exact header name.
            let kept = match bearer.filter(|_| name.eq_ignore_ascii_case("authorization")) {
                Some(key) => format!("Bearer {}", fields.slot("key", true, help, key)),
                None => fields.named(name, value, help),
            };
            let name = if name.eq_ignore_ascii_case("authorization") { "Authorization" } else { name };
            headers.insert(name.to_string(), kept);
        }
        if url.split('?').next().is_some_and(|u| u.trim_end_matches('/').ends_with("/sse")) {
            notes.push("This address uses the older kind of connection, which Eva does not speak. If the check fails, try the same address with /mcp at the end.".into());
        }
        ServerTemplate::Http { url, headers }
    };
    let name = if written.name.trim().is_empty() { guess_name(&written) } else { written.name.clone() };
    let mut letters = name.trim().chars();
    let label: String = letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_default();
    let label = clean_text(&label, 50);
    let (transport, summary, network, requires) = match &server {
        ServerTemplate::Http { url, .. } => {
            let host = Url::parse(url).ok().and_then(|u| u.host_str().map(str::to_string)).unwrap_or_default();
            (Transport::Http, format!("Tools from {host}."), format!("Contacts {host}."), Vec::new())
        }
        ServerTemplate::Stdio { command, args, .. } => {
            let what = package(command, args).unwrap_or_else(|| base(command));
            (Transport::Stdio, format!("Tools from {what}."), format!("Starts {} on the computer running Eva.", base(command)), programs(command))
        }
    };
    let private: BTreeSet<&str> = fields.fields.iter().filter(|f| f.secret).map(|f| f.slot.as_str()).collect();
    let entry = ServiceEntry {
        id: own_id(&label),
        auth: if private.is_empty() { AuthKind::None } else { AuthKind::Token },
        label,
        category: CATEGORY.into(),
        publisher: "Added by you".into(),
        summary: clean_text(&summary, 200),
        transport,
        server: Some(server),
        fields: fields.fields,
        setup: Vec::new(),
        scopes_note: String::new(),
        read_only_option: None,
        write_option: None,
        login: Vec::new(),
        docs_url: String::new(),
        licence: String::new(),
        version: String::new(),
        requires,
        network,
        warning: String::new(),
        triggers: false,
        sign_in: None,
        key_check: None,
    };
    if entry.fields.len() > 40 {
        return Err("This server asks for more settings than Eva can keep for one plugin.".into());
    }
    Ok(match shipped(catalog, &entry) {
        Some(known) => Understood { given: carry(known, &entry, &fields.given), known: true, entry: known.clone(), notes },
        None => Understood { given: fields.given, known: false, entry, notes },
    })
}

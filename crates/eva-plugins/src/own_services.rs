//! Tool servers the person added, kept beside the shipped catalogue.
//!
//! Each is one more catalogue entry in `plugin-services.json`, so accounts, keys, sharing, tests
//! and removal work the same for it as for a shipped plugin. The file never holds a key: a place
//! that needs one has the name of a field in curly brackets.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::catalog::{is_header_name, is_service_id, is_slot, ServerTemplate, ServiceEntry, Transport};
use crate::Error;

/// File in the data folder that holds the servers a person added.
pub const OWN_SERVICES_FILE: &str = "plugin-services.json";
/// Catalogue category of these servers.
pub const CATEGORY: &str = "own";
const PREFIX: &str = "own-";
const MAX_SERVICES: usize = 200;
const MAX_FILE: u64 = 2 << 20;
const DAMAGED: &str = "The list of servers you added (plugin-services.json in the data folder) cannot be read. Move that file aside, then add your servers again.";

#[derive(Serialize, Deserialize)]
struct Saved {
    version: u32,
    services: Vec<ServiceEntry>,
}

/// Whether the person added this service. Shipped ids never start this way.
pub fn is_own_service(id: &str) -> bool {
    id.starts_with(PREFIX)
}

pub(crate) fn own_id(label: &str) -> String {
    let mut slug = String::new();
    for c in label.to_ascii_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let short: String = slug.chars().take(32 - PREFIX.len()).collect();
    let short = short.trim_matches('-');
    format!("{PREFIX}{}", if short.is_empty() { "server" } else { short })
}

/// Put the values of fields where a text names them. Any other bracket stays as it is.
pub(crate) fn fill<'a>(text: &str, mut value: impl FnMut(&str) -> Option<std::borrow::Cow<'a, str>>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let slot = rest.find('}').map(|end| &rest[1..end]).filter(|s| is_slot(s));
        match slot.and_then(|s| Some((s.len(), value(s)?))) {
            Some((len, found)) => {
                out.push_str(&found);
                rest = &rest[len + 2..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// Whether a key stands inside the command or the address, where another program would write it down.
pub(crate) fn key_in_text(entry: &ServiceEntry) -> bool {
    if !is_own_service(&entry.id) {
        return false;
    }
    let text = match &entry.server {
        Some(ServerTemplate::Stdio { args, .. }) => args.join(" "),
        Some(ServerTemplate::Http { url, .. }) => url.clone(),
        None => String::new(),
    };
    entry.fields.iter().any(|f| f.secret && text.contains(&format!("{{{}}}", f.slot)))
}

/// Check an entry before it is saved, and again whenever it is read back.
fn usable(entry: &ServiceEntry) -> bool {
    let short = |text: &str, limit: usize| text.chars().count() <= limit;
    let slots: BTreeSet<&str> = entry.fields.iter().map(|f| f.slot.as_str()).collect();
    is_service_id(&entry.id)
        && is_own_service(&entry.id)
        && entry.category == CATEGORY
        && !entry.label.trim().is_empty()
        && short(&entry.label, 60)
        && entry.fields.len() == slots.len()
        && slots.iter().all(|s| is_slot(s))
        && match &entry.server {
            Some(ServerTemplate::Http { url, headers }) => {
                entry.transport == Transport::Http && eva_mcp::validate_http_url(url).is_ok() && headers.keys().all(|h| is_header_name(h))
            }
            Some(ServerTemplate::Stdio { command, args, .. }) => {
                entry.transport == Transport::Stdio && !command.trim().is_empty() && args.len() <= 100
            }
            None => false,
        }
}

/// The saved servers. A damaged file gives none, and no account is touched because of it.
pub(crate) fn load(dir: &Path) -> Vec<ServiceEntry> {
    read(dir).unwrap_or_default()
}

fn read(dir: &Path) -> Result<Vec<ServiceEntry>, Error> {
    use std::io::Read;
    let damaged = || Error::validation(DAMAGED);
    let file = match std::fs::File::open(dir.join(OWN_SERVICES_FILE)) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(damaged()),
    };
    let mut text = String::new();
    file.take(MAX_FILE).read_to_string(&mut text).map_err(|_| damaged())?;
    let saved: Saved = serde_json::from_str(&text).map_err(|_| damaged())?;
    if saved.version != 1 {
        return Err(damaged());
    }
    Ok(saved.services.into_iter().filter(usable).collect())
}

fn write(dir: &Path, services: Vec<ServiceEntry>) -> Result<(), Error> {
    let failed = |_| Error::validation("Eva could not save this server in its data folder. Check that the disk has room.");
    let text = serde_json::to_string_pretty(&Saved { version: 1, services }).map_err(|_| Error::validation(DAMAGED))?;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(failed)?;
    file.write_all(text.as_bytes()).and_then(|()| file.as_file().sync_all()).map_err(failed)?;
    file.persist(dir.join(OWN_SERVICES_FILE)).map_err(|e| failed(e.error))?;
    Ok(())
}

/// Save a server and return the id it got. The caller holds the lock of the plugin store.
///
/// The same server under the same name keeps its id, so a second try does not leave a copy.
pub(crate) fn add(dir: &Path, mut entry: ServiceEntry) -> Result<ServiceEntry, Error> {
    let mut services = read(dir)?;
    if let Some(same) = services.iter().find(|s| s.label == entry.label && s.server == entry.server && s.fields == entry.fields) {
        return Ok(same.clone());
    }
    if services.len() >= MAX_SERVICES {
        return Err(Error::validation(format!("Eva keeps at most {MAX_SERVICES} added servers. Remove one first.")));
    }
    let base = own_id(&entry.label);
    let free = |id: &str| !services.iter().any(|s| s.id == id);
    entry.id = if free(&base) {
        base
    } else {
        (2..).map(|n| {
            let end = format!("-{n}");
            format!("{}{end}", base[..base.len().min(32 - end.len())].trim_end_matches('-'))
        }).find(|id| free(id)).unwrap_or(base)
    };
    if !usable(&entry) {
        return Err(Error::validation("Eva cannot save this server. Check its name, its command and its address."));
    }
    services.push(entry.clone());
    write(dir, services)?;
    Ok(entry)
}

/// Forget a server once no account uses it. The caller holds the lock of the plugin store.
pub(crate) fn remove(dir: &Path, id: &str) -> Result<(), Error> {
    let mut services = read(dir)?;
    let before = services.len();
    services.retain(|s| s.id != id);
    if services.len() == before { Ok(()) } else { write(dir, services) }
}

/// Name the tools in the one line a model reads before it loads a plugin.
pub(crate) fn describe(dir: &Path, entry: &ServiceEntry, tools: &[String]) -> Result<(), Error> {
    let start = entry.summary.split(" It has ").next().unwrap_or_default();
    let names: Vec<&str> = tools.iter().map(String::as_str)
        .filter(|t| t.len() <= 48 && t.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))).take(8).collect();
    let more = if tools.len() > names.len() { " and more" } else { "" };
    let summary = if names.is_empty() { start.to_string() } else { format!("{start} It has {}{more}.", names.join(", ")) };
    let mut services = read(dir)?;
    match services.iter_mut().find(|s| s.id == entry.id && s.summary != summary) {
        Some(saved) => saved.summary = summary,
        None => return Ok(()),
    }
    write(dir, services)
}

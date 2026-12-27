//! Finds programs a folder brings that run by themselves when a coding agent works there,
//! describes them in plain words, and remembers whether the person trusts them.
#![forbid(unsafe_code)]

mod ask;
mod git;
mod held;
mod scan;

pub use ask::{question, since, Question, LATER, NO, QUESTION, YES};
pub use held::{git_starts, git_without, held, leave_out, left_out, omp_beside, omp_refuses, starts_in};

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const STORE: &str = "trusted-folders.json";
static SEQ: AtomicU64 = AtomicU64::new(0);

/// Who would run a brought program. `Agent` is every other coding agent that Eva starts: she counts
/// all that a folder brings for any of them, because they also read the files of each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tool { Claude, Codex, Omp, Eva, Gemini, Git, Agent }
/// One thing in a folder that runs by itself.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Brought { pub tool: Tool, pub file: String, pub what: String }
/// Everything runnable found in a folder and its Git-repository parents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub items: Vec<Brought>,
    pub checksum: String,
    /// A short digest of every file that counts, to say later which one changed.
    pub(crate) files: BTreeMap<String, String>,
}
/// Trust state of a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing { Nothing, Trusted, Without, New(Found) }

impl Found {
    pub fn is_empty(&self) -> bool { self.items.is_empty() }
    pub fn of(&self, tool: Tool) -> Vec<&Brought> { self.items.iter().filter(|i| i.tool == tool).collect() }
    /// `"1 hook (npm run lint), 1 MCP server (node tools/db.js)"`, at most 5 named, then `"and N more"`.
    pub fn words(&self) -> String { words(&self.items.iter().collect::<Vec<_>>()) }
}

pub(crate) fn words(items: &[&Brought]) -> String {
    let (mut order, mut groups) = (Vec::new(), BTreeMap::<&str, Vec<String>>::new());
    for item in items.iter().take(5) {
        let (sg, pl, detail) = classify(item);
        if !groups.contains_key(sg) { order.push((sg, pl)); }
        groups.entry(sg).or_default().push(detail);
    }
    let mut parts: Vec<String> = order.into_iter().map(|(sg, pl)| {
        let l = &groups[sg];
        format!("{} {} ({})", l.len(), if l.len() == 1 { sg } else { pl }, l.join(", "))
    }).collect();
    if items.len() > 5 { parts.push(format!("and {} more", items.len() - 5)); }
    parts.join(", ")
}

pub fn look(folder: &Path) -> Found { look_in(folder, home_dir().as_deref()) }
#[doc(hidden)]
pub fn look_with_home(folder: &Path, home: Option<&Path>) -> Found { look_in(folder, home) }
pub fn standing(data: &Path, folder: &Path) -> Standing { standing_with_home(data, folder, home_dir().as_deref()) }
#[doc(hidden)]
pub fn standing_with_home(data: &Path, folder: &Path, home: Option<&Path>) -> Standing {
    let found = look_in(folder, home);
    if found.is_empty() { return Standing::Nothing; }
    match record(&load_store(data), folder, &found.checksum) {
        Some(e) if e.checksum == found.checksum => if e.trusted { Standing::Trusted } else { Standing::Without },
        _ => Standing::New(found),
    }
}
/// The answer that somebody gave for exactly this, without another look at the folder.
pub fn answered(data: &Path, folder: &Path, checksum: &str) -> Option<bool> {
    record(&load_store(data), folder, checksum).filter(|e| e.checksum == checksum).map(|e| e.trusted)
}
/// The answer that counts for a folder. A work copy without its own has that of its project, or the
/// one for the copies of it that Eva makes.
fn record<'a>(store: &'a BTreeMap<String, Record>, folder: &Path, checksum: &str) -> Option<&'a Record> {
    let saved = |folder: &Path| store.get(canonical(folder).to_string_lossy().as_ref());
    if let Some(own) = saved(folder) { return Some(own); }
    let main = git::main_folder(folder)?;
    let copies = store.get(&copies_of(&main));
    copies.filter(|e| e.checksum == checksum).or_else(|| saved(&main)).or(copies)
}
/// Eva makes a new work copy for a session and removes it later, so an answer is kept for all of
/// them. A copy can differ from its project, for example without a file that Git does not know.
fn copies_of(main: &Path) -> String { canonical(main).join(COPIES).to_string_lossy().into_owned() }
/// The name under which the answer for the copies of a project is kept, in the project's folder.
pub const COPIES: &str = ".git/worktrees";
pub(crate) fn is_inside(data: &Path, folder: &Path) -> bool { canonical(folder).starts_with(canonical(data)) }
pub fn remember(data: &Path, folder: &Path, checksum: &str, trusted: bool) -> Result<(), String> {
    remember_with_home(data, folder, checksum, trusted, home_dir().as_deref())
}
#[doc(hidden)]
pub fn remember_with_home(data: &Path, folder: &Path, checksum: &str, trusted: bool, home: Option<&Path>) -> Result<(), String> {
    let canon = canonical(folder);
    if canon.parent().is_none() { return Err("Cannot remember trust for the root of a disk.".into()); }
    let home = home.map(canonical);
    if home.as_deref().is_some_and(|h| h.starts_with(&canon)) {
        return Err("Cannot remember trust for the home folder or a folder above it.".into());
    }
    let found = look_in(&canon, home.as_deref());
    if found.checksum != checksum {
        return Err("The folder changed meanwhile. Look at it again.".into());
    }
    let _alone = alone(data)?;
    let mut store = store_to_change(data)?;
    let when = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
    // A project that brings nothing has no answer of its own, or it would count for what comes later.
    let same = |main: &Path| Some(look_in(main, home.as_deref())).is_some_and(|there| !there.is_empty() && there.checksum == checksum);
    let name = match git::main_folder(&canon).filter(|_| is_inside(data, &canon)) {
        Some(main) if same(&main) => canonical(&main).to_string_lossy().into_owned(),
        Some(main) => copies_of(&main),
        None => canon.to_string_lossy().into_owned(),
    };
    // A new answer for the project also ends the one for its copies.
    store.remove(&Path::new(&name).join(COPIES).to_string_lossy().into_owned());
    let brings = found.items.iter().map(|item| (ask::digest(item), ask::kind(item))).collect();
    store.insert(name, Record { checksum: checksum.into(), trusted, when, brings, files: found.files });
    save_store(data, &store)
}
pub fn forget(data: &Path, folder: &Path) -> Result<bool, String> {
    if !data.join(STORE).exists() { return Ok(false); }
    let _alone = alone(data)?;
    let mut store = store_to_change(data)?;
    let own = store.remove(canonical(folder).to_string_lossy().as_ref()).is_some();
    let copies = store.remove(&copies_of(folder)).is_some();
    if !own && !copies { return Ok(false); }
    save_store(data, &store).map(|()| true)
}
pub fn all(data: &Path) -> Vec<(PathBuf, bool, String)> {
    load_store(data).into_iter().map(|(k, v)| (PathBuf::from(k), v.trusted, v.when)).collect()
}

fn look_in(folder: &Path, home: Option<&Path>) -> Found {
    let (root, home) = (canonical(folder), home.map(canonical));
    if !root.is_dir() || home.as_deref().is_some_and(|h| h.starts_with(&root)) {
        return Found { items: Vec::new(), checksum: hash_entries(&BTreeMap::new()), files: BTreeMap::new() };
    }
    let (mut chain, mut git_idx) = (Vec::new(), None);
    for (i, dir) in root.ancestors().enumerate() {
        if home.as_deref().is_some_and(|h| h.starts_with(dir)) { break; }
        chain.push(dir.to_path_buf());
        if git_idx.is_none() && dir.join(".git").symlink_metadata().is_ok() { git_idx = Some(i); }
    }
    let own = git_idx.map_or(1, |i| i + 1).min(chain.len());
    let boundary = chain[..own].last().map_or(root.as_path(), PathBuf::as_path);
    let (mut items, mut raw) = (Vec::new(), BTreeMap::new());
    for (depth, dir) in chain.iter().enumerate() {
        let (above, pfx) = (depth >= own, "../".repeat(depth));
        scan::scan_scope(if above { dir } else { boundary }, &root, dir, &pfx, above, &mut items, &mut raw);
    }
    items.sort();
    let files = raw.iter().filter(|((_, name), _)| !name.starts_with('?')).map(|((_, name), bytes)| (name.clone(), short(bytes))).collect();
    Found { checksum: hash_entries(&raw), items, files }
}

pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).filter(|v| !v.is_empty()).map(PathBuf::from)
}

pub(crate) fn canonical(path: &Path) -> PathBuf {
    let p = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let Some(r) = p.to_string_lossy().strip_prefix(r"\\?\").map(String::from) else { return p };
    PathBuf::from(r.strip_prefix(r"UNC\").or_else(|| r.strip_prefix(r"unc\")).map_or(r.clone(), |u| format!(r"\\{u}")))
}

fn hash_entries(raw: &BTreeMap<(Tool, String), Vec<u8>>) -> String {
    let mut h = Sha256::new();
    for ((tool, file), bytes) in raw {
        for part in [&[*tool as u8, 0][..], file.as_bytes(), &[0], &(bytes.len() as u64).to_le_bytes(), bytes, &[0]] {
            h.update(part);
        }
    }
    hex(&h.finalize())
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::with_capacity(64), |mut s, b| { let _ = write!(&mut s, "{b:02x}"); s })
}
pub(crate) fn short(bytes: &[u8]) -> String { hex(&Sha256::digest(bytes)[..8]) }

pub(crate) fn classify(item: &Brought) -> (&'static str, &'static str, String) {
    const KINDS: &[(&str, &str, &str)] = &[
        ("hook ", "hook", "hooks"), ("hook:", "hook", "hooks"), ("MCP server ", "MCP server", "MCP servers"),
        ("extension:", "extension", "extensions"), ("tool:", "tool", "tools"), ("program:", "program", "programs"),
        ("git ", "Git setting", "Git settings"), ("runs command:", "command", "commands"),
        (scan::ALLOWS, "permission", "permissions"), ("rule:", "rule", "rules"), (scan::SETTINGS, "agent settings file", "agent settings files"),
        ("a link to somewhere else", "external link", "external links"), ("cannot be read", "unreadable file", "unreadable files"),
    ];
    for &(pfx, sg, pl) in KINDS {
        if item.what.starts_with(pfx) { return (sg, pl, item.what.split_once(": ").map_or(&item.file[..], |(_, d)| d).into()); }
    }
    ("setting", "settings", item.what.clone())
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Record {
    checksum: String,
    pub(crate) trusted: bool,
    when: String,
    /// What was there when the person answered: a digest of each thing, and what kind it is. An
    /// answer of an earlier Eva has neither this nor `files`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) brings: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) files: BTreeMap<String, String>,
}
fn load_store(data: &Path) -> BTreeMap<String, Record> {
    fs::read_to_string(data.join(STORE)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}
/// One answer at a time, also when two windows or two commands save one in the same moment. It holds
/// until the file is dropped.
fn alone(data: &Path) -> Result<fs::File, String> {
    if !data.is_dir() { fs::create_dir_all(data).map_err(|e| format!("Could not create {}: {e}.", data.display()))?; }
    let place = data.join(format!("{STORE}.lock"));
    let mut opts = OpenOptions::new();
    opts.write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let file = opts.open(&place).and_then(|file| file.lock().map(|()| file));
    file.map_err(|e| format!("Could not lock {}: {e}.", place.display()))
}
/// The saved answers, before one of them changes. Where they cannot be read now, nothing is written
/// over them.
fn store_to_change(data: &Path) -> Result<BTreeMap<String, Record>, String> {
    match fs::read(data.join(STORE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Could not read {STORE}: {e}.")),
        _ => Ok(load_store(data)),
    }
}
fn save_store(data: &Path, store: &BTreeMap<String, Record>) -> Result<(), String> {
    let body = serde_json::to_string_pretty(store).map_err(|e| format!("Could not encode trusted folders: {e}."))?;
    let tmp = data.join(format!("{STORE}.tmp-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    if let Err(e) = opts.open(&tmp).and_then(|mut f| f.write_all(format!("{body}\n").as_bytes())) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Could not write {}: {e}.", tmp.display()));
    }
    #[cfg(unix)]
    let _ = fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(0o600));
    fs::rename(&tmp, data.join(STORE)).map_err(|e| { let _ = fs::remove_file(&tmp); format!("Could not save {STORE}: {e}.") })
}

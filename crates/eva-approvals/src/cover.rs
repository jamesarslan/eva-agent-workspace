//! "Allow this kind for the session" answers later questions about the same tool. This is the list
//! of what it leaves to the person, for Chat, Work and `eva chat`.
use crate::readable::{bare_name, in_words, is_windows_shell, shell_line, visible_name};
use crate::{command_line, reason, Finding, Kind, Step};
use serde_json::Value;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Component, Path, PathBuf};

/// The reasons that keep a question open, next to every step that cannot be undone.
const ASKED: &[&str] = &[
    reason::UNREADABLE,
    reason::CUT_SHORT,
    reason::UNKNOWN_PROGRAM,
    reason::UNKNOWN_TOOL,
    reason::UNKNOWN_FILE,
    reason::SAFETY_CHECKS,
    reason::ADMIN,
    reason::SYSTEM,
    reason::PERMISSIONS_OUTSIDE,
    reason::GIT_SETTINGS,
    reason::SECRETS,
    reason::SECRETS_CHANGE,
    reason::DELETE_OUTSIDE,
    reason::AGENT_SETTINGS,
    reason::AGENT_SETTINGS_HOME,
    reason::RUNS_LATER,
    reason::AGENT_MEMORY,
    reason::EVA_SETTINGS,
    reason::GITHUB,
    reason::CODE_HOST,
    reason::INFRA,
    reason::REMOTE,
    reason::WINDOWS_SHELL,
    reason::PRINTS_KEY,
    reason::SECRET_VALUE,
    reason::EVA_PORT,
    reason::EVA_BY_CODE,
    reason::STEERS_APPS,
    reason::SHARES_COMPUTER,
    reason::DATABASE_CHANGE,
    reason::CLEARS_FILE,
    reason::HELPERS,
    reason::PLUGIN_ACTS,
    reason::PLUGIN_DELETES,
    reason::PLUGIN_RUNS,
    reason::PAGE_ACTS,
    reason::PAGE_UNCLEAR,
    reason::CHECK_ADDRESS,
    reason::PERSON_HERE,
    reason::EVERY_TIME,
];

/// Why this step stays with the person although its kind is allowed for the session.
pub fn asked_each_time(findings: &[Finding]) -> Option<&'static str> {
    findings.iter().filter(|f| f.irreversible || ASKED.contains(&f.reason)).map(|f| f.reason).min_by_key(|r| crate::mode::rank(r))
}

/// The command as the shell reader judges it: from the folder it starts in. A line for `cmd` or
/// PowerShell keeps its program, because bash reads the same signs in another way.
pub fn judged_line(arguments: &Value) -> String {
    let folder = arguments.get("cwd").and_then(Value::as_str).map(str::trim).filter(|cwd| !matches!(*cwd, "" | "."));
    // A space around the name of a program shows in the question. It must not hide the program here.
    let mut plain = arguments.clone();
    if let Some(program) = arguments.get("program").and_then(Value::as_str) {
        plain["program"] = program.trim().into();
    }
    let line = if windows_shell(&plain) { in_words(&plain) } else { command_line(&plain) };
    match folder {
        Some(folder) => format!("cd {} && {line}", command_line(&serde_json::json!({ "program": folder }))),
        None => line,
    }
}

fn windows_shell(arguments: &Value) -> bool {
    let program = arguments.get("program").and_then(Value::as_str).unwrap_or("").trim();
    is_windows_shell(&bare_name(program))
}

/// Beginnings of words in a plugin tool's name that say it acts on the world.
#[rustfmt::skip]
const ACTS: &[&str] = &[
    "pay", "purchas", "order", "buy", "checkout", "charg", "refund", "transfer", "withdraw", "donat", "subscri",
    "unsubscri", "send", "post", "publish", "reply", "comment", "tweet", "email", "password", "secret", "token", "credential", "permission", "grant", "revok", "invit",
    "shar", "deploy", "releas", "merg", "approv", "sign", "submit", "login",
];

/// The same for tools that delete.
const DELETES: &[&str] = &["delet", "remov", "drop", "destroy", "purg", "trash", "archiv", "wipe", "clear"];

fn name_has(tool: &str, starts: &[&str]) -> bool {
    let name = tool.rsplit("__").next().unwrap_or(tool);
    let mut spaced = String::new();
    for c in name.chars() {
        if c.is_uppercase() {
            spaced.push(' ');
        }
        spaced.push(c.to_ascii_lowercase());
    }
    spaced.split(|c: char| !c.is_alphanumeric()).any(|word| starts.iter().any(|start| word.starts_with(start)))
}

/// Whether a plugin tool's name says that it pays, sends, publishes or handles access.
pub fn plugin_tool_acts(tool: &str) -> bool {
    name_has(tool, ACTS)
}

/// Whether a plugin tool's name says that it deletes.
pub fn plugin_tool_deletes(tool: &str) -> bool {
    name_has(tool, DELETES)
}

type DirId = [u8; 16];

#[cfg(unix)]
mod unix_directory;

#[derive(Clone, Hash, PartialEq, Eq)]
enum Scope {
    /// Directory pinned by canonical path and filesystem identity so a later swap or link never matches.
    FolderWrite { path: PathBuf, id: DirId },
    App(&'static str),
    Web,
    /// Methods, connection revision and access are pinned by eva-plugins.
    PluginReads { key: String, label: String },
}

/// Permission for one chat to repeat a particular kind of step. Each new call is assessed
/// before it can match the grant.
#[derive(Clone, Hash, PartialEq, Eq)]
pub struct ScopedGrant(Scope);

impl std::fmt::Debug for ScopedGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ScopedGrant").field(&self.label()).finish()
    }
}

impl ScopedGrant {
    /// Return only the requested review tags whose folders are still pinned.
    /// A caller must never receive other folders' session keys or paths.
    #[cfg(unix)]
    pub fn live_folder_tags(wanted: &std::collections::BTreeSet<&str>) -> Vec<String> {
        use sha2::{Digest, Sha256};
        unix_directory::review(|key| {
            let tag = format!("{:x}", Sha256::digest(key.as_bytes()));
            wanted.contains(tag.as_str()).then_some(tag)
        })
    }

    /// A connected app can issue a scope only for a separately checked read.
    /// Recheck the settled findings too: the caller may have added a secret or refusal.
    pub fn plugin_reads(key: String, label: String, step: &Step) -> Option<Self> {
        let grant = Self(Scope::PluginReads { key, label });
        grant.covers_plugin_read(step).then_some(grant)
    }

    pub fn covers_plugin_read(&self, step: &Step) -> bool {
        matches!(&self.0, Scope::PluginReads { key, label } if !key.is_empty() && !label.is_empty())
            && step.kind == Kind::Plugin && !step.irreversible() && step.refused().is_none()
            && matches!(step.findings.as_slice(), [f] if matches!(f.reason, reason::PLUGIN_READS | reason::PLUGIN_NEW))
    }

    /// The two built-in web tools can share a read permission when the caller
    /// has checked the destination. An extra finding or plugin call never matches.
    pub fn web(tool: &str, step: &Step) -> Option<Self> {
        let reason = match tool {
            "search_web" => reason::SEARCH_WEB,
            "read_page" => reason::READ_WEB,
            _ => return None,
        };
        if step.kind == Kind::Web && !step.irreversible() && step.refused().is_none()
            && matches!(step.findings.as_slice(), [f] if f.reason == reason)
        {
            Some(Self(Scope::Web))
        } else {
            None
        }
    }

    pub fn label(&self) -> String {
        match &self.0 {
            Scope::FolderWrite { path, .. } => format!("file changes in {}", visible_name(&path.display().to_string())),
            Scope::App(app) => format!("opening {app}"),
            Scope::Web => "web searches and public pages".into(),
            Scope::PluginReads { label, .. } => label.clone(),
        }
    }

    /// Opaque key for local DB storage. Unix folder keys expire with their directory handles.
    /// Never display or export.
    pub fn session_key(&self) -> String {
        let mut key = String::from("scoped:v1:");
        let mut hex = |bytes: &[u8]| bytes.iter().for_each(|b| { let _ = write!(&mut key, "{b:02x}"); });
        match &self.0 {
            Scope::FolderWrite { path, id } => {
                hex(b"folder\0");
                hex(id);
                hex(path.to_str().unwrap_or("").as_bytes());
            }
            Scope::Web => hex(b"read_web"),
            Scope::PluginReads { key, .. } => {
                hex(b"plugin_reads\0");
                hex(key.as_bytes());
            }
            Scope::App(app) => {
                hex(b"app\0");
                hex(app.as_bytes());
            }
        }
        key
    }
}

const SAFE_LOCAL_APPS: &[&str] = &["Calculator", "Clock", "Dictionary", "Notes", "Preview", "QuickTime Player", "TextEdit"];

const SENSITIVE_DIRS: &[&str] = &[
    ".git", ".husky", ".omp", ".claude", ".codex", ".cursor", ".vscode", ".idea", ".gemini", ".opencode",
    ".pi", ".goose", ".aider", ".copilot", ".amp", ".cargo", ".ssh", ".gnupg", ".aws", ".azure", ".gcloud",
    ".kube", ".docker", ".terraform.d", ".direnv", ".config", "keyrings", "keychains",
    "launchagents", "launchdaemons", "autostart", "cron.d", "cron.daily", "cron.hourly", "cron.weekly", "cron.monthly", "crontabs",
];

const MAX_DIR_ENTRIES: usize = 10_000;

#[cfg(windows)]
fn pack_id(dev: u64, ino: u64) -> DirId {
    let mut id = [0u8; 16];
    id[..8].copy_from_slice(&dev.to_be_bytes());
    id[8..].copy_from_slice(&ino.to_be_bytes());
    id
}

fn dir_id(path: &Path, meta: &std::fs::Metadata) -> Option<DirId> {
    #[cfg(unix)]
    {
        unix_directory::pin(path, meta)
    }
    #[cfg(windows)]
    {
        let _ = meta;
        let id = crate::own::windows_file_identity(path)?;
        id.is_dir.then(|| pack_id(id.dev, id.ino))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta);
        None
    }
}

fn is_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        meta.file_type().is_symlink() || (std::os::windows::fs::MetadataExt::file_attributes(meta) & 0x0400) != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

/// Strip `\\?\` only from a canonical Windows verbatim disk path (`\\?\C:\...`).
fn strip_verbatim_disk(raw: &str, windows: bool) -> &str {
    if !windows {
        return raw;
    }
    raw.strip_prefix(r"\\?\")
        .filter(|rest| crate::own::has_drive(rest) && rest.as_bytes().get(2) == Some(&b'\\') && !rest.contains('/'))
        .unwrap_or(raw)
}

fn is_remote_or_device(text: &str) -> bool {
    let slash = text.replace('\\', "/");
    slash.starts_with("//") || slash.contains("://") || crate::own::is_disk(text) || (!cfg!(windows) && crate::own::has_drive(text))
}

fn bad_raw_path(raw: &str) -> bool {
    raw.is_empty() || visible_name(raw) != raw || is_remote_or_device(raw) || (!cfg!(windows) && raw.contains('\\'))
}

fn is_windows_special_name(part: &str) -> bool {
    let lower = part.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or("").trim_end();
    let short = stem.len() <= 8
        && stem.rsplit_once('~').is_some_and(|(name, num)| !name.is_empty() && !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()));
    let device = matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || stem
            .strip_prefix("com")
            .or_else(|| stem.strip_prefix("lpt"))
            .is_some_and(|n| matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{00b9}" | "\u{00b2}" | "\u{00b3}"));
    short || device
}

/// Fold Unicode whitespace and the three non-ASCII code points with ASCII NFC decompositions so
/// `Workspace::as_on_disk` / `name_on_disk` cannot fold a new name onto an existing sibling.
fn fold_char(c: char) -> char {
    match c {
        '\u{037e}' => ';',
        '\u{1fef}' => '`',
        '\u{212a}' => 'K',
        c if c.is_whitespace() => ' ',
        c => c,
    }
}

/// Verify `part` inside `dir` has no Unicode-space, NFC, case, or symlink-spelling ambiguity.
/// Returns `Some(Some(meta))` for an unambiguous verbatim entry, `Some(None)` for a genuinely new
/// name with no folding sibling, or `None` whenever uncertain (fail closed).
fn check_name_in_dir(dir: &Path, part: &str) -> Option<Option<std::fs::Metadata>> {
    if visible_name(part) != part || part.contains(['\u{212a}', '\u{fffd}']) {
        return None;
    }
    let meta = match std::fs::symlink_metadata(dir.join(part)) {
        Ok(m) => Some(m),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return None,
    };
    let part_ascii = part.is_ascii();
    let mut exact = false;
    for (idx, entry) in std::fs::read_dir(dir).ok()?.enumerate() {
        if idx >= MAX_DIR_ENTRIES {
            return None;
        }
        let name = entry.ok()?.file_name();
        if name == OsStr::new(part) {
            exact = true;
            continue;
        }
        match name.to_str() {
            None if !part_ascii => return None,
            None => {}
            Some(s) if s.chars().map(fold_char).eq(part.chars().map(fold_char)) || (!part_ascii && !s.is_ascii()) => return None,
            Some(_) => {}
        }
    }
    (meta.is_some() == exact).then_some(meta)
}

fn verified_dir(folder: &Path) -> Option<(PathBuf, std::fs::Metadata)> {
    if !folder.is_absolute()
        || folder.components().any(|c| matches!(c, Component::ParentDir))
        || crate::own::leads_elsewhere(folder, None).is_some()
    {
        return None;
    }
    let norm_in = crate::judge::normalize(folder);
    let raw = norm_in.to_str()?;
    if is_remote_or_device(raw) || visible_name(raw) != raw {
        return None;
    }
    let mut deepest = None;
    for anc in folder.ancestors() {
        let Some(name) = anc.file_name() else { break };
        if name.to_str().is_none_or(|s| visible_name(s) != s) {
            return None;
        }
        let meta = std::fs::symlink_metadata(anc).ok()?;
        if is_link(&meta) || !meta.is_dir() {
            return None;
        }
        deepest.get_or_insert(meta);
    }
    let meta = deepest?;
    let canonical = crate::judge::normalize(&folder.canonicalize().ok()?);
    let same = norm_in == canonical || cfg!(windows) && {
        let (mut ca, mut cb) = (norm_in.components(), canonical.components());
        matches!((ca.next(), cb.next()), (Some(Component::Prefix(a)), Some(Component::Prefix(b))) if a.as_os_str().eq_ignore_ascii_case(b.as_os_str()) && ca.eq(cb))
    };
    same.then_some((canonical, meta))
}

fn deepest_below<'a>(path: &Path, roots: impl IntoIterator<Item = &'a Path>) -> Option<(&'a Path, PathBuf, std::fs::Metadata, PathBuf)> {
    roots
        .into_iter()
        .filter_map(|root| {
            let rel = crate::own::rest_below(path, &crate::judge::normalize(root))?;
            let (canonical, meta) = verified_dir(root)?;
            Some((root, canonical, meta, rel))
        })
        .max_by_key(|(_, canonical, _, _)| canonical.components().count())
}

/// Walk `rel` beneath `root`, rejecting `..`, links, missing parents, and ambiguous spellings.
fn verify_under(root: &Path, rel: &Path, dir_only: bool) -> Option<(PathBuf, Option<std::fs::Metadata>)> {
    let mut parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_str()?),
            _ => return None,
        }
    }
    let (dirs, leaf) = if dir_only { (parts.as_slice(), None) } else { let (last, parents) = parts.split_last()?; (parents, Some(*last)) };
    let mut cur = root.to_path_buf();
    for dir in dirs {
        let meta = check_name_in_dir(&cur, dir)??;
        if is_link(&meta) || !meta.is_dir() {
            return None;
        }
        cur.push(dir);
    }
    match leaf {
        Some(name) => Some((cur.join(name), check_name_in_dir(&cur, name)?)),
        None => {
            let meta = std::fs::symlink_metadata(&cur).ok()?;
            Some((cur, Some(meta)))
        }
    }
}

/// Select the opened folder that `arguments` explicitly targets without following a link or `..`.
pub fn opened_folder_for(tool: &str, arguments: &Value, opened: &[PathBuf]) -> Option<PathBuf> {
    let key = if tool == "run_command" { "cwd" } else { "path" };
    let raw = strip_verbatim_disk(arguments.get(key)?.as_str()?, cfg!(windows));
    let path = (!bad_raw_path(raw)).then(|| Path::new(raw)).filter(|p| p.is_absolute())?;
    let (best, canonical, _, rel) = deepest_below(path, opened.iter().map(PathBuf::as_path))?;
    let (_, meta) = verify_under(&canonical, &rel, tool == "run_command")?;
    (tool == "run_command" || !meta.is_some_and(|m| is_link(&m))).then(|| best.to_path_buf())
}

/// Narrow repeat-approval scope proven for this single tool call, or `None` when it must keep asking.
pub fn scoped_grant(tool: &str, arguments: &Value, step: &Step, project: &Path, opened: &[PathBuf]) -> Option<ScopedGrant> {
    if step.refused().is_some() || step.irreversible() {
        return None;
    }
    let scope = match tool {
        "write_file" | "edit_file" => folder_write_grant(tool, arguments, step, project, opened)?,
        "run_command" => Scope::App(app_grant(arguments, step)?),
        _ => return None,
    };
    Some(ScopedGrant(scope))
}

/// Whether `path` lies inside a system subtree (when `check_system`) or sensitive/autostart folder.
fn is_restricted_path(path: &Path, check_system: bool) -> bool {
    let parts: Vec<String> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(p) => Some(crate::own::plain_name(&p.to_string_lossy().to_ascii_lowercase()).to_string()),
            _ => None,
        })
        .collect();
    let system = check_system && if path.to_str().is_some_and(crate::own::has_drive) {
        parts.first().is_some_and(|p| matches!(p.as_str(), "windows" | "program files" | "program files (x86)" | "programdata"))
    } else {
        parts.first().is_some_and(|p| matches!(p.as_str(), "etc" | "bin" | "sbin" | "usr" | "lib" | "lib64" | "boot" | "dev" | "proc" | "sys" | "root" | "system" | "library" | "applications"))
            || matches!(parts.as_slice(), [a, b, ..] if a == "private" && b == "etc")
    };
    system
        || parts.iter().any(|p| SENSITIVE_DIRS.contains(&p.as_str()))
        || parts.windows(2).any(|w| {
            matches!(
                (w[0].as_str(), w[1].as_str()),
                (".github", "workflows" | "actions")
                    | (".gitlab", _)
                    | ("programs", "startup")
                    | ("systemd", "user")
                    | ("appdata", "roaming")
                    | ("microsoft", "credentials" | "vault" | "protect")
            )
        })
}

const MAX_EDIT_CHECK_BYTES: u64 = 1024 * 1024;

enum FileEdit<'a> {
    Write(&'a str),
    Edit { old: &'a str, new: &'a str, all: bool },
}

fn max_crlf_len(s: &str) -> u64 {
    let bytes = s.as_bytes();
    let bare_lf = bytes
        .iter()
        .enumerate()
        .filter(|&(i, &b)| b == b'\n' && (i == 0 || bytes[i - 1] != b'\r'))
        .count();
    (s.len() as u64).saturating_add(bare_lf as u64)
}

fn read_bounded_utf8(path: &Path, expected_len: u64, limit: u64) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(expected_len.min(limit) as usize);
    file.take(limit.saturating_add(1)).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > limit {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn empties_with_needle(text: &str, needle: &str, all: bool) -> bool {
    if text.is_empty() || needle.is_empty() {
        return false;
    }
    if all {
        text.len() % needle.len() == 0
            && text.as_bytes().chunks_exact(needle.len()).all(|chunk| chunk == needle.as_bytes())
    } else {
        text == needle
    }
}

fn candidate_empties(text: &str, needle: &str, all: bool, text_has_crlf: bool) -> bool {
    if empties_with_needle(text, needle, all) {
        return true;
    }
    if text_has_crlf && !needle.contains("\r\n") && needle.contains('\n') {
        let crlf = crate::listing::normalize_to_crlf(needle);
        return empties_with_needle(text, &crlf, all);
    }
    false
}

/// Conservatively prove whether `edit` could leave non-empty `target` empty after built-in
/// harness note/header removal, copied line-label stripping, and CRLF line-ending normalization.
fn may_empty_file(target: &Path, len: u64, edit: FileEdit<'_>) -> bool {
    match edit {
        FileEdit::Write(content) => crate::listing::may_clean_to_empty(content),
        FileEdit::Edit { old, new, all } => {
            if !crate::listing::may_clean_to_empty(new) {
                return false;
            }
            if !all && max_crlf_len(old) < len {
                return false;
            }
            if len > MAX_EDIT_CHECK_BYTES {
                return true;
            }
            let Some(text) = read_bounded_utf8(target, len, MAX_EDIT_CHECK_BYTES) else {
                return true;
            };
            if text.is_empty() {
                return true;
            }
            let text_has_crlf = text.contains("\r\n");
            if candidate_empties(&text, old, all, text_has_crlf) {
                return true;
            }
            if let Some(clean) = crate::listing::strip_reading_notes_and_headers(old) {
                if candidate_empties(&text, &clean, all, text_has_crlf) {
                    return true;
                }
            }
            if let Some((clean, _, _)) = crate::listing::strip_copied_old_text(old) {
                if candidate_empties(&text, &clean, all, text_has_crlf) {
                    return true;
                }
            }
            false
        }
    }
}

fn folder_write_grant(tool: &str, arguments: &Value, step: &Step, project: &Path, opened: &[PathBuf]) -> Option<Scope> {
    if step.kind != Kind::Edit || !step.findings.is_empty() {
        return None;
    }
    let edit = match tool {
        "write_file" => FileEdit::Write(arguments.get("content")?.as_str()?),
        "edit_file" => {
            let old = arguments.get("old_text")?.as_str().filter(|s| !s.is_empty())?;
            let new = arguments.get("new_text")?.as_str()?;
            let all = match arguments.get("replace_all") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return None,
            };
            FileEdit::Edit { old, new, all }
        }
        _ => return None,
    };
    let raw = strip_verbatim_disk(arguments.get("path")?.as_str()?, cfg!(windows));
    let after_drive = if cfg!(windows) && crate::own::has_drive(raw) { &raw[2..] } else { raw };
    if bad_raw_path(raw)
        || after_drive.contains(':')
        || raw.starts_with(['~', '\\'])
        || raw.ends_with(['/', '\\'])
        || raw.contains(['*', '?', '[', ']', '{', '}', '$'])
        || raw.chars().count() >= crate::POSSIBLY_CUT_CHARS
        || raw.contains("ch elided\u{2026}]")
    {
        return None;
    }
    let raw_path = Path::new(raw);
    let (root_path, root_meta, rel) = if raw_path.is_relative() {
        let (canonical, meta) = verified_dir(project)?;
        (canonical, meta, raw_path.to_path_buf())
    } else {
        let (_, canonical, meta, rel) =
            deepest_below(raw_path, std::iter::once(project).chain(opened.iter().map(PathBuf::as_path)))?;
        (canonical, meta, rel)
    };
    if crate::own::is_ground(&root_path, cfg!(windows))
        || crate::own::is_own_path(&root_path, None)
        || crate::own::holds_own_folder(&root_path)
        || is_restricted_path(&root_path, true)
    {
        return None;
    }
    if rel.components().any(|c| match c {
        Component::Normal(p) => p.to_str().is_none_or(|s| {
            s.starts_with('.') || s.eq_ignore_ascii_case("config.fish") || s != crate::own::plain_name(s) || is_windows_special_name(s)
        }),
        Component::CurDir => false,
        _ => true,
    }) || is_restricted_path(&rel, false)
    {
        return None;
    }
    let (target, meta) = verify_under(&root_path, &rel, false)?;
    if crate::script::is_private_path(&target, &root_path)
        || crate::own::matches_secret(&target, Some(&root_path), false)
        || crate::own::is_own_path(&target, Some(&root_path))
        || crate::own::leads_elsewhere(&target, Some(&root_path)).is_some()
    {
        return None;
    }
    match meta {
        Some(meta) if !is_link(&meta) && meta.is_file() => {
            #[cfg(unix)]
            if std::os::unix::fs::MetadataExt::nlink(&meta) != 1 {
                return None;
            }
            #[cfg(windows)]
            {
                let id = crate::own::windows_file_identity(&target)?;
                if !id.is_file || id.nlink != 1 {
                    return None;
                }
            }
            #[cfg(not(any(unix, windows)))]
            return None;
            if meta.len() > 0 && may_empty_file(&target, meta.len(), edit) {
                return None;
            }
        }
        None if matches!(edit, FileEdit::Write(_)) => {}
        _ => return None,
    }
    let id = dir_id(&root_path, &root_meta)?;
    Some(Scope::FolderWrite { path: root_path, id })
}

fn app_grant(arguments: &Value, step: &Step) -> Option<&'static str> {
    if step.kind != Kind::Acts || !matches!(step.findings.as_slice(), [only] if only.reason == reason::STEERS_APPS) {
        return None;
    }
    let obj = arguments.as_object()?;
    if !obj.keys().all(|k| matches!(k.as_str(), "program" | "args" | "cwd" | "timeout_secs"))
        || obj.get("cwd").is_some_and(|c| !matches!(c.as_str(), Some("" | ".")))
    {
        return None;
    }
    let app = literal_open_app(obj.get("program")?.as_str()?, arguments)?;
    SAFE_LOCAL_APPS.iter().copied().find(|a| a.eq_ignore_ascii_case(app))
}

fn literal_open_app<'a>(program: &str, arguments: &'a Value) -> Option<&'a str> {
    let open_arg = |words: &[&'a str]| match words {
        ["-a", app] => Some(*app),
        [flag, "-a", app] | ["-a", app, flag] if matches!(*flag, "-g" | "-j") => Some(*app),
        _ => None,
    };
    if matches!(program, "open" | "/usr/bin/open") {
        let words: Vec<&str> = arguments.get("args")?.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?;
        return open_arg(&words);
    }
    let line = (!windows_shell(arguments)).then(|| shell_line(arguments))??;
    let mut rest = line.trim_start_matches(' ');
    if line.len() >= crate::POSSIBLY_CUT_CHARS
        || rest.starts_with(['\'', '"'])
        || !line.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'-' | b'/' | b'\'' | b'"'))
    {
        return None;
    }
    let mut words = Vec::new();
    while !rest.is_empty() {
        let (word, after) = match rest.as_bytes()[0] {
            q @ (b'\'' | b'"') => {
                let (inner, after) = rest[1..].split_once(q as char)?;
                if (!after.is_empty() && !after.starts_with(' ')) || inner.contains(['\'', '"']) {
                    return None;
                }
                (inner, after)
            }
            _ => {
                let (tok, after) = rest.split_once(' ').unwrap_or((rest, ""));
                if tok.contains(['\'', '"']) {
                    return None;
                }
                (tok, after)
            }
        };
        words.push(word);
        rest = after.trim_start_matches(' ');
    }
    match words.as_slice() {
        ["open" | "/usr/bin/open", rest @ ..] => open_arg(rest),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{judge_call, judge_request, parse_approval_detail};
    use serde_json::json;
    use std::path::Path;

    const PROJECT: &str = if cfg!(windows) { "C:/Users/user/demo-repo" } else { "/home/user/demo-repo" };

    fn call(tool: &str, arguments: Value) -> Option<&'static str> {
        asked_each_time(&judge_call(tool, &arguments, Path::new(PROJECT)).findings)
    }

    fn command(line: &str) -> Option<&'static str> {
        call("run_command", json!({"program":"bash","args":["-c",line]}))
    }

    #[test]
    fn a_step_is_judged_in_the_folder_and_by_the_program_that_it_names() {
        let line = |program: &str, cwd: &str| judged_line(&json!({"program": program, "args": ["-c", "rm x"], "cwd": cwd}));
        assert_eq!(line("bash", " docs\n"), "cd docs && rm x", "a folder is used without the spaces around it");
        assert_eq!(line(" bash ", " "), "rm x", "nothing hides the name of a shell");
    }

    #[test]
    fn everyday_commands_are_covered_however_they_are_written() {
        for line in [
            "cd web && npm run test -- --watch=false", "cargo test 2>&1 | tail -20", "npm install", "git add -A && git commit -m 'Fix it'",
            "git push", "rm -rf src/old", "python3 scripts/seed.py", "curl -s https://example.com/items", "curl -X POST -d x http://localhost:3000/items",
            "kill -9 4242", "mkdir -p /tmp/demo && cp notes.md /tmp/demo/", "eva --version",
        ] {
            assert_eq!(command(line), None, "{line}");
        }
        for arguments in [
            json!({"program":"cargo","args":["test"]}), json!({"program":"grep","args":["-n","a b; rm","src"]}),
            json!({"program":"npm","args":["test"],"cwd":"my web"}), json!({"program":"cmd","args":["/C","dir"]}),
        ] {
            assert_eq!(call("run_command", arguments.clone()), None, "{arguments}");
        }
    }

    #[test]
    fn what_cannot_be_undone_or_reaches_too_far_is_never_covered() {
        for line in [
            "git push --force", "cd web && git push -f origin main", "git reset --hard", "git clean -fd", "rm -rf ~/other", "rm -rf /home/user/other",
            "rm ../notes.txt", "rm -rf .", "psql -c 'DROP TABLE users'", "terraform destroy", "vercel deploy --prod", "npm publish",
            "cargo publish", "kubectl delete pod web", "curl -X POST -d x https://example.com/items", "gh pr merge 4", "gh release create v1",
            "sudo ls", "launchctl unload x", "cat .env", "cat ~/.ssh/id_ed25519", "echo A=1 >> .env", "echo x > .omp/config.yml",
            "eva level turbo", "eva setup", "eva-d", "echo x >> ~/.eva-runtime/eva.toml", "cat $EVA_HOME/api.token", "ssh gpu-box ls",
            "$TOOL now", "echo 'open", "bash -c \"git push --force\"", "echo $(git push --force)",
        ] {
            assert!(command(line).is_some(), "{line}");
        }
        for arguments in [
            json!({"program":"git","args":["push","--force"]}), json!({"program":"rm","args":["-rf","notes"],"cwd":"/home/user/other"}),
            json!({"program":"cmd","args":["/C",r"del ..\notes.txt"]}), json!({"args":["x"]}),
        ] {
            assert!(call("run_command", arguments.clone()).is_some(), "{arguments}");
        }
    }

    #[test]
    fn files_are_covered_except_secrets_and_settings() {
        let file = |tool: &str, path: &str| call(tool, json!({"path":path,"content":"x"}));
        assert_eq!(file("write_file", "src/new.rs"), None);
        assert_eq!(file("edit_file", "../other/notes.md"), None);
        for path in [".env", "deploy/server.pem", ".omp/config.yml", "~/.eva-runtime/eva.toml", ""] {
            assert!(file("write_file", path).is_some(), "{path}");
        }
        assert_eq!(file("read_page", "").or(file("search_web", "")), None, "looking on the web");
    }

    #[test]
    fn omp_requests_and_plugin_tools_follow_the_same_list() {
        let asked = |tool: &str, detail: &str| {
            asked_each_time(&judge_request(tool, &parse_approval_detail(tool, detail), Path::new(PROJECT)).findings)
        };
        assert_eq!(asked("bash", "Command: cargo run"), None);
        assert_eq!(asked("edit", "File: src/lib.rs"), None);
        assert_eq!(asked("read", "Path: https://example.com/a"), None);
        assert_eq!(asked("eval", "Arguments:\n{}"), None);
        assert_eq!(asked("mcp__browser__click", "Path: x"), None);
        assert!(asked("bash", "Command: git push --force").is_some());
        assert!(asked("read", "Path: .env").is_some());
        assert!(asked("read", "Path: ~/.eva-runtime/eva.toml").is_some());
        assert!(asked("task", "Agent: scout\nTask:\nLook").is_some());
        assert!(asked("github", "Arguments:\n{}").is_some());
        assert!(asked("bash", "Provider safety checks:\nCommand: ls").is_some());
        assert!(asked("mcp__notes__delete_page", "Path: x").is_some());
        for tool in ["eva_mail_1__send_message", "mcp__shop__createOrder", "sharePage"] {
            assert!(plugin_tool_acts(tool) && !plugin_tool_deletes(tool), "{tool}");
        }
        for tool in ["delete_page", "eva_notes_1__removeNote", "archive_chat"] {
            assert!(plugin_tool_deletes(tool) && !plugin_tool_acts(tool), "{tool}");
        }
        for tool in ["eva_notes_1__search", "mcp__browser__navigate", "list_pages"] {
            assert!(!plugin_tool_acts(tool) && !plugin_tool_deletes(tool), "{tool}");
        }
    }

    #[test]
    fn a_worktree_in_evas_folder_is_the_project() {
        let project = crate::own::eva_folder().join("worktrees/ws_1");
        let line = format!("cd {} && cargo test", project.display());
        let step = judge_call("run_command", &json!({"program":"sh","args":["-c",line]}), &project);
        assert_eq!(asked_each_time(&step.findings).or(step.refused()), None);
    }

    #[test]
    fn scoped_folder_write_stays_in_one_verified_folder_and_rejects_links_aliases_and_findings() {
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().join("a/demo-repo");
        let sub = proj.join("src");
        let extra = root.path().join("b/demo-repo");
        let outside = root.path().join("outside");
        let launch_dir = proj.join("Library/LaunchAgents");
        let gh_wf = proj.join(".github/workflows");
        let config_dir = proj.join(".config/autostart");
        for dir in [&sub, &extra, &outside, &launch_dir, &gh_wf, &config_dir] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let proj = crate::judge::normalize(&proj.canonicalize().unwrap());
        let extra = crate::judge::normalize(&extra.canonicalize().unwrap());
        let outside = crate::judge::normalize(&outside.canonicalize().unwrap());
        std::fs::write(proj.join("src/a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(extra.join("note.md"), "hi\n").unwrap();
        std::fs::write(outside.join("ext.txt"), "secret\n").unwrap();
        let opened = vec![extra.clone()];

        let grant = |tool: &str, args: Value| {
            let added = opened_folder_for(tool, &args, &opened);
            let target = added.as_deref().unwrap_or(&proj);
            let step = judge_call(tool, &args, target);
            scoped_grant(tool, &args, &step, &proj, &opened)
        };

        // Ordinary reversible writes in project or opened folder get distinct single-folder grants
        // whose labels identify each exact folder even when both share the same last component.
        let g_proj = grant("write_file", json!({"path": "src/new.rs", "content": "fn n() {}\n"})).unwrap();
        let g_edit = grant("edit_file", json!({"path": "src/a.rs", "old_text": "a", "new_text": "b"})).unwrap();
        assert_eq!(g_proj, g_edit);
        assert_eq!(g_proj.label(), format!("file changes in {}", proj.display()));

        let extra_file = extra.join("note.md").to_string_lossy().into_owned();
        let g_extra = grant("write_file", json!({"path": extra_file, "content": "updated\n"})).unwrap();
        assert_ne!(g_proj, g_extra, "write grants never cross folders");
        assert_ne!(g_proj.label(), g_extra.label(), "same last component still identifies exact folder");
        assert_eq!(g_extra.label(), format!("file changes in {}", extra.display()));

        // Unknown dirs, outside paths, startup/settings/sensitive files, Windows/CIFS, control chars & commands keep asking.
        let outside_file = outside.join("ext.txt").to_string_lossy().into_owned();
        for path in [
            "missing_dir/a.txt", "../outside/ext.txt", &outside_file, "src/../src/a.rs",
            ".env", ".omp/config.yml", ".git/hooks/pre-commit", ".git/config",
            ".bashrc", ".zshrc", ".profile", ".envrc", ".npmrc", ".gitconfig",
            ".github/workflows/ci.yml", ".config/autostart/run.desktop", "Library/LaunchAgents/a.plist",
            "~/.eva-runtime/eva.toml", "src/a.rs ", "src/a.rs.", "src/a.rs::$DATA",
            "src/\x1b[31ma.rs", "src/a\n.rs", "//192.0.2.10/share/a.txt",
            r"\\192.0.2.10\share\a.txt", r"\\?\UNC\192.0.2.10\share\a.txt",
            "C:a.txt", r"C:\Windows\System32\a.txt",
        ] {
            assert_eq!(grant("write_file", json!({"path": path, "content": "x"})), None, "{path}");
        }
        for (tool, args) in [
            ("edit_file", json!({"path": "src/missing.rs", "old_text": "a", "new_text": "b"})),
            ("write_file", json!({"path": "src/a.rs", "content": ""})),
            ("run_command", json!({"program": "bash", "args": ["-c", "echo x > src/a.rs"]})),
            ("run_command", json!({"program": "bash", "args": ["-c", "make check"]})),
            ("run_command", json!({"program": "bash", "args": ["-c", "git push"]})),
        ] {
            assert_eq!(grant(tool, args.clone()), None, "{tool} {args}");
        }

        // Sensitive root folders (startup, settings, home) never receive a folder grant.
        for sensitive_root in [&launch_dir, &gh_wf, &config_dir] {
            let args = json!({"path": "a.txt", "content": "x"});
            let step = judge_call("write_file", &args, sensitive_root);
            assert_eq!(scoped_grant("write_file", &args, &step, sensitive_root, &[]), None);
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&outside, proj.join("link_out")).unwrap();
            symlink(&extra, proj.join("link_extra")).unwrap();
            symlink(proj.join("src"), proj.join("link_same")).unwrap();
            symlink(proj.join("src/a.rs"), proj.join("alias.rs")).unwrap();
            symlink(outside.join("dangling.txt"), proj.join("dangling.txt")).unwrap();
            symlink(&extra, root.path().join("alias_docs")).unwrap();
            std::fs::hard_link(outside.join("ext.txt"), proj.join("hard.txt")).unwrap();

            for path in [
                "link_out/ext.txt".to_string(),
                "link_extra/note.md".to_string(),
                "link_same/a.rs".to_string(),
                "alias.rs".to_string(),
                "dangling.txt".to_string(),
                "hard.txt".to_string(),
                root.path().join("alias_docs/note.md").to_string_lossy().into_owned(),
            ] {
                assert_eq!(grant("write_file", json!({"path": path, "content": "x"})), None, "{path}");
            }

            // A symlink root is never accepted.
            let link_root = root.path().join("link_proj");
            symlink(&proj, &link_root).unwrap();
            let args = json!({"path": "src/a.rs", "content": "x"});
            let step = judge_call("write_file", &args, &link_root);
            assert_eq!(scoped_grant("write_file", &args, &step, &link_root, &[]), None);

            // A symlink in any ancestor of the project root fails closed.
            let real_parent = root.path().canonicalize().unwrap().join("real_parent");
            let nested = real_parent.join("demo-repo");
            std::fs::create_dir_all(&nested).unwrap();
            let link_parent = root.path().canonicalize().unwrap().join("link_parent_proj");
            symlink(&real_parent, &link_parent).unwrap();
            let via_link = link_parent.join("demo-repo");
            let args = json!({"path": "a.txt", "content": "x"});
            let step = judge_call("write_file", &args, &via_link);
            assert_eq!(scoped_grant("write_file", &args, &step, &via_link, &[]), None);

            // Replacing the folder, swapping a parent dir or file to a link breaks any earlier grant.
            let swap = root.path().canonicalize().unwrap().join("swap");
            std::fs::create_dir_all(swap.join("sub")).unwrap();
            std::fs::write(swap.join("sub/a.txt"), "one").unwrap();
            let args = json!({"path": "sub/a.txt", "content": "x"});
            let before = scoped_grant("write_file", &args, &judge_call("write_file", &args, &swap), &swap, &[]).unwrap();
            std::fs::remove_file(swap.join("sub/a.txt")).unwrap();
            symlink(outside.join("ext.txt"), swap.join("sub/a.txt")).unwrap();
            assert_eq!(scoped_grant("write_file", &args, &judge_call("write_file", &args, &swap), &swap, &[]), None);
            std::fs::remove_dir_all(swap.join("sub")).unwrap();
            symlink(&outside, swap.join("sub")).unwrap();
            assert_eq!(scoped_grant("write_file", &args, &judge_call("write_file", &args, &swap), &swap, &[]), None);
            std::fs::remove_dir_all(&swap).unwrap();
            std::fs::create_dir_all(swap.join("sub")).unwrap();
            let after = scoped_grant("write_file", &args, &judge_call("write_file", &args, &swap), &swap, &[]).unwrap();
            assert_ne!(before, after);
            assert_ne!(before.session_key(), after.session_key());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_chat_with_only_a_stored_folder_key_rejects_reuse_after_recreation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("project");
        let key = || {
            let args = json!({"path": "note.txt", "content": "new"});
            let step = judge_call("write_file", &args, &root);
            scoped_grant("write_file", &args, &step, &root, &[]).unwrap().session_key()
        };
        std::fs::create_dir(&root).unwrap();
        let stored = key();
        std::fs::write(root.join("note.txt"), "old").unwrap();
        assert_eq!(stored, key(), "ordinary edits keep the approved folder");
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::create_dir(&root).unwrap();
        assert_ne!(stored, key(), "a new directory needs its own approval");
    }

    #[test]
    fn scoped_app_grant_only_covers_one_literal_low_risk_app_action() {
        let project = Path::new(PROJECT);
        let grant_args = |args: Value| {
            let step = judge_call("run_command", &args, project);
            scoped_grant("run_command", &args, &step, project, &[])
        };
        let grant_line = |line: &str| grant_args(json!({"program": "bash", "args": ["-c", line]}));

        // Every allowlisted ordinary local system app is positively covered, case-insensitively,
        // and only matches itself.
        let mut grants = Vec::new();
        for &app in SAFE_LOCAL_APPS {
            let direct = grant_args(json!({"program": "open", "args": ["-a", app]})).unwrap();
            let shell = grant_line(&format!("open -a '{}'", app.to_ascii_lowercase())).unwrap();
            assert_eq!(direct, shell, "{app}");
            assert_eq!(direct.label(), format!("opening {app}"));
            grants.push(direct);
        }
        assert_eq!(grants.len(), SAFE_LOCAL_APPS.len());
        assert_ne!(grants[0], grants[1]);
        let calc_bg = grant_line("open -g -a calculator").unwrap();
        let calc_tail = grant_line("open -a Calculator -j").unwrap();
        assert_eq!(calc_bg, grants[0]);
        assert_eq!(calc_tail, grants[0]);

        // Scripts, UI automation, unmatched/ambiguous shell words, control chars, extra flags/args,
        // paths, risky local apps & any unknown app keep asking.
        for line in [
            "osascript -e 'tell application \"Calculator\" to activate'", "shortcuts run Daily", "automator flow.workflow",
            "cliclick c:100,100", "xdotool key Return", "wmctrl -a Calculator", "xdg-open https://example.com",
            "open -a Calculator && ls", "open -a Calculator; echo hi", "open -a Calculator | cat",
            "open -a Calculator\nls", "open -a Calculator\x1b[31m",
            "open -a 'Calculator", "open -a \"Calculator", "open -a Calculator'", "open -a 'Cal''culator'",
            "open -a 'Cal'culator", "'open' -a Calculator", "open -a $APP", "open -a $(echo Calculator)",
            "open -a Calculator notes.txt", "open -a Calculator https://example.com", "open -a Calculator --args --flag",
            "open -g -j -a Calculator", "open -b com.example.calculator", "open -a /Applications/Calculator.app",
            "open -a ../Evil", "open -a ''", "open -a ' Calculator '", "open -a 'QuickTime  Player'",
            "open -a Terminal", "open -a 'Script Editor'", "open -a Automator", "open -a Shortcuts",
            "open -a 'System Settings'", "open -a 'System Preferences'", "open -a 'Keychain Access'", "open -a Passwords",
            "open -a Finder", "open -a 'Disk Utility'", "open -a 'Activity Monitor'", "open -a Safari",
            "open -a Mail", "open -a Messages", "open -a Contacts", "open -a Eva",
            "open -a UnknownApp", "open -a DemoChat",
        ] {
            assert_eq!(grant_line(line), None, "{line}");
        }

        // Windows shells, extra cwd, control cwd, non-system paths or extra findings never qualify.
        assert_eq!(grant_args(json!({"program": "cmd", "args": ["/C", "open -a Calculator"]})), None);
        assert_eq!(grant_args(json!({"program": "open", "args": ["-a", "Calculator"], "cwd": "../other"})), None);
        assert_eq!(grant_args(json!({"program": "open", "args": ["-a", "Calculator"], "cwd": "\n"})), None);
        assert_eq!(grant_args(json!({"program": "./open", "args": ["-a", "Calculator"]})), None);
        let mut step = judge_call("run_command", &json!({"program": "open", "args": ["-a", "Calculator"]}), project);
        step = step.with(Some(reason::EVERY_TIME));
        assert_eq!(scoped_grant("run_command", &json!({"program": "open", "args": ["-a", "Calculator"]}), &step, project, &[]), None);
    }

    #[test]
    fn scoped_folder_write_blocks_hidden_files_ads_short_names_and_emptying_edits() {
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().join("demo-repo");
        let sub = proj.join("src");
        let systemd = proj.join("systemd/user");
        for dir in [&sub, &systemd] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let proj = crate::judge::normalize(&proj.canonicalize().unwrap());
        std::fs::write(proj.join("src/a.rs"), "fn a() {}\nfn b() {}\n").unwrap();

        let grant = |tool: &str, args: Value| {
            let step = judge_call(tool, &args, &proj);
            scoped_grant(tool, &args, &step, &proj, &[])
        };

        // Hidden startup/config/sign-in paths, Windows ADS/8.3/device spellings, and systemd user units keep asking.
        for path in [
            ".bash_aliases", ".xprofile", ".xinitrc", ".hidden", "src/.hidden",
            "systemd/user/run.service", "src/a.rs:stream", "ENV~1", "src/GIT~1", "CON", "src/NUL.txt", "COM1",
            "COM0", "src/COM0.txt", "LPT0", "src/LPT0.rs",
            "COM\u{00b9}", "src/COM\u{00b2}.txt", "COM\u{00b3}",
            "LPT\u{00b9}", "src/LPT\u{00b2}.txt", "LPT\u{00b3}",
            "CON .txt", "src/NUL   .rs", "AUX .log", "PRN .a.b",
            "COM0 .txt", "COM1 .txt", "COM\u{00b9} .txt", "LPT0 .txt", "LPT\u{00b3} .txt",
            "CONIN$ .txt", "CONOUT$ .txt", "CON\u{00a0}.txt", "COM0/a.txt", "CON .dir/a.txt",
        ] {
            assert_eq!(grant("write_file", json!({"path": path, "content": "x"})), None, "{path}");
        }
        for path in ["src/common.rs", "src/com10.rs", "src/lpt10.rs"] {
            assert!(grant("write_file", json!({"path": path, "content": "x"})).is_some(), "{path}");
        }

        // Emptying a non-empty file via edit_file never qualifies, while partial edits in the folder do.
        assert_eq!(grant("edit_file", json!({"path": "src/a.rs", "old_text": "fn a() {}\nfn b() {}\n", "new_text": ""})), None);
        assert_eq!(grant("edit_file", json!({"path": "src/a.rs", "old_text": "fn a() {}\n", "new_text": "x"})), grant("write_file", json!({"path": "src/b.rs", "content": "ok"})));
        assert!(grant("edit_file", json!({"path": "src/a.rs", "old_text": "fn b() {}\n", "new_text": ""})).is_some());

        // Absolute path with CurDir resolves cleanly under its folder without widening.
        let dot_abs = proj.join("./src/a.rs").to_string_lossy().into_owned();
        assert_eq!(
            grant("write_file", json!({"path": dot_abs, "content": "ok"})),
            grant("write_file", json!({"path": "src/a.rs", "content": "ok"}))
        );

        #[cfg(unix)]
        {
            let base = root.path().canonicalize().unwrap();
            let real_dir = base.join("real");
            let child = real_dir.join("child");
            std::fs::create_dir_all(&child).unwrap();
            let link_parent = base.join("link_parent");
            std::os::unix::fs::symlink(&real_dir, &link_parent).unwrap();
            let aliased_opened = vec![link_parent.join("child")];
            let target = link_parent.join("child/a.txt").to_string_lossy().into_owned();
            assert_eq!(opened_folder_for("write_file", &json!({"path": target, "content": "x"}), &aliased_opened), None);
        }
    }

    #[test]
    fn unicode_space_nfc_and_ambiguous_spellings_withhold_repeat_grant() {
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().canonicalize().unwrap().join("demo-repo");
        let sub = proj.join("src");
        let nfc_dir = proj.join("nfc_only");
        let nfd_dir = proj.join("nfd_only");
        let nbsp_anc = proj.join("docs\u{00a0}1");
        let both_anc_ascii = proj.join("both 1");
        let both_anc_nbsp = proj.join("both\u{00a0}1");
        let nfd_anc = proj.join("cafe\u{0301}");
        for dir in [&sub, &nfc_dir, &nfd_dir, &nbsp_anc, &both_anc_ascii, &both_anc_nbsp, &nfd_anc] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(sub.join("note\u{00a0}a.txt"), "keep-nbsp\n").unwrap();
        std::fs::write(sub.join("shot\u{202f}1.txt"), "keep-narrow\n").unwrap();
        std::fs::write(sub.join("wide\u{3000}1.txt"), "keep-wide\n").unwrap();
        std::fs::write(sub.join("plain space.txt"), "keep-ascii\n").unwrap();
        std::fs::write(sub.join("both space.txt"), "ascii\n").unwrap();
        std::fs::write(sub.join("both\u{00a0}space.txt"), "nbsp\n").unwrap();
        std::fs::write(sub.join("a\u{037e}b.txt"), "greek-q\n").unwrap();
        std::fs::write(sub.join("a\u{1fef}b.txt"), "greek-v\n").unwrap();
        std::fs::write(sub.join("a\u{212a}b.txt"), "kelvin\n").unwrap();
        std::fs::write(nfd_dir.join("cafe\u{0301}.txt"), "keep-nfd\n").unwrap();
        std::fs::write(nfc_dir.join("caf\u{00e9}.txt"), "keep-nfc\n").unwrap();

        let grant = |path: &str, content: &str| {
            let args = json!({"path": path, "content": content});
            let step = judge_call("write_file", &args, &proj);
            scoped_grant("write_file", &args, &step, &proj, &[])
        };

        // Unicode-space equivalents, NFC/NFD equivalents, ASCII-NFC singletons, and ancestor ambiguities withhold repeat grants.
        for path in [
            "src/note a.txt",
            "src/shot 1.txt",
            "src/wide 1.txt",
            "src/plain\u{00a0}space.txt",
            "src/both space.txt",
            "src/a;b.txt",
            "src/a`b.txt",
            "src/aKb.txt",
            "nfd_only/caf\u{00e9}.txt",
            "nfc_only/cafe\u{0301}.txt",
            "docs 1/new.txt",
            "docs\u{00a0}1/new.txt",
            "both 1/new.txt",
            "caf\u{00e9}/new.txt",
        ] {
            assert_eq!(grant(path, "overwrite"), None, "{path}");
            assert_eq!(grant(path, ""), None, "empty {path}");
        }

        // Unambiguous new ASCII file in the same folder still qualifies.
        assert!(grant("src/fresh.rs", "fn fresh() {}\n").is_some());
    }

    #[test]
    fn session_key_is_stable_opaque_distinct_and_hides_raw_ids() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().canonicalize().unwrap();
        let (a, b) = (base.join("a/demo-repo"), base.join("b/demo-repo"));
        std::fs::create_dir_all(a.join("src")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(a.join("src/one.rs"), "fn one() {}\n").unwrap();
        let opened = vec![b.clone()];

        let make = |tool: &str, args: Value, target: &Path| {
            let step = judge_call(tool, &args, target);
            scoped_grant(tool, &args, &step, &a, &opened).unwrap()
        };
        let g_write = make("write_file", json!({"path": "src/two.rs", "content": "x"}), &a);
        let g_edit = make("edit_file", json!({"path": "src/one.rs", "old_text": "one", "new_text": "two"}), &a);
        let g_abs = make("write_file", json!({"path": a.join("src/two.rs").to_string_lossy(), "content": "x"}), &a);
        let g_b = make("write_file", json!({"path": b.join("note.md").to_string_lossy(), "content": "x"}), &b);
        let g_calc1 = make("run_command", json!({"program": "open", "args": ["-a", "Calculator"]}), &a);
        let g_calc2 = make("run_command", json!({"program": "bash", "args": ["-c", "open -g -a calculator"]}), &a);
        let g_notes = make("run_command", json!({"program": "open", "args": ["-a", "Notes"]}), &a);

        assert_eq!(g_write.session_key(), g_edit.session_key());
        assert_eq!(g_write.session_key(), g_abs.session_key());
        assert_ne!(g_write.session_key(), g_b.session_key());
        assert_eq!(g_calc1.session_key(), g_calc2.session_key());
        assert_ne!(g_calc1.session_key(), g_notes.session_key());
        assert_ne!(g_write.session_key(), g_calc1.session_key());

        for g in [&g_write, &g_b, &g_calc1] {
            let k = g.session_key();
            let payload = k.strip_prefix("scoped:v1:").expect("versioned opaque prefix");
            assert!(!payload.is_empty() && payload.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "{k}");
            assert!(!g.label().contains("scoped:v1:") && !format!("{g:?}").contains("identity"));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = std::fs::symlink_metadata(&a).unwrap();
            let ino = meta.ino().to_string();
            assert!(!g_write.label().contains(&ino));
            assert!(!format!("{g_write:?}").contains(&ino));
        }

        #[cfg(windows)]
        {
            let id = crate::own::windows_file_identity(&a).unwrap();
            let ino = id.ino.to_string();
            assert!(!g_write.label().contains(&ino));
            assert!(!format!("{g_write:?}").contains(&ino));
        }

        // Refused steps never yield a scoped grant.
        let refused = Step::new(Kind::Edit).with(Some(reason::EVA_SETTINGS));
        assert_eq!(scoped_grant("write_file", &json!({"path": "src/two.rs", "content": "x"}), &refused, &a, &[]), None);
        let wipe = Step::new(Kind::Acts).with(Some(reason::WIPE));
        assert_eq!(scoped_grant("run_command", &json!({"program": "open", "args": ["-a", "Calculator"]}), &wipe, &a, &[]), None);
    }

    #[test]
    fn verbatim_disk_prefix_only_strips_canonical_windows_disk_paths() {
        assert_eq!(strip_verbatim_disk(r"\\?\C:\Users\user\demo-repo\src\a.rs", true), r"C:\Users\user\demo-repo\src\a.rs");
        assert_eq!(strip_verbatim_disk(r"\\?\C:\Users\user\demo-repo\src\a.rs", false), r"\\?\C:\Users\user\demo-repo\src\a.rs");
        for keep in [
            r"\\?\UNC\192.0.2.10\share\a.txt",
            r"\\.\PhysicalDrive0",
            r"\\?\Volume{1}\a.txt",
            r"\\?\C:",
            r"\\?\C:a.txt",
            r"\\?\C:/Users/user/a.txt",
            r"\\?\C:\Users/user\a.txt",
            r"\\192.0.2.10\share\a.txt",
        ] {
            assert_eq!(strip_verbatim_disk(keep, true), keep, "{keep}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_canonical_verbatim_disk_project_root_and_paths_work() {
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().join("demo-repo");
        let extra = root.path().join("extra");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::write(proj.join("src/a.rs"), "fn a() {}\n").unwrap();
        std::fs::write(extra.join("note.md"), "hi\n").unwrap();

        let verbatim_proj = proj.canonicalize().unwrap();
        let verbatim_extra = extra.canonicalize().unwrap();
        assert!(verbatim_proj.to_string_lossy().starts_with(r"\\?\"));
        let opened = vec![verbatim_extra.clone()];

        let rel_args = json!({"path": "src/a.rs", "content": "ok"});
        let abs_args = json!({"path": verbatim_proj.join("src/a.rs").to_string_lossy(), "content": "ok"});
        let g_rel = scoped_grant("write_file", &rel_args, &judge_call("write_file", &rel_args, &verbatim_proj), &verbatim_proj, &opened).unwrap();
        let g_abs = scoped_grant("write_file", &abs_args, &judge_call("write_file", &abs_args, &verbatim_proj), &verbatim_proj, &opened).unwrap();
        assert_eq!(g_rel, g_abs);
        assert_eq!(g_rel.session_key(), g_abs.session_key());
        assert!(!g_rel.label().contains(r"\\?\"));

        let extra_args = json!({"path": verbatim_extra.join("note.md").to_string_lossy(), "content": "ok"});
        assert_eq!(opened_folder_for("write_file", &extra_args, &opened), Some(verbatim_extra.clone()));
        let g_extra = scoped_grant("write_file", &extra_args, &judge_call("write_file", &extra_args, &verbatim_extra), &verbatim_proj, &opened).unwrap();
        assert_ne!(g_rel, g_extra);
        assert_ne!(g_rel.session_key(), g_extra.session_key());
    }

    #[test]
    fn scoped_folder_write_rejects_hard_links_and_detects_folder_replacement() {
        let root = tempfile::tempdir().unwrap();
        let base = crate::judge::normalize(&root.path().canonicalize().unwrap());
        let proj = base.join("demo-repo");
        let outside = base.join("outside");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(proj.join("src/plain.txt"), "one\ntwo\n").unwrap();
        std::fs::write(outside.join("ext.txt"), "one\ntwo\n").unwrap();

        std::fs::hard_link(outside.join("ext.txt"), proj.join("hard_out.txt")).unwrap();
        std::fs::hard_link(proj.join("src/plain.txt"), proj.join("src/hard_in.txt")).unwrap();

        let grant = |dir: &Path, tool: &str, args: Value| {
            let step = judge_call(tool, &args, dir);
            scoped_grant(tool, &args, &step, dir, &[])
        };

        for path in ["hard_out.txt", "src/hard_in.txt", "src/plain.txt"] {
            assert_eq!(grant(&proj, "write_file", json!({"path": path, "content": "x"})), None, "write {path}");
            assert_eq!(
                grant(&proj, "edit_file", json!({"path": path, "old_text": "one", "new_text": "ONE"})),
                None,
                "edit {path}"
            );
        }

        std::fs::write(proj.join("src/single.txt"), "one\ntwo\n").unwrap();
        assert!(grant(&proj, "write_file", json!({"path": "src/single.txt", "content": "updated\n"})).is_some());
        assert!(grant(&proj, "edit_file", json!({"path": "src/single.txt", "old_text": "one", "new_text": "ONE"})).is_some());

        let swap = base.join("swap");
        let moved = base.join("swap_old");
        std::fs::create_dir_all(swap.join("sub")).unwrap();
        std::fs::write(swap.join("sub/a.txt"), "one\n").unwrap();
        let args = json!({"path": "sub/a.txt", "content": "two\n"});
        let before = grant(&swap, "write_file", args.clone()).unwrap();

        std::fs::rename(&swap, &moved).unwrap();
        std::fs::create_dir_all(swap.join("sub")).unwrap();
        std::fs::write(swap.join("sub/a.txt"), "one\n").unwrap();
        let after_recreate = grant(&swap, "write_file", args.clone()).unwrap();
        assert_ne!(before, after_recreate);
        assert_ne!(before.session_key(), after_recreate.session_key());

        let other = base.join("swap_other");
        let moved2 = base.join("swap_old_2");
        std::fs::create_dir_all(other.join("sub")).unwrap();
        std::fs::write(other.join("sub/a.txt"), "one\n").unwrap();
        std::fs::rename(&swap, &moved2).unwrap();
        std::fs::rename(&other, &swap).unwrap();
        let after_swap = grant(&swap, "write_file", args).unwrap();
        assert_ne!(before, after_swap);
        assert_ne!(after_recreate, after_swap);
        assert_ne!(after_recreate.session_key(), after_swap.session_key());
    }

    #[test]
    fn edit_clearing_crlf_file_with_lf_old_text_withholds_repeat_grant() {
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().join("demo-repo");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        let proj = crate::judge::normalize(&proj.canonicalize().unwrap());
        std::fs::write(proj.join("src/a.rs"), "fn a() {}\r\nfn b() {}\r\n").unwrap();
        std::fs::write(proj.join("src/rep.rs"), "a\r\na\r\n").unwrap();

        let grant = |args: Value| {
            let step = judge_call("edit_file", &args, &proj);
            scoped_grant("edit_file", &args, &step, &proj, &[])
        };

        assert_eq!(grant(json!({"path": "src/a.rs", "old_text": "fn a() {}\nfn b() {}\n", "new_text": ""})), None);
        assert_eq!(grant(json!({"path": "src/rep.rs", "old_text": "a\n", "new_text": "", "replace_all": true})), None);
        assert!(grant(json!({"path": "src/a.rs", "old_text": "fn b() {}\n", "new_text": ""})).is_some());
        assert!(grant(json!({"path": "src/a.rs", "old_text": "fn a() {}\n", "new_text": "", "replace_all": true})).is_some());
        assert!(grant(json!({"path": "src/a.rs", "old_text": "fn a() {}\nfn b() {}\n", "new_text": "fn c() {}\n"})).is_some());
    }

    #[test]
    fn edit_clearing_file_with_copied_line_labels_or_notes_withholds_repeat_grant() {
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().join("demo-repo");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        let proj = crate::judge::normalize(&proj.canonicalize().unwrap());
        std::fs::write(proj.join("src/lf.rs"), "fn a() {}\nfn b() {}\n").unwrap();
        std::fs::write(proj.join("src/crlf.rs"), "fn a() {}\r\nfn b() {}\r\n").unwrap();

        let grant = |tool: &str, args: Value| {
            let step = judge_call(tool, &args, &proj);
            scoped_grant(tool, &args, &step, &proj, &[])
        };

        for path in ["src/lf.rs", "src/crlf.rs"] {
            for old in [
                "   1\t| fn a() {}\n   2\t| fn b() {}\n",
                "1: fn a() {}\n2: fn b() {}\n",
                "| fn a() {}\n| fn b() {}\n",
                "line numbers are on the left and are not part of the file\n1\t| fn a() {}\n2\t| fn b() {}\n[eva: lines 1-2 of 2]\n",
            ] {
                assert_eq!(grant("edit_file", json!({"path": path, "old_text": old, "new_text": ""})), None, "{path} {old}");
            }
            assert!(grant("edit_file", json!({"path": path, "old_text": "   2\t| fn b() {}\n", "new_text": ""})).is_some(), "{path}");
        }

        assert_eq!(grant("edit_file", json!({"path": "src/lf.rs", "old_text": "fn a() {}\nfn b() {}\n", "new_text": "[eva: lines 1-2 of 2]\n"})), None);
        assert_eq!(grant("edit_file", json!({"path": "src/lf.rs", "old_text": "1: fn a() {}\n2: fn b() {}\n", "new_text": "1:"})), None);
        assert_eq!(grant("write_file", json!({"path": "src/lf.rs", "content": "[eva: empty file (0 lines)]\n"})), None);
    }

    #[test]
    fn edit_on_oversized_file_allows_short_single_removal_and_withholds_unbounded_replace_all() {
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().join("demo-repo");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        let proj = crate::judge::normalize(&proj.canonicalize().unwrap());
        let big = "a\n".repeat(MAX_EDIT_CHECK_BYTES as usize / 2 + 32);
        std::fs::write(proj.join("src/big.txt"), big).unwrap();

        let grant = |args: Value| {
            let step = judge_call("edit_file", &args, &proj);
            scoped_grant("edit_file", &args, &step, &proj, &[])
        };

        assert!(grant(json!({"path": "src/big.txt", "old_text": "a\n", "new_text": ""})).is_some());
        assert_eq!(grant(json!({"path": "src/big.txt", "old_text": "a\n", "new_text": "", "replace_all": true})), None);
        assert!(grant(json!({"path": "src/big.txt", "old_text": "a\n", "new_text": "b\n", "replace_all": true})).is_some());
    }

    #[test]
    fn mixed_copied_labels_notes_line_ends_and_oversized_empty_new_text() {
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().join("demo-repo");
        std::fs::create_dir_all(proj.join("src")).unwrap();
        let proj = crate::judge::normalize(&proj.canonicalize().unwrap());
        std::fs::write(proj.join("src/crlf.rs"), "fn a() {}\r\nfn b() {}\r\n").unwrap();
        std::fs::write(proj.join("src/rep.rs"), "a\r\na\r\n").unwrap();
        std::fs::write(proj.join("src/mix.rs"), "a\r\nb\r\n").unwrap();
        std::fs::write(proj.join("src/empty.rs"), "").unwrap();
        let big = "a\n".repeat(MAX_EDIT_CHECK_BYTES as usize / 2 + 32);
        std::fs::write(proj.join("src/big.txt"), big).unwrap();

        let grant = |tool: &str, args: Value| {
            let step = judge_call(tool, &args, &proj);
            scoped_grant(tool, &args, &step, &proj, &[])
        };

        // Mixed copied prefixes (numbered + lone-bar), harness notes, and mixed line ends clearing CRLF file.
        for old in [
            "[note: unchanged]\n1: fn a() {}\n| fn b() {}\r\n[eva: lines 1-2 of 2]\n",
            "...\n   1\t| fn a() {}\nfn b() {}\n",
            "line numbers are on the left and are not part of the file\nfn a() {}\nfn b() {}\n",
        ] {
            assert_eq!(grant("edit_file", json!({"path": "src/crlf.rs", "old_text": old, "new_text": ""})), None, "{old}");
        }

        // Partial removal with mixed labels/notes preserves the repeat grant.
        assert!(grant("edit_file", json!({
            "path": "src/crlf.rs",
            "old_text": "[note: part]\n| fn b() {}\n[eva: lines 2-2 of 2]\n",
            "new_text": ""
        })).is_some());

        // replace_all with copied prefixes on CRLF: withhold full clear, allow partial.
        assert_eq!(grant("edit_file", json!({"path": "src/rep.rs", "old_text": "1: a\n", "new_text": "", "replace_all": true})), None);
        assert!(grant("edit_file", json!({"path": "src/mix.rs", "old_text": "1: a\n", "new_text": "", "replace_all": true})).is_some());

        // new_text / write_file content that cleans to empty vs retains text or trailing newline.
        for empty_new in [
            "1: [eva: lines 1-2 of 2]\n",
            "[note: skipped]\n1:",
            "   1\t| ",
            "line numbers are on the left and are not part of the file\n[eva: lines 1-2 of 2]\n",
        ] {
            assert_eq!(
                grant("edit_file", json!({"path": "src/crlf.rs", "old_text": "fn a() {}\nfn b() {}\n", "new_text": empty_new})),
                None,
                "edit {empty_new}"
            );
            assert_eq!(
                grant("write_file", json!({"path": "src/crlf.rs", "content": empty_new})),
                None,
                "write {empty_new}"
            );
        }
        assert!(grant("edit_file", json!({"path": "src/crlf.rs", "old_text": "fn a() {}\nfn b() {}\n", "new_text": "1:\n"})).is_some());
        assert!(grant("write_file", json!({"path": "src/crlf.rs", "content": "1: fn c() {}\n"})).is_some());
        assert!(grant("write_file", json!({"path": "src/empty.rs", "content": "[eva: empty file (0 lines)]\n"})).is_some());

        // Oversized file: short single removal still allowed even when new_text cleans to empty;
        // replace_all with new_text that cleans to empty is withheld.
        assert!(grant("edit_file", json!({"path": "src/big.txt", "old_text": "1: a\n", "new_text": "[eva: lines 1-1 of 1]\n"})).is_some());
        assert_eq!(
            grant("edit_file", json!({"path": "src/big.txt", "old_text": "a\n", "new_text": "[eva: lines 1-1 of 1]\n", "replace_all": true})),
            None
        );
    }
}

//! What the file tools answer when a path or a file is not what the call expected.

use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::walk::Walk;
use crate::workspace::{normalize_relative, Workspace};

/// Names offered from one folder.
const MAX_NAMES: usize = 5;
/// Places offered for a name that is somewhere else.
const MAX_PLACES: usize = 3;
/// How many files are looked at to find a name somewhere else.
const MAX_LOOKED_AT: usize = 20_000;

/// Where a path stops to exist.
enum Stop {
    /// A file stands where a folder is needed.
    File(PathBuf),
    /// `name` is not in `folder`. It is the last part of the path, or a folder on the way.
    Missing { folder: PathBuf, name: String, is_last: bool },
}

/// Why a file tool cannot change the file that a call names, when its path alone shows that. The
/// person is not asked about such a call: a yes would change nothing.
pub(crate) fn out_of_reach(workspace: &Workspace, tool: &str, args: &Value) -> Option<String> {
    let raw_path = args["path"].as_str().filter(|path| matches!(tool, "write_file" | "edit_file") && workspace.opened_place(path).is_none())?;
    let reason = normalize_relative(&workspace.inside(raw_path)).err()?;
    Some(missing_path_error(workspace, raw_path, &reason.to_string()))
}

pub(super) const OUTSIDE_GUIDANCE: &str = "This file is outside the open workspace. Ask the owner once to attach it or choose its folder. Do not retry via a command or another agent. Continue with the available attachments.";

/// Why `raw_path` cannot be used and which path to use instead. `reason` is what the workspace
/// said about it.
pub(super) fn missing_path_error(workspace: &Workspace, raw_path: &str, reason: &str) -> String {
    let raw_path = &*workspace.inside(raw_path);
    if Path::new(raw_path.trim()).is_absolute() {
        if reason.contains("absolute path") || reason.contains("leaves the workspace") {
            return format!("{reason}. {OUTSIDE_GUIDANCE}");
        }
        return reason.to_string();
    }
    if reason.contains("leaves the workspace") {
        return format!("{reason}. Use a path inside it.");
    }
    match find_stop(workspace, raw_path) {
        None => reason.to_string(),
        Some(Stop::File(file)) => {
            format!("'{raw_path}' does not exist: '{}' is a file, not a folder.", workspace.display_path(&file))
        }
        Some(Stop::Missing { folder, name, is_last }) => {
            let what = if is_last {
                format!("'{raw_path}' does not exist")
            } else {
                format!("'{raw_path}' does not exist, because the folder '{name}' does not exist")
            };
            let hint = similar(workspace, raw_path).unwrap_or_else(|| names_in(workspace, &folder));
            format!("{what}; {hint}.")
        }
    }
}

/// Paths that are probably meant by a path that does not exist.
pub(super) fn similar(workspace: &Workspace, raw_path: &str) -> Option<String> {
    let raw_path = &*workspace.inside(raw_path);
    let Some(Stop::Missing { folder, name, .. }) = find_stop(workspace, raw_path) else { return None };
    let names = close_names(&folder, &name);
    if let Some(path) = with_a_close_folder(workspace, raw_path, &folder, &name, &names) {
        return Some(format!("you probably mean '{path}'"));
    }
    let mut hints = Vec::new();
    let places = same_name(workspace, Path::new(raw_path.trim()));
    if !places.is_empty() {
        hints.push(format!("the same name is at: {}", places.join(", ")));
    }
    if !names.is_empty() {
        hints.push(format!("try one of these names in '{}': {}", workspace.display_path(&folder), names.join(", ")));
    }
    (!hints.is_empty()).then(|| hints.join("; "))
}

/// The path with the folder that does not exist replaced by one with a close name, if that leads
/// to something.
fn with_a_close_folder(workspace: &Workspace, raw_path: &str, folder: &Path, name: &str, close: &[String]) -> Option<String> {
    let missing = folder.join(name);
    let rest: PathBuf = Path::new(raw_path.trim()).components().skip_while(|c| c.as_os_str() != name).skip(1).collect();
    if rest.as_os_str().is_empty() || rest.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    close
        .iter()
        .map(|other| workspace.display_path(&missing.with_file_name(other.trim_end_matches('/')).join(&rest)))
        .find(|path| workspace.resolve_existing(path).is_ok())
}

fn find_stop(workspace: &Workspace, raw_path: &str) -> Option<Stop> {
    let path = normalize_relative(raw_path).ok()?;
    let mut at = workspace.root().to_path_buf();
    let mut parts = path.iter().peekable();
    while let Some(name) = parts.next() {
        // Names are only read from folders inside the workspace.
        if !std::fs::canonicalize(&at).ok()?.starts_with(workspace.root()) {
            return None;
        }
        if at.is_file() {
            return Some(Stop::File(at));
        }
        match std::fs::symlink_metadata(at.join(name)) {
            Ok(_) => at.push(name),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let name = name.to_string_lossy().into_owned();
                return Some(Stop::Missing { folder: at, name, is_last: parts.peek().is_none() });
            }
            Err(_) => return None,
        }
    }
    None
}

fn names_in(workspace: &Workspace, folder: &Path) -> String {
    let shown = workspace.display_path(folder);
    let Ok(names) = names(folder) else { return format!("the entries of '{shown}' cannot be read") };
    match names.len() {
        0 => format!("'{shown}' is empty"),
        1..=MAX_NAMES => format!("'{shown}' has: {}", names.join(", ")),
        n => format!("'{shown}' has {n} entries, call list_dir to see them"),
    }
}

/// Other places in the workspace where a file or a folder has the name that `path` ends in.
fn same_name(workspace: &Workspace, path: &Path) -> Vec<String> {
    let Some(name) = path.file_name() else { return Vec::new() };
    let mut places: Vec<String> = Vec::new();
    for file in Walk::new(workspace, workspace.root()).take(MAX_LOOKED_AT) {
        let found = file.ancestors().take_while(|p| *p != workspace.root()).find(|p| p.file_name() == Some(name));
        if let Some(place) = found.map(|p| workspace.display_path(p)).filter(|p| !places.contains(p)) {
            places.push(place);
            if places.len() == MAX_PLACES {
                break;
            }
        }
    }
    places
}

/// The names in a folder, sorted, folders with a slash at the end.
pub(super) fn names(folder: &Path) -> std::io::Result<Vec<String>> {
    let mut names: Vec<String> = std::fs::read_dir(folder)?.flatten().map(|entry| {
        let name = super::search::on_one_line(&entry.file_name().to_string_lossy()).into_owned();
        if entry.path().is_dir() { format!("{name}/") } else { name }
    }).collect();
    names.sort();
    Ok(names)
}

fn close_names(folder: &Path, wanted: &str) -> Vec<String> {
    let wanted = wanted.to_lowercase();
    let mut close: Vec<(usize, String)> = names(folder)
        .unwrap_or_default()
        .into_iter()
        .filter(|name| name != ".git/")
        .filter_map(|name| Some((distance(&wanted, &name.trim_end_matches('/').to_lowercase())?, name)))
        .collect();
    close.sort();
    close.into_iter().take(MAX_NAMES).map(|(_, name)| name).collect()
}

/// How far two names are apart, or `None` when one is hardly meant by the other.
fn distance(wanted: &str, name: &str) -> Option<usize> {
    let (short, long) = if wanted.len() < name.len() { (wanted, name) } else { (name, wanted) };
    if short.len() >= 3 && long.contains(short) {
        return Some(long.len() - short.len());
    }
    let edits = levenshtein(wanted, name);
    (edits <= (wanted.chars().count() / 3).max(2) && edits < wanted.chars().count()).then_some(edits)
}

fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let next = (diagonal + usize::from(x != *y)).min(row[j] + 1).min(row[j + 1] + 1);
            diagonal = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// The text of a file, or why this tool cannot use it.
pub(super) fn read_text(path: &Path, raw_path: &str) -> Result<String, String> {
    // Reading a pipe or a device could wait for ever.
    if !path.is_file() {
        return Err(format!("'{raw_path}' is not an ordinary file, so it cannot be read."));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("failed to read '{raw_path}': {e}"))?;
    String::from_utf8(bytes).map_err(|e| {
        let bytes = e.as_bytes();
        if is_binary(bytes) {
            format!("'{raw_path}' is not a text file ({} bytes). Go on without it, or use a program that is made for such files.", bytes.len())
        } else {
            format!("'{raw_path}' is text, but not UTF-8, so this tool cannot use it. search_files still finds lines in it, and a program such as iconv can convert it.")
        }
    })
}

/// Pictures, programs and archives have a zero byte near their start. So has UTF-16, which begins
/// with a mark of its own.
pub(super) fn is_binary(bytes: &[u8]) -> bool {
    let is_utf16 = bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]);
    !is_utf16 && bytes[..bytes.len().min(8000)].contains(&0)
}

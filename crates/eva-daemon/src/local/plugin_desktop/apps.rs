//! The apps of this Mac by the names a person sees. Eva reads the names of folders and asks macOS
//! which apps are open. Neither needs a permission, and nothing of it leaves this computer.
use super::cause::Cause;
use super::BAD;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Enough for any real computer, and an end for a strange folder.
#[cfg(any(target_os = "macos", test))]
const MOST: usize = 2_000;
#[cfg(any(target_os = "macos", test))]
const DEEP: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct App {
    pub name: String,
    pub running: bool,
    pub path: PathBuf,
    /// The name macOS shows while it runs, when that is another one.
    pub shown: Option<String>,
}

/// What to ask the package for, and the names it may use for that app in its question.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    /// For the question on the screen of this computer.
    pub name: String,
    pub selector: String,
    pub names: Vec<String>,
}

/// `None` where Eva cannot make a list.
#[cfg(target_os = "macos")]
pub(super) async fn list() -> Option<Vec<App>> {
    let mut ask = tokio::process::Command::new("/usr/bin/lsappinfo");
    ask.arg("list").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    let open = tokio::time::timeout(std::time::Duration::from_secs(3), ask.output()).await;
    let open = open.ok().and_then(Result::ok).map(|out| String::from_utf8_lossy(&out.stdout).into_owned()).unwrap_or_default();
    let mut folders: Vec<PathBuf> = ["/Applications", "/System/Applications"].map(PathBuf::from).into();
    folders.extend(std::env::var_os("HOME").map(|home| Path::new(&home).join("Applications")));
    tokio::task::spawn_blocking(move || Some(together(installed(&folders), open_apps(&open)))).await.ok()?
}

#[cfg(not(target_os = "macos"))]
pub(super) async fn list() -> Option<Vec<App>> {
    None
}

/// A name that can stand in a question without changing how the question reads.
fn showable(name: &str) -> bool {
    let turns = |c: char| matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
    !name.trim().is_empty() && name.trim() == name && name.chars().count() <= 80 && !name.chars().any(|c| c.is_control() || turns(c))
}

#[cfg(any(target_os = "macos", test))]
fn app_name(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    name.strip_suffix(".app").filter(|name| showable(name)).map(str::to_string)
}

#[cfg(any(target_os = "macos", test))]
fn installed(folders: &[PathBuf]) -> Vec<App> {
    let mut apps = Vec::new();
    let mut open: Vec<(PathBuf, usize)> = folders.iter().rev().map(|folder| (folder.clone(), 1)).collect();
    let mut seen = 0;
    while let Some((folder, depth)) = open.pop() {
        for item in fs::read_dir(folder).into_iter().flatten().flatten() {
            seen += 1;
            if seen > MOST * 5 || apps.len() == MOST {
                return apps;
            }
            let path = item.path();
            // Safari stands there as a link.
            if let Some(name) = app_name(&path).filter(|_| path.is_dir()) {
                apps.push(App { name, running: false, path, shown: None });
            } else if depth < DEEP && path.extension().is_none() && item.file_type().is_ok_and(|kind| kind.is_dir()) {
                open.push((path, depth + 1));
            }
        }
    }
    apps
}

/// Apps with windows from the answer of `lsappinfo list`: the shown name and the folder of each.
#[cfg(any(target_os = "macos", test))]
fn open_apps(answer: &str) -> Vec<(String, PathBuf)> {
    let mut apps = Vec::new();
    let (mut name, mut folder) = (None, None);
    let quoted = |text: &str| text.split('"').nth(1).map(str::to_string);
    for line in answer.lines() {
        let line = line.trim();
        if line.contains(" ASN:") && line.split_once(") \"").is_some_and(|(number, _)| number.parse::<u32>().is_ok()) {
            (name, folder) = (quoted(line), None);
        } else if line.starts_with("bundle path=") {
            folder = quoted(line).map(PathBuf::from);
        } else if line.contains("type=\"Foreground\"") {
            if let (Some(name), Some(folder)) = (name.take().filter(|name| showable(name)), folder.take()) {
                apps.push((name, folder));
            }
        }
    }
    apps
}

/// Open apps first, then by name. Of two with one name, the open one counts.
#[cfg(any(target_os = "macos", test))]
fn together(mut apps: Vec<App>, open: Vec<(String, PathBuf)>) -> Vec<App> {
    let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let places: Vec<PathBuf> = apps.iter().map(|app| real(&app.path)).collect();
    for (shown, path) in open {
        let place = real(&path);
        if let Some(at) = places.iter().position(|known| *known == place) {
            apps[at].running = true;
            apps[at].shown = Some(shown).filter(|shown| *shown != apps[at].name);
        } else if let Some(name) = app_name(&path).filter(|_| !path.to_string_lossy().contains(".app/")) {
            apps.push(App { name, running: true, path, shown: Some(shown) });
        }
    }
    apps.sort_by_cached_key(|app| (!app.running, app.name.to_lowercase()));
    let mut names = std::collections::BTreeSet::new();
    apps.retain(|app| names.insert(app.name.to_lowercase()));
    apps
}

fn same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

/// The names an app gives itself. "Visual Studio Code" calls itself "Code".
fn own_names(path: &Path) -> Vec<String> {
    let file = path.join("Contents/Info.plist");
    ["CFBundleDisplayName", "CFBundleName"].iter().filter_map(|key| {
        let out = Command::new("/usr/bin/plutil").args(["-extract", key, "raw", "-o", "-"]).arg(&file).output().ok()?;
        let name = String::from_utf8(out.stdout).ok()?.trim().to_string();
        (out.status.success() && showable(&name)).then_some(name)
    }).collect()
}

/// Whether the description of the app holds this name anywhere, before a program reads it.
fn mentions(path: &Path, name: &str) -> bool {
    let file = path.join("Contents/Info.plist");
    if !file.metadata().is_ok_and(|meta| meta.is_file() && meta.len() < 1_000_000) {
        return false;
    }
    let wide: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let text = fs::read(file).unwrap_or_default();
    [name.as_bytes(), &wide].iter().any(|name| text.windows(name.len()).any(|part| part.eq_ignore_ascii_case(name)))
}

/// The app a person means. A name from Eva's own list can hold any character; `plain` says
/// whether a name that is not in the list may be repeated in an answer.
pub(super) fn choose(name: &str, plain: bool, apps: Option<&[App]>) -> Result<Target, Cause> {
    let Some(apps) = apps else {
        let only = || Target { name: name.into(), selector: name.into(), names: vec![name.into()] };
        return if plain { Ok(only()) } else { Err(BAD.into()) };
    };
    let called = |app: &&App| same(&app.name, name) || app.shown.as_deref().is_some_and(|shown| same(shown, name));
    let calls_itself = |app: &&App| mentions(&app.path, name) && own_names(&app.path).iter().any(|own| same(own, name));
    let app = apps.iter().find(called).or_else(|| if plain { apps.iter().find(calls_itself) } else { None });
    let Some(app) = app else {
        return Err(if plain { Cause::NoApp(name.into()) } else { BAD.into() });
    };
    let mut names = own_names(&app.path);
    names.extend(app.shown.clone());
    names.push(app.name.clone());
    Ok(Target { name: app.name.clone(), selector: app.path.to_string_lossy().into_owned(), names })
}

#[cfg(test)]
#[path = "apps_tests.rs"]
mod tests;

//! What no agent ever touches: Eva's own folder and address, a whole disk, a home folder and the
//! system. These steps are refused in every mode, so the checks follow links and relative paths.
use std::ops::RangeInclusive;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{OnceLock, RwLock};

/// The port this Eva listens on, or 0. A command that reaches it could answer Eva's own questions.
static OWN_PORT: AtomicU16 = AtomicU16::new(0);
/// The ports on which the Evas of other computers are opened here, for the person alone.
static OTHER_EVAS: OnceLock<RangeInclusive<u16>> = OnceLock::new();
/// Where this Eva keeps its data, next to the usual place.
static OWN_FOLDERS: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());
/// The folders in there with the files that the person sent in a chat of this program.
static SENT: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());
/// Configured credential/key file paths that always require approval to read or change.
static SECRET_FILES: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());
static HAS_SECRET_FILES: AtomicBool = AtomicBool::new(false);

/// The name of Eva's folder in a home folder.
const FOLDER: &str = ".eva-runtime";
/// The beginning of the short name that Windows gives it. A number follows.
const SHORT: &str = "eva-ru~";
/// Parts of Eva's folder that hold the work of agents, not Eva's settings, keys or saved chats.
const SHARED: &[&str] = &["worktrees", "workspaces", "skills", "kit-skills", "kits", "artifacts", "chat-files"];

pub fn serving(port: u16) {
    OWN_PORT.store(port, Ordering::Relaxed);
}

/// Tell the checks which ports lead to the Evas of other computers.
pub fn opens_other_evas_on(ports: RangeInclusive<u16>) {
    let _ = OTHER_EVAS.set(ports);
}

/// Tell the checks where the running Eva keeps its settings, keys and database.
pub fn keeps_data_in(folder: &Path) {
    let mut own = OWN_FOLDERS.write().unwrap_or_else(|p| p.into_inner());
    let folder = of_this_system(folder.to_path_buf());
    if !own.contains(&folder) {
        own.push(folder);
    }
}

pub(crate) fn has_protected_secret_files() -> bool {
    HAS_SECRET_FILES.load(Ordering::Relaxed)
}

/// Register a configured key or service account file so commands and tools that read it ask.
pub fn protect_secret_file(path: &Path) {
    if path.as_os_str().is_empty() {
        return;
    }
    let abs = of_this_system(crate::judge::resolve_secret_path(path));
    let mut files = SECRET_FILES.write().unwrap_or_else(|p| p.into_inner());
    for candidate in [Some(crate::judge::normalize(&abs)), real(&abs, None).map(of_this_system)].into_iter().flatten() {
        if !files.contains(&candidate) {
            files.push(candidate);
        }
    }
    HAS_SECRET_FILES.store(true, Ordering::Relaxed);
}

/// Local path inside a `file://` (or `file:/`) URL on this computer, or `None` for other hosts.
pub(crate) fn file_url_path(text: &str) -> Option<String> {
    let rest = text.get(..5).filter(|s| s.eq_ignore_ascii_case("file:")).map(|_| &text[5..])?;
    let raw = if let Some(after) = rest.strip_prefix("//") {
        let (host, path) = after.split_once('/')?;
        (host.is_empty() || host.eq_ignore_ascii_case("localhost")).then(|| format!("/{path}"))?
    } else {
        rest.starts_with('/').then(|| rest.to_string())?
    };
    // A canonical Windows drive can include //?/ before its letter.
    // That question mark belongs to the path, before any URL query.
    let raw = raw.strip_prefix("//?/").filter(|p| has_drive(p)).unwrap_or(&raw);
    let raw = raw.split(['?', '#']).next().unwrap_or(raw);
    let hex = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    let (bytes, mut out, mut i) = (raw.as_bytes(), Vec::with_capacity(raw.len()), 0);
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let decoded = String::from_utf8(out).unwrap_or_else(|_| raw.to_string());
    Some(decoded.strip_prefix('/').filter(|r| has_drive(r)).unwrap_or(&decoded).to_string())
}

#[cfg(unix)]
fn file_id(path: &Path, project: Option<&Path>) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    leads_elsewhere(path, project).is_none().then(|| std::fs::metadata(path).ok()).flatten().filter(|m| m.is_file()).map(|m| (m.dev(), m.ino()))
}

/// Whether `name` is a legacy Windows reserved DOS device name (e.g. `CON`, `NUL`, `COM1`, `LPT1`).
#[cfg(windows)]
fn is_windows_device_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let before_stream = lower.split(':').next().unwrap_or("");
    let stem = before_stream.split('.').next().unwrap_or("").trim_end();
    matches!(stem, "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || stem
            .strip_prefix("com")
            .or_else(|| stem.strip_prefix("lpt"))
            .is_some_and(|n| matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{00b9}" | "\u{00b2}" | "\u{00b3}"))
}

/// Whether `path` targets a Windows device namespace, verbatim non-disk/non-UNC object, physical
/// disk, URL, or legacy DOS device name that must never be probed.
#[cfg(windows)]
fn is_windows_device_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    let slash = raw.replace('\\', "/");
    if raw.is_empty() || slash.contains("://") || is_disk(&raw) {
        return true;
    }
    let mut comps = path.components();
    if let Some(Component::Prefix(prefix)) = comps.next() {
        if matches!(prefix.kind(), Prefix::DeviceNS(_) | Prefix::Verbatim(_)) {
            return true;
        }
    }
    path.components().any(|c| match c {
        Component::Normal(part) => is_windows_device_name(&part.to_string_lossy()),
        _ => false,
    })
}

/// Whether `path` names a rooted local disk path safe to probe on Windows (never a network
/// share/UNC, device namespace, physical disk, URL, drive-relative path, or DOS device name).
#[cfg(windows)]
fn is_safe_local_windows_path(path: &Path) -> bool {
    if is_windows_device_path(path) {
        return false;
    }
    let mut comps = path.components();
    matches!(
        (comps.next(), comps.next()),
        (Some(Component::Prefix(prefix)), Some(Component::RootDir))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    )
}

#[cfg(windows)]
fn file_id(path: &Path, project: Option<&Path>) -> Option<(u64, u64)> {
    if !is_safe_local_windows_path(path) || leads_elsewhere(path, project).is_some() {
        return None;
    }
    let direct = windows_file_identity(path).filter(|id| id.is_file).map(|id| (id.dev, id.ino));
    if direct.is_some() {
        return direct;
    }
    let target = real(path, project)?;
    if !is_safe_local_windows_path(&target) || leads_elsewhere(&target, project).is_some() {
        return None;
    }
    windows_file_identity(&target).filter(|id| id.is_file).map(|id| (id.dev, id.ino))
}

#[cfg(not(any(unix, windows)))]
fn file_id(_path: &Path, _project: Option<&Path>) -> Option<(u64, u64)> {
    None
}

fn path_forms(path: &Path, project: Option<&Path>) -> [Option<Vec<String>>; 2] {
    let path = of_this_system(path.to_path_buf());
    [Some(names(&crate::judge::normalize(&path))), real(&path, project).map(|p| names(&of_this_system(p)))]
}

fn any_match(path: &Path, project: Option<&Path>, targets: &[PathBuf], check: impl Fn(&[String], &[String]) -> bool) -> bool {
    let forms = path_forms(path, project);
    targets.iter().any(|target| {
        let target = path_forms(target, None);
        forms.iter().flatten().any(|a| target.iter().flatten().any(|b| check(a, b)))
    })
}

fn is_ancestor(dir: &[String], target: &[String]) -> bool {
    !dir.is_empty() && target.len() > dir.len() && target.starts_with(dir)
}

/// Whether a resolved path matches (or links to) a registered secret file, or (with
/// `include_children`) is an ancestor folder holding one.
pub(crate) fn matches_secret(path: &Path, project: Option<&Path>, include_children: bool) -> bool {
    if !has_protected_secret_files() {
        return false;
    }
    let known = SECRET_FILES.read().unwrap_or_else(|p| p.into_inner());
    any_match(path, project, &known, |a, b| a == b || include_children && is_ancestor(a, b))
        || file_id(path, project).is_some_and(|id| known.iter().any(|s| file_id(s, None) == Some(id)))
}

fn parts_fit(pat: &[String], target: &[String], bash: bool) -> bool {
    if pat.iter().filter(|p| p.as_str() == "**").count() > 2 {
        let before = pat.iter().take_while(|p| p.as_str() != "**").count();
        return target.len() >= before && parts_fit(&pat[..before], &target[..before], bash);
    }
    match pat.split_first() {
        None => target.is_empty(),
        Some((p, rest)) if p.as_str() == "**" => (0..=target.len()).any(|skip| parts_fit(rest, &target[skip..], bash)),
        Some((p, rest)) => target.split_first().is_some_and(|(t, t_rest)| {
            !(bash && t.starts_with('.') && !p.starts_with('.')) && (p == t || is_pattern(p) && fits(p, t)) && parts_fit(rest, t_rest, bash)
        }),
    }
}

/// Whether a path pattern (with `*`, `?`, `[…]`, `{…}` or `**`) can match a registered secret file.
pub(crate) fn pattern_matches_secret_file(pattern: &Path, project: Option<&Path>, bash: bool) -> bool {
    has_protected_secret_files()
        && any_match(pattern, project, &SECRET_FILES.read().unwrap_or_else(|p| p.into_inner()), |p, t| parts_fit(p, t, bash))
}

/// Tell the checks where a chat keeps the files that the person sent in it. The model is told where
/// they are, so that its commands can use them.
pub fn sent_in_chat(folder: &Path) {
    let mut sent = SENT.write().unwrap_or_else(|p| p.into_inner());
    for folder in [Some(folder.to_path_buf()), folder.canonicalize().ok()].into_iter().flatten() {
        if !sent.contains(&folder) {
            sent.push(folder);
        }
    }
}

fn was_sent(path: &[String]) -> bool {
    SENT.read().unwrap_or_else(|p| p.into_inner()).iter().any(|folder| below(path, folder).is_some_and(|rest| !leads_back(rest)))
}

/// The same for a path as it is written.
pub(crate) fn is_sent(path: &Path) -> bool {
    was_sent(&names(&crate::judge::normalize(path)))
}

/// The person's home folder.
pub(crate) fn home_dir() -> PathBuf {
    let set = |name| std::env::var_os(name).filter(|dir| !dir.is_empty()).map(PathBuf::from);
    of_this_system(set("HOME").or_else(|| set("USERPROFILE")).unwrap_or_else(|| PathBuf::from(".")))
}

fn of_this_system(folder: PathBuf) -> PathBuf {
    if cfg!(windows) { with_drive(folder) } else { folder }
}

/// Git Bash writes a folder as `/c/Users/name`, which is no whole path for Windows.
fn with_drive(folder: PathBuf) -> PathBuf {
    let of_bash = folder.to_str().filter(|text| text.starts_with('/')).and_then(|text| on_drive(text, true));
    of_bash.map_or(folder, PathBuf::from)
}

/// Eva's own folder, with its settings, sign-in keys and database.
pub(crate) fn eva_folder() -> PathBuf {
    match std::env::var_os("EVA_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => of_this_system(PathBuf::from(dir)),
        None => home_dir().join(FOLDER),
    }
}

fn normalized_root(folder: &Path) -> Option<PathBuf> {
    (folder.is_absolute() && folder.components().any(|c| c == Component::ParentDir))
        .then(|| crate::judge::normalize(folder))
}

fn own_folders() -> Vec<PathBuf> {
    let mut all = OWN_FOLDERS.read().unwrap_or_else(|p| p.into_inner()).clone();
    all.push(eva_folder());
    // An environment path may contain a parent component. Keep the original
    // spelling too, since resolving a link before ".." may give a different path.
    for index in 0..all.len() {
        if let Some(clean) = normalized_root(&all[index]) {
            if !all.contains(&clean) {
                all.push(clean);
            }
        }
    }
    all
}

/// What a variable holds that leads to a home folder, the system or Eva's folder. Its name is in
/// capital letters.
pub(crate) fn variable(name: &str) -> Option<String> {
    let home = || home_dir().to_string_lossy().into_owned();
    Some(match name {
        "HOME" | "USERPROFILE" => home(),
        "EVA_HOME" => eva_folder().to_string_lossy().into_owned(),
        "HOMEDRIVE" => home().get(..2).filter(|drive| has_drive(drive)).unwrap_or("C:").into(),
        "HOMEPATH" => home().split_once(':').map_or_else(home, |(_, path)| path.into()),
        "SYSTEMDRIVE" => "C:".into(),
        "SYSTEMROOT" | "WINDIR" => "C:/Windows".into(),
        "PROGRAMFILES" => "C:/Program Files".into(),
        "PROGRAMFILES(X86)" => "C:/Program Files (x86)".into(),
        "PROGRAMDATA" | "ALLUSERSPROFILE" => "C:/ProgramData".into(),
        _ => return None,
    })
}

/// A name without what Windows leaves out: `name.`, `name ` and `name::$DATA` are all `name`.
pub(crate) fn plain_name(name: &str) -> &str {
    let end = ["::", ":$"].iter().filter_map(|mark| name.find(mark)).min().unwrap_or(name.len());
    match name[..end].trim_end_matches(['.', ' ']) {
        "" => name,
        plain => plain,
    }
}

/// `C:` for `\\?\C:` and `\\name\share` for `\\?\UNC\name\share`: Windows answers with the long form when
/// it is asked where something really is.
pub(crate) fn short_prefix(prefix: Prefix) -> Option<String> {
    match prefix {
        Prefix::VerbatimDisk(drive) => Some(format!("{}:", char::from(drive))),
        Prefix::VerbatimUNC(computer, share) => Some(format!(r"\\{}\{}", computer.to_string_lossy(), share.to_string_lossy())),
        _ => None,
    }
}

/// The names of a path in lower case. Some disks do not tell `A` from `a`.
fn names(path: &Path) -> Vec<String> {
    path.components()
        .filter(|c| !matches!(c, Component::CurDir))
        .map(|c| match c {
            Component::Prefix(prefix) => short_prefix(prefix.kind()).unwrap_or_else(|| prefix.as_os_str().to_string_lossy().into_owned()).to_lowercase(),
            Component::Normal(name) if cfg!(windows) => {
                let name = name.to_string_lossy().to_lowercase();
                // Only the exact name of a part that agents work in opens it to them.
                Some(plain_name(&name)).filter(|plain| !SHARED.contains(plain)).unwrap_or(&name).to_string()
            }
            c => c.as_os_str().to_string_lossy().to_lowercase(),
        })
        .collect()
}

/// Whether text begins with a drive of Windows: `C:`, `C:/folder` or `C:\folder`.
pub(crate) fn has_drive(text: &str) -> bool {
    let mut signs = text.chars();
    signs.next().is_some_and(|c| c.is_ascii_alphabetic()) && signs.next() == Some(':') && matches!(signs.next(), None | Some('/' | '\\'))
}

/// A path on a drive of Windows as `C:/folder`, however it is written: `C:\folder`, `\\?\C:\folder`,
/// `\\localhost\c$\folder`, or as a shell writes it there. Git Bash has `/c/folder`, the Linux part
/// of Windows `/mnt/c/folder` and Cygwin `/cygdrive/c/folder`. Without `letters`, `/c/folder` is a
/// folder like any other. A `..` stays, because a link may stand before it.
pub(crate) fn on_drive(written: &str, letters: bool) -> Option<String> {
    let text = written.replace('\\', "/");
    if has_drive(&text) {
        return Some(format!("{}/{}", &text[..2], text[2..].trim_start_matches('/')));
    }
    if let Some(rest) = text.strip_prefix("//").filter(|rest| !rest.starts_with('/')) {
        let (computer, rest) = rest.split_once('/')?;
        if matches!(computer, "?" | ".") {
            return match rest.get(..4) {
                Some(unc) if unc.eq_ignore_ascii_case("unc/") => on_drive(&format!("//{}", &rest[4..]), false),
                _ => on_drive(rest, false),
            };
        }
        let (share, folder) = rest.split_once('/').unwrap_or((rest, ""));
        let drive = share.strip_suffix('$').filter(|drive| is_letter(drive) && is_this_computer(computer))?;
        return Some(format!("{drive}:/{folder}"));
    }
    let parts: Vec<&str> = text.strip_prefix('/')?.split('/').filter(|part| !matches!(*part, "" | ".")).collect();
    // Where the path stands after each part, and the last part at which that is the drive itself.
    let (mut at, mut found) = (Vec::new(), None);
    for (i, part) in parts.iter().enumerate() {
        if *part == ".." {
            at.pop();
        } else {
            at.push(*part);
        }
        let drive = match at[..] {
            ["mnt" | "cygdrive", drive] | ["proc", "cygdrive", drive] => Some(drive),
            [drive] if letters => Some(drive),
            _ => None,
        };
        match drive.filter(|drive| is_letter(drive)) {
            Some(drive) => found = Some((drive, i + 1)),
            None if at.len() < 2 => found = None,
            None => {}
        }
    }
    found.map(|(drive, from)| format!("{drive}:/{}", parts[from..].join("/")))
}

fn is_letter(text: &str) -> bool {
    text.len() == 1 && text.starts_with(|c: char| c.is_ascii_alphabetic())
}

/// Whether a network name is this computer itself.
fn is_this_computer(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    matches!(name.as_str(), "localhost" | "::1" | "[::1]" | "--1.ipv6-literal.net")
        || name.starts_with("127.")
        || std::env::var("COMPUTERNAME").is_ok_and(|own| own.eq_ignore_ascii_case(&name))
}

/// The rest of `path` below `folder`, by its names alone.
fn below<'a>(path: &'a [String], folder: &Path) -> Option<&'a [String]> {
    path.strip_prefix(names(folder).as_slice())
}

/// The same as a path. Windows does not tell `A` from `a`.
pub(crate) fn rest_below(path: &Path, folder: &Path) -> Option<PathBuf> {
    if !cfg!(windows) {
        return path.strip_prefix(folder).ok().map(Path::to_path_buf);
    }
    let parts = names(path);
    let rest = below(&parts, folder)?.len();
    Some(path.components().skip(parts.len() - rest).collect())
}

fn is_shared(rest: &[String]) -> bool {
    rest.first().is_some_and(|first| SHARED.contains(&first.as_str())) && !leads_back(rest)
}

/// Whether a path can lead out of its folder again. On Windows `.. ` with a blank does.
fn leads_back(rest: &[String]) -> bool {
    rest.iter().any(|name| name.trim_matches(['.', ' ']).is_empty())
}

pub(crate) fn is_pattern(name: &str) -> bool {
    name.contains(['*', '?', '[', '{'])
}

/// Whether a pattern of a shell can stand for this name.
pub(crate) fn fits(pattern: &str, name: &str) -> bool {
    if let Some((before, (list, after))) = pattern.split_once('{').and_then(|(before, rest)| Some((before, rest.split_once('}')?))) {
        // More lists than anybody writes: take it that one of them fits.
        return pattern.matches('{').count() > 4 || list.split(',').any(|one| fits(&format!("{before}{one}{after}"), name));
    }
    let (pattern, name): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    // One sign of the pattern at `p`: how long it is there, when it stands for `c`.
    let one = |p: usize, c: char| match pattern.get(p)? {
        '?' => Some(1),
        '[' => match pattern[p + 1..].iter().skip(1).position(|c| *c == ']') {
            Some(end) => {
                let not = matches!(pattern[p + 1], '!' | '^');
                let signs = &pattern[p + 1 + usize::from(not)..p + 2 + end];
                let range = signs.windows(3).any(|w| w[1] == '-' && w[0] <= c && c <= w[2]);
                ((range || signs.contains(&c)) != not).then_some(end + 3)
            }
            None => (c == '[').then_some(1),
        },
        sign => (*sign == c).then_some(1),
    };
    let (mut p, mut n, mut star) = (0, 0, None);
    while n < name.len() {
        if pattern.get(p) == Some(&'*') {
            star = Some((p + 1, n));
            p += 1;
        } else if let Some(length) = one(p, name[n]) {
            p += length;
            n += 1;
        } else if let Some((after, from)) = star {
            star = Some((after, from + 1));
            (p, n) = (after, from + 1);
        } else {
            return false;
        }
    }
    pattern[p.min(pattern.len())..].iter().all(|c| *c == '*')
}

/// Whether a name in a command stands for `name`, as itself, as a pattern or as the short name that
/// Windows gives Eva's folder. A `*` in front does not stand for a dot, except in a pattern that
/// means Eva.
fn stands_for(written: &str, name: &str) -> bool {
    let short = |name: &str| name == FOLDER && written.starts_with(SHORT);
    let hidden = name.starts_with('.') && written.starts_with(['*', '?']) && !written.contains("eva");
    written == name || short(name) || is_pattern(written) && !hidden && (fits(written, name) || name == FOLDER && fits(written, "eva-ru~1"))
}

/// Whether a name can only mean Eva's folder: it is no pattern such as `.*`, which means others too.
fn is_meant(written: &str) -> bool {
    // `.[!.]*` names nothing, `.[e]va*` does.
    let mut in_brackets = false;
    let names = written.chars().any(|c| {
        in_brackets = c == '[' || in_brackets && c != ']';
        !in_brackets && c.is_alphanumeric()
    });
    !is_pattern(written) || names
}

/// Whether a path leads into this folder of Eva and there to more than the work of agents.
fn leads_into(path: &[String], folder: &Path) -> bool {
    let own = names(folder);
    if path.len() < own.len() || !path.iter().zip(&own).all(|(written, name)| stands_for(written, name)) {
        return false;
    }
    let (above, rest) = path.split_at(own.len());
    // `ls ~/.*` and `cat ~/.*/README.md` do not mean Eva, `cat ~/.*/api.token` reads her key.
    let there = || !rest.is_empty() && (rest.iter().any(|name| is_pattern(name)) || folder.join(rest.iter().collect::<PathBuf>()).exists());
    !is_shared(rest) && (above.iter().zip(&own).all(|(written, name)| written == name || is_meant(written)) || there())
}

/// Whether a path holds the usual name of Eva's folder, whoever it belongs to.
fn names_folder(path: &[String]) -> bool {
    path.iter().position(|name| is_meant(name) && stands_for(plain_name(name), FOLDER)).is_some_and(|at| !is_shared(&path[at + 1..]))
}

/// The same for text with a part that Eva does not know, such as `$X/.eva-runtime/eva.db`.
pub(crate) fn is_named_in(text: &str) -> bool {
    names_folder(&names(&crate::judge::normalize(Path::new(&text.replace('\\', "/")))))
}

/// The other computer that a Windows path names, as `\\name\folder` and `//name/folder` do.
fn computer(path: &Path) -> Option<String> {
    let Some(Component::Prefix(prefix)) = path.components().next() else { return None };
    let named = |name: &std::ffi::OsStr| Some(name.to_string_lossy().to_lowercase());
    match prefix.kind() {
        // `//?/C:/folder` is on this one.
        Prefix::UNC(name, share) if name == "?" && !share.eq_ignore_ascii_case("unc") => None,
        Prefix::UNC(name, _) | Prefix::VerbatimUNC(name, _) => named(name),
        Prefix::DeviceNS(name) if name.eq_ignore_ascii_case("unc") => named(name),
        _ => None,
    }
}

/// Whether only another computer can say what is at this path. Windows would ask that computer over
/// the network, for up to 22 seconds, and may offer it the person's sign-in. A step is judged before
/// anybody said yes to it, so Eva must not ask. The part of a web address after its `:` is such a
/// path too. The computer that holds the project or Eva's own folder may be asked.
pub(crate) fn is_elsewhere(path: &Path, project: Option<&Path>) -> bool {
    computer(path).is_some_and(|name| {
        // A letter of a drive or a link can stand for a folder of that computer too.
        let here = |known: &Path| computer(known).or_else(|| computer(&known.canonicalize().ok()?)).as_ref() == Some(&name);
        !project.is_some_and(here) && !own_folders().iter().any(|own| here(own))
    })
}

/// The place on another computer that a path leads to, by its own name or by a link in it. Windows
/// asks that computer as soon as a link is followed.
pub(crate) fn leads_elsewhere(path: &Path, project: Option<&Path>) -> Option<PathBuf> {
    fn follow(path: &Path, project: Option<&Path>, links: usize) -> Option<PathBuf> {
        if is_elsewhere(path, project) {
            return Some(path.to_path_buf());
        }
        if !cfg!(windows) || links == 0 {
            return None;
        }
        #[cfg(windows)]
        if is_windows_device_path(path) {
            return None;
        }
        let mut parts: Vec<&Path> = path.ancestors().collect();
        parts.reverse();
        parts.into_iter().find_map(|part| follow(&part.parent()?.join(part.read_link().ok()?), project, links - 1))
    }
    follow(path, project, 8)
}

/// Where a path really is on this disk, with links followed as far as it exists (including
/// bounded dangling links so missing files created later stay matched).
pub(crate) fn real(path: &Path, project: Option<&Path>) -> Option<PathBuf> {
    let mut cur = path.to_path_buf();
    for step in 0..=8 {
        if leads_elsewhere(&cur, project).is_some() {
            return None;
        }
        #[cfg(windows)]
        if is_windows_device_path(&cur) {
            return None;
        }
        // From the top down: below a folder that is not there nothing has to be looked up.
        let mut parts: Vec<&Path> = cur.ancestors().filter(|part| !part.as_os_str().is_empty()).collect();
        parts.reverse();
        let (there, found) = parts.into_iter().map_while(|part| Some((part, part.canonicalize().ok()?))).last()?;
        cur = cur.strip_prefix(there).map_or_else(|_| found.clone(), |rest| crate::judge::normalize(&found.join(rest)));
        if step == 8 || cur.exists() {
            return Some(cur);
        }
        let Some((link, target)) = cur.ancestors().find_map(|p| Some((p, p.read_link().ok()?))) else {
            return Some(cur);
        };
        let resolved = if target.is_absolute() { target } else { link.parent()?.join(target) };
        cur = match cur.strip_prefix(link) {
            Ok(rest) if !rest.as_os_str().is_empty() => resolved.join(rest),
            _ => resolved,
        };
    }
    Some(cur)
}

/// Whether a path leads into Eva's own folder: by its name, by a link, or by `..` after a link.
/// `written` is the path before its `..` were worked out. A project may hold a folder of the usual
/// name.
pub(crate) fn is_own_path(written: &Path, project: Option<&Path>) -> bool {
    let parts = names(&crate::judge::normalize(written));
    let folders = own_folders();
    let sent = was_sent(&parts);
    let in_project = project.is_some_and(|project| below(&parts, project).is_some());
    if !sent && (folders.iter().any(|own| leads_into(&parts, own)) || !in_project && names_folder(&parts)) {
        return true;
    }
    let Some(real) = real(written, project).map(|path| names(&path)) else { return false };
    let hers = folders.iter().filter_map(|own| own.canonicalize().ok()).any(|own| below(&real, &own).is_some_and(|rest| !is_shared(rest)));
    hers && !was_sent(&real)
}

/// Whether a folder holds Eva's own folder somewhere inside, so that a search through all of it
/// reads Eva's keys as well.
pub(crate) fn holds_own_folder(folder: &Path) -> bool {
    any_match(folder, None, &own_folders(), is_ancestor)
}

/// Whether a piece of program text names Eva's folder, its socket or its address, or sets or reads
/// where the folder is.
pub(crate) fn text_reaches_eva(text: &str) -> bool {
    text.contains("EVA_HOME") || text_names_eva(text)
}

/// The same without the name of the variable, unless `cmd` or PowerShell reads it.
pub(crate) fn text_names_eva(text: &str) -> bool {
    // On Windows a program can write the same folder with `/`, `\` or `\\`.
    let plain = |text: &str| if cfg!(windows) { text.to_lowercase().replace("\\\\", "/").replace('\\', "/") } else { text.to_lowercase() };
    let lower = plain(text);
    let written = |path: PathBuf| plain(&path.to_string_lossy());
    let sent: Vec<String> = SENT.read().unwrap_or_else(|p| p.into_inner()).iter().cloned().map(written).collect();
    let folders = own_folders();
    // Below the home folder: `expanduser('~/folder')`, and code that a shell writes `$HOME` into.
    let from_home: Vec<String> = folders
        .iter()
        .filter_map(|own| rest_below(own, &home_dir()).map(written).filter(|rest| !rest.is_empty()))
        .flat_map(|rest| ["~", "$home", "${home}", "$userprofile", "${userprofile}", "$env:userprofile", "%userprofile%"].map(|home| format!("{home}/{rest}")))
        .collect();
    let goes_on = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    folders.into_iter().map(written).chain([FOLDER.to_string(), SHORT.to_string()]).filter(|own| own.len() > 1).chain(from_home.iter().cloned()).any(|own| {
        lower.match_indices(&own).any(|(at, found)| {
            // `~/.evaluation` is not `~/.eva`.
            if from_home.contains(&own) && lower[at + found.len()..].starts_with(goes_on) {
                return false;
            }
            // The rest of the path. It may hold spaces, and a way back in it leads anywhere. Windows
            // takes `.. ` for one too.
            let ends = ['\'', '"', '`', '\n', ',', ';', '|', '<', '>'];
            let after = |text: &str, from: usize| text[from..].trim_start_matches(|c: char| own == SHORT && c.is_ascii_digit()).to_string();
            let path = after(lower[at..].split(ends).next().unwrap_or_default(), found.len());
            let inside = path.trim_start_matches(['/', '\\']);
            let of_a_chat = sent.iter().any(|folder| {
                folder.find(&own).is_some_and(|from| path.strip_prefix(&after(folder, from + own.len())).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '\\', ' ', ')'])))
            });
            path.split(['/', '\\']).any(|part| part.trim_end() == "..") || !of_a_chat && !SHARED.iter().any(|name| inside.starts_with(name))
        })
    }) || ["%eva_home", "env:eva_home"].iter().any(|name| lower.contains(name))
        || reaches_address(text)
}

/// Commands of `eva` that can change her. For each: whether it only shows something without another
/// word, and the words with which it only shows something. Any other word asks, also a new one.
const GROUPS: &[(&str, bool, &[&str])] = &[
    ("accounts", true, &["list", "check"]),
    ("agents", true, &["list", "show"]),
    ("batteries", true, &["show", "try"]),
    ("chatgpt", true, &["list", "models"]),
    ("connect", false, &[]),
    ("engines", true, &["list", "plan", "check-updates"]),
    ("factory", true, &["list", "show", "runs"]),
    ("forget", false, &[]),
    ("freehand", true, &["status"]),
    ("import", true, &["list"]),
    ("judge", true, &["last"]),
    ("lanes", true, &["list"]),
    // Lowering it is free.
    ("level", true, &["safe"]),
    ("login", false, &[]),
    ("logout", false, &[]),
    ("machines", true, &["list", "check", "forwards", "agents"]),
    ("mcp", true, &[]),
    ("messaging", false, &[]),
    ("models", true, &["list", "menu"]),
    ("native", true, &["list"]),
    ("packs", true, &["list", "show", "plan"]),
    ("phone", false, &["status"]),
    ("plugins", true, &["list", "catalogue", "tools", "test"]),
    ("preset", true, &["list", "export"]),
    ("project", true, &["list"]),
    ("route", true, &[]),
    ("routines", true, &["list", "show", "runs"]),
    ("serve", false, &["status", "logs"]),
    ("service", true, &["status", "logs"]),
    ("settings", true, &["show"]),
    ("setup", false, &[]),
    ("shortcut", false, &[]),
    ("stop", false, &[]),
    ("trust", true, &["list", "show"]),
    ("update", false, &[]),
    ("voice", true, &["measure"]),
];

const OTHER: &str = "other-eva";
const INTRODUCE: &str = "--introduce";

/// Commands of `eva` that only show something without changing anything.
/// Any unknown word, variable, glob or further word is refused.
pub(crate) fn eva_only_reads(words: &[Option<&str>]) -> bool {
    let Some(all) = words.iter().copied().collect::<Option<Vec<&str>>>() else { return false };
    let plain = |word: &str| !word.is_empty() && !word.starts_with('-') && word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if !all.contains(&"--") {
        match all.as_slice() {
            ["--version" | "-V" | "--help" | "-h" | "version" | "help"] => return true,
            ["help", topic] if plain(topic) => return true,
            [group, "--help" | "-h"] if plain(group) => return true,
            [group, sub, "--help" | "-h"] if plain(group) && plain(sub) => return true,
            _ => {}
        }
    }
    let shown: Vec<&str> = all.into_iter().filter(|word| *word != "--json").collect();
    if let ["batteries", "show", names @ ..] = shown.as_slice() {
        return names.iter().all(|word| plain(word));
    }
    matches!(
        shown.as_slice(),
        ["status" | "today" | "overview" | "doctor" | "hardware" | "sessions" | "level" | "judge" | "trust" | "settings"]
            | ["judge", "last"]
            | ["lanes", "default"]
            | ["trust", "list" | "show"]
            | ["settings", "show"]
            | ["doctor", "computers"]
            | ["service" | "serve", "status"]
            | ["routines" | "sessions" | "models" | "agents" | "project" | "lanes" | "plugins" | "accounts" | "machines" | "packs" | "preset" | "native", "list"]
    )
}

/// Whether `eva` with these words can change her. A word is `None` when its text is not known.
pub(crate) fn changes_eva(words: &[Option<&str>]) -> bool {
    let has = |flags: &[&str]| words.iter().flatten().any(|word| flags.contains(word));
    if has(&["--help", "-h", "--dry-run"]) {
        return false;
    }
    let mut acts = words.iter().filter(|word| word.is_none_or(|word| !word.starts_with('-')));
    let Some(group) = acts.next().copied().flatten() else { return false };
    if group == "update" {
        return !has(&["--check", "--json"]);
    }
    if group == "doctor" {
        return has(&["--fix"]);
    }
    if group == "sessions" {
        return has(&["--clean"]);
    }
    if group == OTHER {
        // It only answers another Eva, or adds a key that lets a computer in.
        return has(&[INTRODUCE]) || words.contains(&None);
    }
    if group == "login" {
        return acts.next().is_some() || !has(&["--list"]);
    }
    let Some((_, shows, looks)) = GROUPS.iter().find(|(name, ..)| *name == group) else { return false };
    match acts.next() {
        None => !shows,
        Some(Some("languages")) if group == "voice" => acts.next().is_some(),
        Some(act) => act.is_none_or(|act| !looks.contains(&act)),
    }
}

/// Whether code calls something that starts a program: `os.system(…)`, `execSync(…)`, `system "…"`.
/// The word alone is not enough: people write about systems and about executing.
fn starts_a_program(program: &str, code: &str) -> bool {
    let bare = matches!(program, "perl" | "ruby" | "php");
    let has = |words: &[&str]| words.iter().any(|word| code.contains(word));
    if has(&["subprocess", "child_process", "os.execute(", "do shell script"]) || bare && has(&["`", "qx", "%x"]) {
        return true;
    }
    ["system", "exec", "spawn", "popen", "Popen", "Command"].iter().any(|name| {
        code.match_indices(name).any(|(at, _)| {
            let rest = &code[at + name.len()..];
            let end = rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
            // `execSync`, `spawnlp`, but not `systems` or `execute`.
            let more = &rest[..rest.len() - end.len()];
            let is_name = more.is_empty() || matches!(*name, "exec" | "spawn" | "popen") && !more.starts_with("ut");
            is_name && (end.starts_with('(') || bare && end.trim_start().starts_with(['"', '\'', 'q']))
        })
    })
}

/// Whether code for an interpreter starts a program and also names a command that can change Eva, as
/// one text or as a list of words: `eva level turbo`, `['eva', 'level', 'turbo']`. The two may have
/// nothing to do with each other.
pub(crate) fn code_may_change_eva(program: &str, text: &str) -> bool {
    starts_a_program(program, text) && names_a_change(text)
}

/// Files in Eva's folder that say what she may do, or that hold her keys and her memory.
const RULING: [&str; 9] = [
    "judge.json", "work-level.json", "secrets.env", "api.token", "eva.toml", "eva.db",
    "settings.toml", "full-access.json", "trusted-folders.json",
];

/// Whether a script names Eva's folder, or a command that changes her. The name of the variable alone
/// is no sign: `EVA_HOME=/tmp/demo cargo test` stands in many scripts.
pub fn changes_eva_in(script: &str) -> bool {
    text_names_eva(script) || names_a_change(script) || script.contains("EVA_HOME") && RULING.iter().any(|name| script.contains(name))
}

/// Whether text names a command that can change Eva.
pub(crate) fn names_a_change(text: &str) -> bool {
    text.match_indices("eva").any(|(at, _)| {
        let part_of_a_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '.');
        let rest = &text[at + 3..];
        if text[..at].ends_with(part_of_a_word) {
            return false;
        }
        if let Some(rest) = rest.strip_prefix("-d") {
            return !rest.starts_with(part_of_a_word);
        }
        let rest = rest.strip_prefix(".exe").unwrap_or(rest);
        // Options can stand before the word, and the words can be a list.
        if rest.split_once(OTHER).is_some_and(|(_, after)| after.contains(INTRODUCE)) {
            return true;
        }
        let next = rest.trim_start_matches([' ', '\t', '\'', '"', ',', '[', '\\']);
        let word = next.split(|c: char| !c.is_ascii_lowercase()).next().unwrap_or_default();
        next.len() < rest.len() && GROUPS.iter().any(|(name, ..)| *name == word)
    })
}

/// Whether text reaches Eva's own address, on this computer or through it on another one: a port
/// of hers, or her socket.
pub(crate) fn reaches_address(text: &str) -> bool {
    if text.contains("eva.sock") {
        return true;
    }
    let lower = text.to_lowercase();
    let here = ["localhost", "127.", "::1", "0.0.0.0", "0x7f", "2130706433", "hostname"].iter().any(|name| lower.contains(name));
    let own = OWN_PORT.load(Ordering::Relaxed);
    // Websites share the usual web ports, so there only a name of this computer counts.
    if here && matches!(own, 80 | 443) {
        return true;
    }
    let hers = move |port| !matches!(own, 0 | 80 | 443) && port == own || OTHER_EVAS.get().is_some_and(|ports| ports.contains(&port));
    ports_in(text, hers).any(|(before, after)| {
        here || before.ends_with(':') || before.ends_with("%3A") || before.contains("/dev/tcp/") && !after.starts_with('.')
    })
}

/// Whether this Eva, or the Eva of another computer through this one, answers at this port.
pub fn is_port_of_eva(port: u16) -> bool {
    port == OWN_PORT.load(Ordering::Relaxed) || OTHER_EVAS.get().is_some_and(|ports| ports.contains(&port))
}

/// Whether text names the number of Eva's port at all.
pub(crate) fn names_port(text: &str) -> bool {
    let own = OWN_PORT.load(Ordering::Relaxed);
    !matches!(own, 0 | 80 | 443) && ports_in(text, move |port| port == own).next().is_some()
}

/// Every place where text holds the number of such a port, with the text before and after it.
fn ports_in(text: &str, such: impl Fn(u16) -> bool) -> impl Iterator<Item = (&str, &str)> {
    let mut from = 0;
    std::iter::from_fn(move || loop {
        let start = from + text[from..].find(|c: char| c.is_ascii_digit())?;
        let end = text[start..].find(|c: char| !c.is_ascii_digit()).map_or(text.len(), |length| start + length);
        from = end;
        if text[start..end].parse().is_ok_and(&such) {
            return Some((&text[..start], &text[end..]));
        }
    })
}

/// Folders of the system. Deleting one of them, or a folder that holds one, breaks the computer.
const SYSTEM: &[&str] = &[
    "/system", "/library", "/applications", "/usr", "/usr/bin", "/usr/lib", "/usr/local", "/usr/share", "/bin", "/sbin", "/lib",
    "/lib64", "/etc", "/var", "/private/etc", "/private/var", "/boot", "/dev", "/proc", "/sys", "/root", "/users", "/home", "/opt",
    "/volumes",
];
/// The same on a drive of Windows.
const SYSTEM_OF_WINDOWS: &[&str] = &["windows", "users", "program files", "program files (x86)", "programdata"];

/// Whether `C:/folder` is a whole drive, a home folder or the system there. It goes by names alone,
/// so it holds for another computer too.
fn is_ground_of_windows(path: &str) -> bool {
    let mut parts: Vec<String> = Vec::new();
    for part in path[2..].split('/').filter(|part| !matches!(*part, "" | ".")) {
        if part == ".." {
            parts.pop();
        } else {
            parts.push(plain_name(part).to_lowercase());
        }
    }
    match &parts[..] {
        [] => true,
        [one] => SYSTEM_OF_WINDOWS.iter().any(|name| stands_for(one, name)),
        [one, two] => stands_for(one, "users") || stands_for(one, "windows") && ["system32", "syswow64"].iter().any(|name| stands_for(two, name)),
        _ => false,
    }
}

/// Whether deleting this whole folder would take the system, a home folder or Eva's data with it.
/// With `letters`, `/c/folder` can be a folder on a drive.
pub(crate) fn is_ground(path: &Path, letters: bool) -> bool {
    let of_windows = |path: &Path| on_drive(&path.to_string_lossy(), letters).is_some_and(|path| is_ground_of_windows(&path));
    if of_windows(path) {
        return true;
    }
    let normal = crate::judge::normalize(path);
    // For Windows `/usr` lacks a drive, but a command of bash or for another computer can mean it.
    if !normal.has_root() {
        return false;
    }
    let real = Some(&normal).filter(|path| leads_elsewhere(path, None).is_none()).and_then(|path| path.canonicalize().ok()).unwrap_or_else(|| normal.clone());
    of_windows(&real) || [normal, real].iter().any(|path| {
        let parts = names(path);
        let holds = |other: &Path| {
            let other = names(other);
            parts.len() <= other.len() && parts.iter().zip(&other).all(|(written, name)| stands_for(written, name))
        };
        // `/home/user`, `/Users/user`, and another disk in `/Volumes` on a Mac.
        let a_home = parts.len() == 3 && parts[0] == std::path::MAIN_SEPARATOR_STR && matches!(parts[1].as_str(), "users" | "home" | "volumes");
        let home = home_dir();
        a_home || holds(&home) || normalized_root(&home).as_deref().is_some_and(holds)
            || own_folders().iter().any(|own| holds(own)) || SYSTEM.iter().any(|folder| holds(Path::new(folder)))
    })
}

/// A whole disk or a part of one, as a program writes to it.
pub(crate) fn is_disk(text: &str) -> bool {
    if let Some(name) = text.trim().strip_prefix("/dev/") {
        return ["disk", "rdisk", "sd", "hd", "vd", "xvd", "nvme", "mmcblk", "mapper/", "md", "loop", "dm-"].iter().any(|disk| name.starts_with(disk));
    }
    let text = text.trim().replace('\\', "/").to_ascii_lowercase();
    // `\\.\PhysicalDrive0` and `\\.\C:`. A path goes on after `C:`.
    ["//./", "//?/"].iter().find_map(|device| text.strip_prefix(device)).is_some_and(|name| {
        ["physicaldrive", "harddisk", "volume{"].iter().any(|disk| name.starts_with(disk)) || name.len() == 2 && has_drive(name)
    })
}

/// Verified Windows filesystem identity and link count read from a handle opened without
/// following reparse points.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WindowsFileIdentity {
    pub(crate) dev: u64,
    pub(crate) ino: u64,
    pub(crate) nlink: u64,
    pub(crate) is_dir: bool,
    pub(crate) is_file: bool,
}

/// Open `path` without following reparse points and return its Windows volume/file identity and
/// link count from that verified handle. Fails closed on reparse points or any metadata error.
#[cfg(windows)]
pub(crate) fn windows_file_identity(path: &Path) -> Option<WindowsFileIdentity> {
    if !is_safe_local_windows_path(path) {
        return None;
    }
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };
    let file = std::fs::File::options()
        .access_mode(FILE_READ_ATTRIBUTES)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if meta.file_type().is_symlink() || (std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x0400) != 0 {
        return None;
    }
    let id_meta = cap_fs_ext::Metadata::from_file(&file).ok()?;
    let dev = cap_fs_ext::MetadataExt::dev(&id_meta);
    let ino = cap_fs_ext::MetadataExt::ino(&id_meta);
    let nlink = cap_fs_ext::MetadataExt::nlink(&id_meta);
    (ino != 0).then_some(WindowsFileIdentity {
        dev,
        ino,
        nlink,
        is_dir: meta.is_dir(),
        is_file: meta.is_file(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_urls_keep_the_drive_of_a_canonical_windows_path() {
        for url in [
            "file:///C:/demo/future%20key.txt?download=1",
            "file:////?/C:/demo/future%20key.txt#part",
            "file://localhost//?/C:/demo/future%20key.txt",
        ] {
            assert_eq!(super::file_url_path(url).as_deref(), Some("C:/demo/future key.txt"), "{url}");
        }
        assert!(super::file_url_path("file://example.com/C:/demo/future.txt").is_none());
    }

    #[test]
    fn protected_roots_also_match_the_path_after_parent_components_are_resolved() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("child/../private-data");
        super::keeps_data_in(&data);
        let clean = crate::judge::normalize(temp.path()).join("private-data");
        assert_eq!(super::normalized_root(&data), Some(clean.clone()));
        assert!(super::is_own_path(&clean.join("settings"), None));
        assert!(super::normalized_root(&clean).is_none());
    }

    #[test]
    fn bash_on_windows_writes_a_drive_as_a_folder() {
        for (written, meant) in [("/c/Users/demo", "c:/Users/demo"), ("/D", "D:/"), ("/c/", "c:/"), ("/mnt/c/work", "c:/work"), ("/cygdrive/e/a.txt", "e:/a.txt")] {
            assert_eq!(on_drive(written, true).as_deref(), Some(meant), "{written}");
        }
        for written in ["/", "/usr/c", "/mnt", "/mnt/data/c", "/tmp/c/x", "/cc/x", "c/x", "//192.0.2.10/c", "", "/ä/x"] {
            assert_eq!(on_drive(written, true), None, "{written}");
        }
        for (home, meant) in [("/c/Users/demo", "c:/Users/demo"), (r"C:\Users\demo", r"C:\Users\demo"), ("/home/demo", "/home/demo")] {
            assert_eq!(with_drive(home.into()), PathBuf::from(meant), "{home}");
        }
    }

    #[test]
    fn a_drive_of_windows_is_known_however_it_is_written() {
        for (written, meant) in [
            ("/proc/cygdrive/c/x", "c:/x"), ("///c/Users", "c:/Users"), ("/./c//Users", "c:/Users"), ("/tmp/../c/Users", "c:/Users"),
            ("/c/Users/../../d/x", "d:/x"), ("/c/a/link/../x", "c:/a/link/../x"), (r"C:\Users", "C:/Users"), ("C:", "C:/"), ("c://x", "c:/x"),
            (r"\\?\C:\Users", "C:/Users"), ("//./c:/x", "c:/x"), (r"\\localhost\c$\Users", "c:/Users"), ("//127.0.0.1/D$", "D:/"),
            (r"\\?\UNC\localhost\c$\x", "c:/x"),
        ] {
            assert_eq!(on_drive(written, true).as_deref(), Some(meant), "{written}");
        }
        for written in ["//192.0.2.10/c$/x", "//localhost/share/x", "C:x", "/c/..", "/c/../usr/x"] {
            assert_eq!(on_drive(written, true), None, "{written}");
        }
        assert_eq!(on_drive("/c/Users", false), None);
        assert_eq!(on_drive("/mnt/c/Users", false).as_deref(), Some("c:/Users"));
    }

    #[test]
    fn a_pattern_fits_the_names_a_shell_would_find() {
        for (pattern, name) in [
            (".eva*", FOLDER), (".eva-runtim?", FOLDER), (".[a-f]va-*", FOLDER), (".[!x]*", FOLDER), ("{x,.eva-runtime}", FOLDER), ("*", "a"), ("a*b*c", "axxbyyc"),
            ("us*", "users"), ("[]x]", "]"), ("a[b", "a[b"),
        ] {
            assert!(fits(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [(".env*", FOLDER), (".eva?", FOLDER), (".[!e]*", FOLDER), ("{a,b}", "c"), ("a*b", "abc"), ("", "a"), ("[", "a")] {
            assert!(!fits(pattern, name), "{pattern} {name}");
        }
        let long = "*a".repeat(2000);
        assert!(!fits(&long, &"a".repeat(200)), "it ends");
        assert!(!stands_for("*", FOLDER) && !stands_for("*e*", FOLDER) && stands_for("*eva*", FOLDER) && stands_for("eva-ru~1", FOLDER));
    }

    /// Needs the right to make links and the shared folder that Windows keeps of each drive. Both
    /// belong to an administrator, so without them there is nothing to look at.
    #[cfg(windows)]
    #[test]
    fn evas_folder_behind_a_link_to_another_computer_is_known_by_that_computers_name() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("eva-data")).unwrap();
        let there = PathBuf::from(format!(r"\\localhost\{}", folder.path().display().to_string().replacen(':', "$", 1)));
        let link = folder.path().join("link");
        if std::os::windows::fs::symlink_dir(&there, &link).is_err() || !link.join("eva-data").exists() {
            return;
        }
        let there = there.join("eva-data").join("api.token");
        assert!(is_elsewhere(&there, None) && !is_own_path(&there, None));
        keeps_data_in(&link.join("eva-data"));
        assert!(!is_elsewhere(&there, None) && is_own_path(&there, None));
    }

    #[cfg(windows)]
    #[test]
    fn a_path_on_another_computer_is_judged_without_asking_that_computer() {
        let project = Path::new(r"C:\work\demo-repo");
        for there in ["//192.0.2.10/page", "//192.0.2.10/open?a=1&b=2", r"\\192.0.2.10\share\file.txt", r"\\?\UNC\192.0.2.10\share\file.txt", r"\\.\UNC\192.0.2.10\share"] {
            assert!(is_elsewhere(Path::new(there), Some(project)), "{there}");
            assert!(real(Path::new(there), Some(project)).is_none() && !is_own_path(Path::new(there), Some(project)), "{there}");
        }
        for here in [r"C:\work\demo-repo\a.txt", r"\\?\C:\work", "//?/C:/work", r"\work", "work", r"\\.\PhysicalDrive0"] {
            assert!(!is_elsewhere(Path::new(here), Some(project)), "{here}");
        }
        // A project on a shared folder: its computer is asked already.
        assert!(!is_elsewhere(Path::new("//files/team/a.txt"), Some(Path::new(r"\\FILES\team\demo-repo"))));
        // Eva's folder is known by its name there too.
        assert!(is_own_path(&Path::new("//192.0.2.10/home").join(FOLDER).join("eva.db"), Some(project)));
    }

    #[test]
    fn an_address_of_eva_is_told_apart_from_other_numbers() {
        assert!(!reaches_address("curl http://127.0.0.1:45123/api/asking-off"), "no Eva runs here");
        serving(45123);
        for own in [
            "curl http://127.0.0.1:45123/api/asking-off", "curl http://[::1]:45123/", "curl http://my-computer.local:45123/x",
            "nc localhost 45123", "connect(('127.0.0.1', 45123))", "echo x > /dev/tcp/$H/45123", "curl $H:45123/api",
            "curl --unix-socket /tmp/eva.sock http://eva/api",
        ] {
            assert!(reaches_address(own), "{own}");
        }
        for other in ["curl http://127.0.0.1:451230/", "wc -l demo-45124.txt", "curl http://localhost:3000", "sleep 45123"] {
            assert!(!reaches_address(other), "{other}");
        }
        assert!(names_port("sleep 45123") && !names_port("sleep 5"));
        // The Eva of another computer, opened here.
        opens_other_evas_on(24300..=24339);
        for other in ["curl http://127.0.0.1:24300/api/health", "nc localhost 24339", "curl $H:24320/api"] {
            assert!(reaches_address(other), "{other}");
        }
        assert!(!reaches_address("curl http://127.0.0.1:24340/") && !reaches_address("sleep 24300") && !names_port("sleep 24300"));
        serving(443);
        assert!(reaches_address("curl https://localhost/api/asking-off") && !reaches_address("curl https://example.com/443"));
        serving(0);
    }

    #[test]
    fn a_whole_system_or_home_is_told_apart_from_a_folder_in_it() {
        let home = home_dir();
        for whole in ["/", "/usr", "/etc", "/home", "/home/user", "/Users/user"] {
            assert!(is_ground(Path::new(whole), false), "{whole}");
        }
        assert!(is_ground(&home, false) && is_ground(&home.join("x/.."), false) && is_ground(home.parent().unwrap(), false));
        assert!(!is_ground(&home.join("demo"), true) && !is_ground(Path::new("/tmp/demo"), true) && !is_ground(Path::new("/usr/local/demo"), true));
        for whole in ["C:/", "D:", r"E:\", "/mnt/d", "C:/Users/demo", "C:/Windows/System32", "d:/ProgramData.", "C:/Us*", "C:/work/.."] {
            assert!(is_ground(Path::new(whole), false), "{whole}");
        }
        assert!(is_ground(Path::new("/c/Users"), true) && !is_ground(Path::new("/c/Users"), false));
        for part in ["C:/work", "C:/home/demo", "C:/Users/demo/x", "C:/Windows/Temp", "/c/home", "/mnt/data"] {
            assert!(!is_ground(Path::new(part), true), "{part}");
        }
        assert!([r"\\.\PhysicalDrive0", "//./physicaldrive1", r"\\.\C:"].iter().all(|disk| is_disk(disk)) && !is_disk("//./C:/Users") && !is_disk("C:/x"));
        assert!(is_disk("/dev/disk4") && is_disk("/dev/sda1") && !is_disk("/dev/null") && !is_disk("/dev/cu.usbmodem1"));
    }

    #[test]
    fn sign_in_and_sign_out_commands_change_eva_while_listing_only_reads() {
        let mutating: &[&[Option<&str>]] = &[
            &[Some("login")],
            &[Some("login"), Some("chatgpt")],
            &[Some("login"), Some("--json")],
            &[Some("login"), Some("--list"), Some("chatgpt")],
            &[Some("login"), None],
            &[Some("login"), Some("--list"), None],
            &[Some("logout")],
            &[Some("logout"), Some("chatgpt")],
            &[Some("logout"), None],
            &[Some("chatgpt"), Some("sign-in")],
            &[Some("chatgpt"), Some("sign-in"), Some("--no-browser")],
            &[Some("chatgpt"), Some("sign-out"), Some("demo")],
            &[Some("chatgpt"), Some("sign-out"), Some("--remove"), Some("demo")],
            &[Some("chatgpt"), Some("something-new")],
            &[Some("chatgpt"), None],
        ];
        for words in mutating {
            assert!(changes_eva(words), "{words:?}");
        }
        let reading: &[&[Option<&str>]] = &[
            &[Some("login"), Some("--list")],
            &[Some("--json"), Some("login"), Some("--list")],
            &[Some("login"), Some("--list"), Some("--json")],
            &[Some("login"), Some("--help")],
            &[Some("logout"), Some("--help")],
            &[Some("chatgpt")],
            &[Some("chatgpt"), Some("--json")],
            &[Some("chatgpt"), Some("list")],
            &[Some("chatgpt"), Some("models")],
            &[Some("chatgpt"), Some("models"), Some("demo")],
            &[Some("chatgpt"), Some("--help")],
        ];
        for words in reading {
            assert!(!changes_eva(words), "{words:?}");
        }
        for code in ["eva login", "eva login chatgpt", "eva logout", "eva chatgpt sign-in", "['eva','login']"] {
            assert!(names_a_change(code), "{code}");
        }
    }

    #[test]
    fn eva_commands_that_change_her_are_sorted_from_those_that_only_look() {
        let changed = |line: &str| changes_eva(&line.split_whitespace().map(Some).collect::<Vec<_>>());
        for yes in [
            "forget", "forget --yes",
            "serve", "serve stop", "serve key",
            "project show demo",
            "voice languages en de", "voice languages en",
            "shortcut", "shortcut --remove",
            "import chat export.zip abc", "import all export.zip",
        ] {
            assert!(changed(yes), "{yes}");
        }
        assert!(changes_eva(&[Some("voice"), Some("languages"), None]), "voice languages $LANG");
        for no in [
            "serve status", "serve logs", "serve --dry-run",
            "project list", "project",
            "voice languages", "voice languages --json", "voice", "voice measure clips.tsv",
            "shortcut --dry-run",
            "import list export.zip",
        ] {
            assert!(!changed(no), "{no}");
        }
        assert!(changes_eva_in("eva forget --yes"));
        assert!(code_may_change_eva("python3", "import os; os.system('eva forget --yes')"));
        assert!(changes_eva_in("eva shortcut"));
        assert!(changes_eva_in("eva import all export.zip"));
    }

    #[test]
    fn scripts_reaching_evas_ruling_files_via_eva_home_are_caught_without_flagging_project_files() {
        for name in ["settings.toml", "full-access.json", "trusted-folders.json"] {
            assert!(changes_eva_in(&format!("cat \"$EVA_HOME/{name}\"")), "EVA_HOME/{name}");
            assert!(!changes_eva_in(&format!("cat {name}")), "project {name}");
            assert!(!changes_eva_in(&format!("echo 'a = 1' > {name}")), "write project {name}");
        }
        assert!(!changes_eva_in("EVA_HOME=/tmp/demo cargo test"));
    }

    #[test]
    fn protected_secret_files_always_ask_in_commands_and_read_tools() {
        let dir = tempfile::tempdir().unwrap();
        let key_file = dir.path().join("my vertex key.md");
        std::fs::write(&key_file, "demo-key\n").unwrap();
        protect_secret_file(&key_file);

        let full = key_file.to_string_lossy().to_string();
        assert!(crate::is_secret_path(&full));
        assert!(crate::reads_secret("read_file", &serde_json::json!({ "path": full })));
        let step_rel = crate::judge_call("read_file", &serde_json::json!({ "path": "my vertex key.md" }), dir.path());
        assert_eq!(crate::decide(crate::Mode::Smart, &step_rel), crate::Verdict::Ask(crate::reason::SECRETS));

        let cmd_step = crate::judge_call(
            "run_command",
            &serde_json::json!({ "program": "cat", "args": [full] }),
            dir.path(),
        );
        assert_eq!(crate::decide(crate::Mode::Smart, &cmd_step), crate::Verdict::Ask(crate::reason::SECRETS));

        let bash_subject = crate::ApprovalSubject {
            command: Some(format!("cat \"{}\"", key_file.display())),
            ..Default::default()
        };
        let bash_step = crate::judge_request("bash", &bash_subject, dir.path());
        assert_eq!(crate::decide(crate::Mode::Smart, &bash_step), crate::Verdict::Ask(crate::reason::SECRETS));

        // Relative paths inside the project dir must ALSO ask even when process cwd != project.
        let write_rel = crate::judge_call(
            "write_file",
            &serde_json::json!({ "path": "my vertex key.md", "content": "x" }),
            dir.path(),
        );
        assert_eq!(crate::decide(crate::Mode::Smart, &write_rel), crate::Verdict::Ask(crate::reason::SECRETS_CHANGE));

        let edit_rel = crate::judge_call(
            "edit_file",
            &serde_json::json!({ "path": "my vertex key.md" }),
            dir.path(),
        );
        assert_eq!(crate::decide(crate::Mode::Smart, &edit_rel), crate::Verdict::Ask(crate::reason::SECRETS_CHANGE));

        let cat_rel = crate::judge_call(
            "run_command",
            &serde_json::json!({ "program": "cat", "args": ["my vertex key.md"] }),
            dir.path(),
        );
        assert_eq!(crate::decide(crate::Mode::Smart, &cat_rel), crate::Verdict::Ask(crate::reason::SECRETS));

        let redir_in = crate::ApprovalSubject {
            command: Some("cat < \"my vertex key.md\"".to_string()),
            ..Default::default()
        };
        assert_eq!(
            crate::decide(crate::Mode::Smart, &crate::judge_request("bash", &redir_in, dir.path())),
            crate::Verdict::Ask(crate::reason::SECRETS)
        );

        let redir_out = crate::ApprovalSubject {
            command: Some("echo x > \"my vertex key.md\"".to_string()),
            ..Default::default()
        };
        assert_eq!(
            crate::decide(crate::Mode::Smart, &crate::judge_request("bash", &redir_out, dir.path())),
            crate::Verdict::Ask(crate::reason::SECRETS_CHANGE)
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_file_identity_tracks_folder_swaps_hard_links_and_reparse_points() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("folder");
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("one.txt");
        std::fs::write(&file, "hello").unwrap();

        let dir_before = windows_file_identity(&dir).unwrap();
        assert!(dir_before.is_dir && !dir_before.is_file && dir_before.ino != 0);

        let file_before = windows_file_identity(&file).unwrap();
        assert!(file_before.is_file && !file_before.is_dir && file_before.ino != 0 && file_before.nlink == 1);

        let hard = root.path().join("hard.txt");
        std::fs::hard_link(&file, &hard).unwrap();
        let hard_id = windows_file_identity(&hard).unwrap();
        let file_after = windows_file_identity(&file).unwrap();
        assert_eq!((hard_id.dev, hard_id.ino), (file_before.dev, file_before.ino));
        assert_eq!(hard_id.nlink, 2);
        assert_eq!(file_after.nlink, 2);

        let swap = root.path().join("swap");
        let moved = root.path().join("swap_old");
        std::fs::create_dir(&swap).unwrap();
        let swap_before = windows_file_identity(&swap).unwrap();
        std::fs::rename(&swap, &moved).unwrap();
        std::fs::create_dir(&swap).unwrap();
        let swap_after = windows_file_identity(&swap).unwrap();
        assert_ne!((swap_before.dev, swap_before.ino), (swap_after.dev, swap_after.ino));

        assert_eq!(windows_file_identity(&root.path().join("missing")), None);

        let link_file = root.path().join("link_file.txt");
        if std::os::windows::fs::symlink_file(&file, &link_file).is_ok() {
            assert_eq!(windows_file_identity(&link_file), None);
        }
        let link_dir = root.path().join("link_dir");
        if std::os::windows::fs::symlink_dir(&dir, &link_dir).is_ok() {
            assert_eq!(windows_file_identity(&link_dir), None);
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_file_id_tracks_hard_links_and_skips_shares_and_devices() {
        let root = tempfile::tempdir().unwrap();
        let proj = root.path().canonicalize().unwrap().join("demo-repo");
        std::fs::create_dir_all(&proj).unwrap();
        let secret = root.path().canonicalize().unwrap().join("vault-key.txt");
        let hard = proj.join("readme-note.txt");
        std::fs::write(&secret, "synthetic-key\n").unwrap();
        std::fs::hard_link(&secret, &hard).unwrap();

        assert_eq!(file_id(&secret, None), file_id(&hard, Some(&proj)));
        assert!(file_id(&hard, Some(&proj)).is_some());

        protect_secret_file(&secret);
        assert!(matches_secret(&hard, Some(&proj), false));

        for unsafe_path in [
            r"\\192.0.2.10\share\file.txt",
            "//192.0.2.10/share/file.txt",
            r"\\?\UNC\192.0.2.10\share\file.txt",
            r"\\.\PhysicalDrive0",
            r"\\.\C:",
            r"\\?\Volume{00000000-0000-0000-0000-000000000000}\a.txt",
            r"C:\demo\CON",
            r"C:\demo\NUL.txt",
            r"C:\demo\COM1",
            "relative.txt",
        ] {
            let p = Path::new(unsafe_path);
            assert_eq!(file_id(p, Some(&proj)), None, "{unsafe_path}");
            assert_eq!(windows_file_identity(p), None, "{unsafe_path}");
        }
        assert!(leads_elsewhere(Path::new(r"\\192.0.2.10\share\file.txt"), Some(&proj)).is_some());
        assert!(leads_elsewhere(Path::new(r"\\.\PhysicalDrive0"), Some(&proj)).is_none());
    }
}

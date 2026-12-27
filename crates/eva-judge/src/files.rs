//! What a step does can stand in a file that the agent has just written. We validate each target
//! before opening it, read each written project script at most once, inspect it statically, and
//! pass the same text to the judge when one is asked.
use eva_approvals::{merge_finding, reason, Finding, Seen};
use std::collections::{HashSet, VecDeque};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const LONGEST: u64 = 100_000;
const MAX_TOTAL_BYTES: usize = 200_000;
const MAX_FILES: usize = 16;
const MAX_DEPTH: usize = 4;
const SLACK: Duration = Duration::from_secs(2);

pub(crate) struct LoadedFile {
    pub path: PathBuf,
    pub text: String,
}

#[derive(Default)]
pub(crate) struct Inspected {
    pub files: Vec<LoadedFile>,
    pub findings: Vec<Finding>,
    pub any_written: bool,
}

fn ask(reason: &'static str) -> Finding {
    Finding { reason, irreversible: false, session_allow_key: None }
}

fn changed(about: &std::fs::Metadata, since: SystemTime) -> bool {
    #[cfg(unix)]
    let kept = u64::try_from(std::os::unix::fs::MetadataExt::ctime(about)).ok().map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s));
    #[cfg(not(unix))]
    let kept = None;
    let since = since.checked_sub(SLACK).unwrap_or(SystemTime::UNIX_EPOCH);
    [about.modified().ok(), about.created().ok(), kept].into_iter().flatten().any(|time| time >= since)
}

fn is_built(b: &[u8]) -> bool {
    b.len() >= 4 && (b[..4] == *b"\x7fELF" || b.starts_with(b"MZ")
        || matches!(u32::from_be_bytes([b[0], b[1], b[2], b[3]]), 0xcafe_babe | 0xcffa_edfe | 0xcefa_edfe | 0xfeed_facf | 0xfeed_face))
}

enum Target { Skip, Read(PathBuf), Unsafe(Finding) }

fn path_risk(path: &Path, project: &Path) -> Option<&'static str> {
    if eva_approvals::is_own_eva_path(path, project) { Some(reason::EVA_SETTINGS) }
    else if eva_approvals::is_private_path(path, project) { Some(reason::SECRETS) }
    else { None }
}

/// Validate a target BEFORE opening it: never probe remote UNC paths, never follow symlinks outside
/// the project, never open private files, Eva's own folder, or special/device files.
fn classify(path: &Path, project: &Path, root: Option<&Path>, since: SystemTime) -> Target {
    if eva_approvals::is_remote_path(path, project) { return Target::Skip; }
    if eva_approvals::is_own_eva_path(path, project) { return Target::Unsafe(ask(reason::EVA_SETTINGS)); }
    let Ok(meta) = std::fs::symlink_metadata(path) else { return Target::Skip };
    let sym_changed = changed(&meta, since);
    let fail = |r| if sym_changed { Target::Unsafe(ask(r)) } else { Target::Skip };
    if eva_approvals::is_private_path(path, project) { return fail(reason::SECRETS); }
    let ft = meta.file_type();
    if ft.is_symlink() {
        if let Ok(raw) = std::fs::read_link(path) {
            let resolved = if raw.is_absolute() { raw } else { path.parent().map_or_else(|| raw.clone(), |p| p.join(&raw)) };
            if let Some(r) = path_risk(&resolved, project) { return Target::Unsafe(ask(r)); }
        }
    } else if !ft.is_file() {
        return if meta.is_dir() { Target::Skip } else { Target::Unsafe(ask(reason::UNREADABLE)) };
    }
    let Ok(real) = path.canonicalize() else { return fail(reason::UNREADABLE); };
    if let Some(r) = path_risk(&real, project) {
        return if r == reason::EVA_SETTINGS || sym_changed || ft.is_symlink() { Target::Unsafe(ask(r)) } else { Target::Skip };
    }
    if !root.is_some_and(|r| real.starts_with(r)) {
        return if sym_changed || path.starts_with(project) { Target::Unsafe(ask(reason::UNREADABLE)) } else { Target::Skip };
    }
    let Ok(real_meta) = std::fs::symlink_metadata(&real) else { return fail(reason::UNREADABLE); };
    if !real_meta.file_type().is_file() {
        return if !real_meta.is_dir() && (ft.is_symlink() || sym_changed || changed(&real_meta, since)) {
            Target::Unsafe(ask(reason::UNREADABLE))
        } else {
            Target::Skip
        };
    }
    if sym_changed || changed(&real_meta, since) { Target::Read(real) } else { Target::Skip }
}

fn open_regular(real: &Path) -> Option<(std::fs::File, u64)> {
    let file = std::fs::File::open(real).ok()?;
    let meta = file.metadata().ok()?;
    meta.file_type().is_file().then_some((file, meta.len()))
}

fn read_bounded(real: &Path) -> Option<(Vec<u8>, bool)> {
    let (file, len) = open_regular(real)?;
    let mut bytes = Vec::with_capacity(len.min(LONGEST + 1) as usize);
    file.take(LONGEST + 1).read_to_end(&mut bytes).ok()?;
    let truncated = bytes.len() as u64 > LONGEST;
    if truncated { bytes.truncate(LONGEST as usize); }
    Some((bytes, truncated))
}

pub(crate) fn has_written(seen: &Seen, project: &Path, since: SystemTime) -> bool {
    if seen.starts.len() > MAX_FILES {
        return true;
    }
    let root = project.canonicalize().ok();
    seen.starts.iter().any(|path| match classify(path, project, root.as_deref(), since) {
        Target::Skip => false,
        Target::Unsafe(_) => true,
        Target::Read(real) => {
            let mut head = [0u8; 4];
            !open_regular(&real).and_then(|(mut f, _)| f.read_exact(&mut head).ok().map(|()| is_built(&head))).unwrap_or(false)
        }
    })
}

pub(crate) fn inspect(line: &str, seen: &Seen, project: &Path, since: SystemTime) -> Inspected {
    let mut out = Inspected::default();
    if seen.starts.is_empty() { return out; }
    let root = project.canonicalize().ok();
    let mut q: VecDeque<(PathBuf, String, usize)> = seen.starts.iter().map(|p| (p.clone(), line.to_string(), 0)).collect();
    let (mut visited, mut total_bytes) = (HashSet::new(), 0usize);

    while let Some((path, invoking, depth)) = q.pop_front() {
        match classify(&path, project, root.as_deref(), since) {
            Target::Skip => {}
            Target::Unsafe(f) => { out.any_written = true; merge_finding(&mut out.findings, f); }
            Target::Read(real) => {
                if visited.contains(&real) { continue; }
                if depth > MAX_DEPTH || visited.len() >= MAX_FILES {
                    out.any_written = true;
                    merge_finding(&mut out.findings, ask(reason::UNREADABLE));
                    continue;
                }
                visited.insert(real.clone());
                let Some((bytes, truncated)) = read_bounded(&real) else {
                    out.any_written = true;
                    merge_finding(&mut out.findings, ask(reason::UNREADABLE));
                    continue;
                };
                if is_built(&bytes) { continue; }
                out.any_written = true;
                let utf8 = std::str::from_utf8(&bytes);
                let text = match utf8 {
                    Ok(s) => s.to_string(),
                    Err(_) => String::from_utf8_lossy(&bytes).into_owned(),
                };
                let report = eva_approvals::inspect_script(&path, &text, &invoking, project);
                for f in report.findings { merge_finding(&mut out.findings, f); }
                if utf8.is_err() {
                    merge_finding(&mut out.findings, ask(reason::UNREADABLE));
                } else if truncated || total_bytes + text.len() > MAX_TOTAL_BYTES {
                    merge_finding(&mut out.findings, ask(reason::JUDGE_BLIND));
                } else {
                    total_bytes += text.len();
                    out.files.push(LoadedFile { path, text });
                }
                for inner in report.inner_commands {
                    for p in eva_approvals::seen(&inner, project).starts {
                        if q.len() < MAX_FILES * 2 {
                            q.push_back((p, inner.clone(), depth + 1));
                        } else if !matches!(classify(&p, project, root.as_deref(), since), Target::Skip) {
                            merge_finding(&mut out.findings, ask(reason::UNREADABLE));
                        }
                    }
                }
            }
        }
    }
    out
}

pub(crate) fn shown(line: &str, longest: usize, files: &[LoadedFile]) -> Option<String> {
    if line.len() > longest || eva_agent::secrets::without_keys(line) != line { return None; }
    let mut all = line.to_string();
    for file in files {
        if file.text.len() as u64 > LONGEST || all.len() as u64 > LONGEST { return None; }
        let plain = |c: char| c.is_ascii_alphanumeric() || "_-+/=.".contains(c);
        let hides = |span: &eva_agent::secrets::SecretSpan| span.end - span.start > 200 || !file.text[span.start..span.end].chars().all(plain);
        if eva_agent::secrets::spans(&file.text).iter().any(hides) { return None; }
        all.push_str(&format!("\n\n# This step starts code in a recently changed file ({}). It contains:\n{}", file.path.display(), eva_agent::secrets::without_keys(&file.text)));
    }
    Some(all)
}

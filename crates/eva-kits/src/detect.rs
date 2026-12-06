use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::paths::{canonical, is_junction, peek_regular};
use crate::types::{DetectResult, Kit, KitError, Rule, MAX_PACKAGE, SCAN_CAP, SCAN_DEPTH};

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    ".venv",
    "venv",
    "Library",
    "Temp",
    "__pycache__",
    "dist",
    "build",
    "target",
    ".next",
    ".eva",
    ".agent-workbench",
];

const DOT_DIRS: &[&str] = &[".github", ".obsidian"];

const FILE_KINDS: &[(&str, &str)] = &[
    (".md", "Markdown"),
    (".tex", "LaTeX"),
    (".bib", "BibTeX"),
    (".docx", "Word"),
    (".typ", "Typst"),
    (".qmd", "Quarto"),
    (".rst", "reStructuredText"),
];

pub struct ScanResult {
    pub root: PathBuf,
    pub files: Vec<(String, String)>,
    pub scanned: usize,
    pub truncated: bool,
    pub package: Option<Value>,
}

fn scanned_dir(name: &str) -> bool {
    !SKIP_DIRS.contains(&name) && (!name.starts_with('.') || DOT_DIRS.contains(&name))
}

pub fn read_package_json(root: &Path) -> Option<Value> {
    let raw = peek_regular(&root.join("package.json"), MAX_PACKAGE)?;
    if raw.len() > MAX_PACKAGE {
        return None;
    }
    let bytes = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&raw);
    let text = std::str::from_utf8(bytes).ok()?;
    let val: Value = serde_json::from_str(text).ok()?;
    if val.is_object() {
        Some(val)
    } else {
        None
    }
}

/// Bounded breadth-first scan of `root` up to `SCAN_DEPTH` and `cap` entries, never following links.
pub fn scan_folder(root: &Path, cap: usize) -> ScanResult {
    let mut files = Vec::new();
    let mut seen = 0usize;
    let mut truncated = false;
    let mut level: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];

    for depth in 0..=SCAN_DEPTH {
        let mut deeper = Vec::new();
        for (folder, prefix) in level {
            let room = cap.saturating_sub(seen);
            if room == 0 {
                truncated = true;
                break;
            }
            let Ok(rd) = fs::read_dir(&folder) else {
                continue;
            };
            let mut entries: Vec<fs::DirEntry> = rd.flatten().take(room + 1).collect();
            if entries.len() > room {
                truncated = true;
                entries.truncate(room);
            }
            seen += entries.len();
            entries.sort_by_key(|e| e.file_name());
            for entry in entries {
                let path = entry.path();
                let Ok(meta) = fs::symlink_metadata(&path) else {
                    continue;
                };
                let ft = meta.file_type();
                if ft.is_symlink() || is_junction(&meta) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if ft.is_file() {
                    files.push((name.clone(), format!("{prefix}{name}")));
                } else if depth < SCAN_DEPTH && ft.is_dir() && scanned_dir(&name) {
                    deeper.push((path, format!("{prefix}{name}/")));
                }
            }
        }
        level = deeper;
    }

    let package = read_package_json(root);
    ScanResult {
        root: root.to_path_buf(),
        files,
        scanned: seen,
        truncated,
        package,
    }
}

/// Check a relative path under `root` without following any symlink or junction.
fn check_no_symlink_target(root: &Path, rel: &str, want_dir: bool) -> bool {
    let mut cur = root.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    for (idx, part) in parts.iter().enumerate() {
        cur.push(part);
        let Ok(meta) = fs::symlink_metadata(&cur) else {
            return false;
        };
        let ft = meta.file_type();
        if ft.is_symlink() || is_junction(&meta) {
            return false;
        }
        if idx + 1 < parts.len() {
            if !ft.is_dir() {
                return false;
            }
        } else if want_dir {
            return ft.is_dir();
        } else {
            return ft.is_file();
        }
    }
    false
}

/// Case-sensitive `fnmatch.fnmatchcase` implementation supporting `*`, `?`, `[seq]`, `[!seq]`.
pub fn fnmatchcase(name: &str, pattern: &str) -> bool {
    let n: Vec<char> = name.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    fnmatch_slice(&n, &p)
}

fn fnmatch_slice(name: &[char], pat: &[char]) -> bool {
    let mut ni = 0usize;
    let mut pi = 0usize;
    let mut star_pi: Option<usize> = None;
    let mut star_ni = 0usize;

    while ni < name.len() {
        if pi < pat.len() && pat[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ni = ni;
        } else if pi < pat.len() && pat[pi] == '?' {
            pi += 1;
            ni += 1;
        } else if pi < pat.len() && pat[pi] == '[' {
            if let Some((matched, next_pi)) = match_char_class(name[ni], &pat[pi + 1..]) {
                if matched {
                    pi = pi + 1 + next_pi;
                    ni += 1;
                } else if let Some(sp) = star_pi {
                    star_ni += 1;
                    ni = star_ni;
                    pi = sp + 1;
                } else {
                    return false;
                }
            } else if name[ni] == '[' {
                pi += 1;
                ni += 1;
            } else if let Some(sp) = star_pi {
                star_ni += 1;
                ni = star_ni;
                pi = sp + 1;
            } else {
                return false;
            }
        } else if pi < pat.len() && pat[pi] == name[ni] {
            pi += 1;
            ni += 1;
        } else if let Some(sp) = star_pi {
            star_ni += 1;
            ni = star_ni;
            pi = sp + 1;
        } else {
            return false;
        }
    }

    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

fn match_char_class(ch: char, rest: &[char]) -> Option<(bool, usize)> {
    let mut idx = 0;
    let negate = if rest.get(idx) == Some(&'!') {
        idx += 1;
        true
    } else {
        false
    };
    let start = idx;
    let mut matched = false;
    while idx < rest.len() {
        if rest[idx] == ']' && idx > start {
            return Some((if negate { !matched } else { matched }, idx + 1));
        }
        if idx + 2 < rest.len() && rest[idx + 1] == '-' && rest[idx + 2] != ']' {
            if ch >= rest[idx] && ch <= rest[idx + 2] {
                matched = true;
            }
            idx += 3;
        } else {
            if ch == rest[idx] {
                matched = true;
            }
            idx += 1;
        }
    }
    None
}

fn depends<'a>(
    package: Option<&Value>,
    names: &'a [String],
    min_major: Option<u64>,
) -> Option<&'a str> {
    let pkg = package?.as_object()?;
    let mut listed: BTreeMap<&str, &Value> = BTreeMap::new();
    for field in ["devDependencies", "dependencies"] {
        if let Some(deps) = pkg.get(field).and_then(Value::as_object) {
            for (k, v) in deps {
                listed.insert(k.as_str(), v);
            }
        }
    }
    for name in names {
        let Some(&ver) = listed.get(name.as_str()) else {
            continue;
        };
        let Some(least) = min_major else {
            return Some(name.as_str());
        };
        if let Some(s) = ver.as_str() {
            if let Some(major) = first_major_digits(s) {
                if major >= least {
                    return Some(name.as_str());
                }
            }
        }
    }
    None
}

fn first_major_digits(s: &str) -> Option<u64> {
    let bytes = s.as_bytes();
    let start = bytes.iter().position(|b| b.is_ascii_digit())?;
    let mut end = start;
    while end < bytes.len() && end - start < 9 && bytes[end].is_ascii_digit() {
        end += 1;
    }
    s[start..end].parse::<u64>().ok()
}

fn file_extension_lower(name: &str) -> String {
    // Matches os.path.splitext: leading dots alone do not count as an extension.
    let trimmed = name.trim_start_matches('.');
    if let Some(dot) = trimmed.rfind('.') {
        if dot > 0 {
            return trimmed[dot..].to_ascii_lowercase();
        }
    }
    String::new()
}

fn eval_mostly(suffixes: &[String], share: f64, min_files: u64, files: &[(String, String)]) -> Option<String> {
    let wanted: BTreeSet<String> = suffixes.iter().map(|s| s.to_ascii_lowercase()).collect();
    if (files.len() as u64) < min_files {
        return None;
    }
    let mut counts: Vec<(String, usize)> = Vec::new();
    let mut total = 0usize;
    for (name, _) in files {
        let ext = file_extension_lower(name);
        if wanted.contains(&ext) {
            total += 1;
            if let Some(entry) = counts.iter_mut().find(|(k, _)| *k == ext) {
                entry.1 += 1;
            } else {
                counts.push((ext, 1));
            }
        }
    }
    if (total as f64) < share * (files.len() as f64) {
        return None;
    }
    // Stable sort descending by count (preserves first-seen order on ties, matching Python Counter.most_common)
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    let kinds: Vec<&str> = counts
        .iter()
        .take(2)
        .map(|(ext, _)| {
            FILE_KINDS
                .iter()
                .find(|(k, _)| *k == ext.as_str())
                .map(|(_, label)| *label)
                .unwrap_or(ext.as_str())
        })
        .collect();
    Some(format!("mostly {} files", kinds.join(" and ")))
}

/// Evaluate a single rule against a scanned folder.
/// Returns `Some(sentence)` when it holds (`""` for a bare `none`), or `None`.
pub fn evidence(rule: &Rule, scan: &ScanResult) -> Option<String> {
    match rule {
        Rule::File { file } => {
            if check_no_symlink_target(&scan.root, file, false) {
                Some(format!("found {file}"))
            } else {
                None
            }
        }
        Rule::Dir { dir } => {
            if check_no_symlink_target(&scan.root, dir, true) {
                Some(format!("found the {dir} folder"))
            } else {
                None
            }
        }
        Rule::Glob { glob } => {
            let use_rel = glob.contains('/');
            let count = scan
                .files
                .iter()
                .filter(|(name, rel)| {
                    let target = if use_rel { rel.as_str() } else { name.as_str() };
                    fnmatchcase(target, glob)
                })
                .count();
            if count == 0 {
                None
            } else {
                Some(format!(
                    "{count} file{} {glob}",
                    if count == 1 { " matches" } else { "s match" }
                ))
            }
        }
        Rule::PackageDep {
            package_dep,
            min_major,
        } => depends(scan.package.as_ref(), package_dep, *min_major)
            .map(|name| format!("package.json depends on {name}")),
        Rule::Mostly {
            mostly,
            share,
            min_files,
        } => eval_mostly(mostly, *share, *min_files, &scan.files),
        Rule::All { all } => {
            let mut first_non_empty = String::new();
            for inner in all {
                let text = evidence(inner, scan)?;
                if first_non_empty.is_empty() && !text.is_empty() {
                    first_non_empty = text;
                }
            }
            Some(first_non_empty)
        }
        Rule::Any { any } => {
            for inner in any {
                if let Some(text) = evidence(inner, scan) {
                    return Some(text);
                }
            }
            None
        }
        Rule::None { none } => {
            if none.iter().all(|inner| evidence(inner, scan).is_none()) {
                Some(String::new())
            } else {
                None
            }
        }
    }
}

pub fn rule_holds(when: Option<&Rule>, scan: &ScanResult) -> bool {
    match when {
        None => true,
        Some(rule) => evidence(rule, scan).is_some(),
    }
}

fn matched_rules(rules: &[Rule], scan: &ScanResult) -> Vec<String> {
    rules
        .iter()
        .filter_map(|r| evidence(r, scan))
        .collect()
}

pub fn detect_with_catalog(
    workspace: &Path,
    catalog: &[Kit],
    scan_cap: usize,
) -> Result<DetectResult, KitError> {
    let root = canonical(workspace)?;
    let scan = scan_folder(&root, scan_cap);
    let mut scores: Vec<(&str, u32, usize, usize)> = Vec::with_capacity(catalog.len());
    let mut evidence_map: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for kit in catalog {
        let strong = matched_rules(&kit.detect.strong, &scan);
        let weak = matched_rules(&kit.detect.weak, &scan);
        if !strong.is_empty() || !weak.is_empty() {
            let combined: Vec<String> = strong
                .iter()
                .chain(weak.iter())
                .map(|t| {
                    if t.is_empty() {
                        "its combined rule holds".to_string()
                    } else {
                        t.clone()
                    }
                })
                .collect();
            evidence_map.insert(kit.id.clone(), combined);
        }
        scores.push((kit.id.as_str(), kit.priority, strong.len(), weak.len()));
    }

    let mut ranked: Vec<(&str, u32, usize, usize)> = scores
        .iter()
        .copied()
        .filter(|row| row.2 > 0)
        .collect();
    ranked.sort_by(|a, b| (b.1, b.2, b.3).cmp(&(a.1, a.2, a.3)));

    if ranked.is_empty() {
        ranked = scores.into_iter().filter(|row| row.3 >= 2).collect();
        ranked.sort_by(|a, b| (b.3, b.1).cmp(&(a.3, a.1)));
    }

    let ids: Vec<String> = ranked.into_iter().map(|r| r.0.to_string()).collect();
    let suggested = ids
        .first()
        .cloned()
        .unwrap_or_else(|| "blank".to_string());
    let alternatives = ids.into_iter().skip(1).take(2).collect();

    Ok(DetectResult {
        suggested,
        alternatives,
        evidence: evidence_map,
        scanned: scan.scanned,
        truncated: scan.truncated,
    })
}

pub fn detect_default_cap(workspace: &Path, catalog: &[Kit]) -> Result<DetectResult, KitError> {
    detect_with_catalog(workspace, catalog, SCAN_CAP)
}

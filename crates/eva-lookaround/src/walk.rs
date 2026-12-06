//! Bounded, non-symlink-following directory walker with `.gitignore` support,
//! language classification, size accounting, and agent-rule discovery.

use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::risks::{is_secret_filename, scan_text_for_secret_kinds};
use crate::types::{
    AgentRuleFile, FileSizeEntry, LanguageStat, LimitNotice, LookError, LookOptions, SizeSummary,
};

/// Directories always skipped (VCS internals, dependencies, build outputs).
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    "out",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".venv",
    "venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".tox",
    ".nox",
    "vendor",
    ".gradle",
    ".build",
    "DerivedData",
    "obj",
    ".workbench-cli",
    "coverage",
    ".turbo",
    ".cache",
    "Pods",
];

const AGENT_RULE_BASENAMES: &[&str] = &[
    "agents.md",
    "claude.md",
    "gemini.md",
    "copilot.md",
    "codex.md",
    ".cursorrules",
    ".windsurfrules",
    ".clinerules",
];

const MAX_LARGEST_FILES: usize = 5;
const MAX_LANGUAGE_EVIDENCE: usize = 5;
const MAX_NOT_LOOKED_AT: usize = 20;

/// Raw results collected during the read-only folder walk.
pub struct WalkResult {
    pub languages: Vec<LanguageStat>,
    pub agent_rules: Vec<AgentRuleFile>,
    pub size: SizeSummary,
    pub limits: LimitNotice,
    pub all_files: Vec<String>,
    pub special_dirs: Vec<String>,
    pub file_heads: BTreeMap<String, String>,
    pub secret_files: Vec<String>,
    pub secret_pattern_hits: Vec<(String, Vec<String>)>,
    pub large_files: Vec<FileSizeEntry>,
    pub has_gitmodules: bool,
    pub has_tests: bool,
}

#[derive(Clone, Debug)]
struct IgnoreRule {
    base: String,
    pattern: String,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

#[derive(Default)]
struct LangAccum {
    files: usize,
    lines: usize,
    evidence: Vec<String>,
}

/// Walk `root` read-only, respecting `.gitignore`, never following symlinks, and enforcing limits.
pub fn walk_folder(root: &Path, options: &LookOptions) -> Result<WalkResult, LookError> {
    let root_meta = fs::metadata(root).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            LookError::NotFound(root.display().to_string())
        } else {
            LookError::Unreadable(root.display().to_string())
        }
    })?;
    if !root_meta.is_dir() {
        return Err(LookError::NotADirectory(root.display().to_string()));
    }
    // Verify we can actually open the root directory.
    let _ = fs::read_dir(root).map_err(|_| LookError::Unreadable(root.display().to_string()))?;

    let start = Instant::now();
    let mut root_rules = Vec::new();
    // Load repository-local `.git/info/exclude` (never following symlinks at any segment)
    // before root `.gitignore`, matching git's precedence.
    let git_dir = root.join(".git");
    if fs::symlink_metadata(&git_dir).is_ok_and(|m| m.is_dir()) {
        let info_dir = git_dir.join("info");
        if fs::symlink_metadata(&info_dir).is_ok_and(|m| m.is_dir()) {
            let exclude_path = info_dir.join("exclude");
            if fs::symlink_metadata(&exclude_path).is_ok_and(|m| m.is_file()) {
                if let Some(content) = read_prefix_text(&exclude_path, options.max_read_bytes) {
                    parse_gitignore("", &content, &mut root_rules);
                }
            }
        }
    }
    let mut queue: VecDeque<(PathBuf, String, Vec<IgnoreRule>)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new(), root_rules));

    let mut lang_map: BTreeMap<&'static str, LangAccum> = BTreeMap::new();
    let mut agent_rules = Vec::new();
    let mut all_files = Vec::new();
    let mut special_dirs = Vec::new();
    let mut file_heads = BTreeMap::new();
    let mut secret_files = Vec::new();
    let mut secret_pattern_hits = Vec::new();
    let mut large_files = Vec::new();
    let mut all_size_entries = Vec::new();
    let mut has_gitmodules = false;
    let mut has_tests = false;

    let mut total_files = 0usize;
    let mut total_lines = 0usize;
    let mut total_bytes = 0u64;

    let mut limit_hit = false;
    let mut limit_reason: Option<String> = None;
    let mut not_looked_at: Vec<String> = Vec::new();
    let mut extra_skipped = 0usize;

    while let Some((dir_path, rel_dir, mut rules)) = queue.pop_front() {
        if start.elapsed() >= options.max_duration {
            limit_hit = true;
            limit_reason = Some(format!(
                "Time limit reached ({} ms)",
                options.max_duration.as_millis()
            ));
            record_skipped(&mut not_looked_at, &mut extra_skipped, &rel_dir, true);
            break;
        }

        // Load directory-local .gitignore if present and not a symlink.
        let gitignore_path = dir_path.join(".gitignore");
        if let Ok(meta) = fs::symlink_metadata(&gitignore_path) {
            if meta.is_file() {
                if let Some(content) = read_prefix_text(&gitignore_path, options.max_read_bytes) {
                    parse_gitignore(&rel_dir, &content, &mut rules);
                }
            }
        }

        let read_dir = match fs::read_dir(&dir_path) {
            Ok(rd) => rd,
            Err(_) => {
                record_skipped(&mut not_looked_at, &mut extra_skipped, &rel_dir, true);
                continue;
            }
        };

        let mut entries: Vec<(String, PathBuf)> = Vec::new();
        for entry in read_dir.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            entries.push((name, entry.path()));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));

        for (idx, (name, path)) in entries.iter().enumerate() {
            if total_files >= options.max_files {
                limit_hit = true;
                limit_reason = Some(format!("File limit reached ({} files)", options.max_files));
                for (rem_name, _) in &entries[idx..] {
                    let rem_rel = join_rel(&rel_dir, rem_name);
                    record_skipped(&mut not_looked_at, &mut extra_skipped, &rem_rel, false);
                }
                break;
            }
            if start.elapsed() >= options.max_duration {
                limit_hit = true;
                limit_reason = Some(format!(
                    "Time limit reached ({} ms)",
                    options.max_duration.as_millis()
                ));
                for (rem_name, _) in &entries[idx..] {
                    let rem_rel = join_rel(&rel_dir, rem_name);
                    record_skipped(&mut not_looked_at, &mut extra_skipped, &rem_rel, false);
                }
                break;
            }

            let meta = match fs::symlink_metadata(path) {
                Ok(m) => m,
                Err(_) => continue,
            };

            // Hard rule: never follow symlinks.
            if meta.file_type().is_symlink() {
                continue;
            }

            let rel_path = join_rel(&rel_dir, name);
            let is_dir = meta.is_dir();

            if is_dir {
                if name.ends_with(".xcodeproj") || name.ends_with(".xcworkspace") {
                    special_dirs.push(rel_path.clone());
                    continue;
                }
                if SKIP_DIRS.contains(&name.as_str()) {
                    continue;
                }
                if is_ignored(&rel_path, true, &rules) {
                    continue;
                }
                if is_test_dir_name(name) {
                    has_tests = true;
                }
                queue.push_back((path.clone(), rel_path, rules.clone()));
                continue;
            }

            if !meta.is_file() {
                continue;
            }

            if name == ".gitmodules" {
                has_gitmodules = true;
            }

            // Always notice agent rules, CI files, gate scripts, and secret filenames even if ignored?
            // No, respect .gitignore for normal files, except secret files and .gitmodules which are
            // important risks even if gitignored (e.g., .env is almost always in .gitignore!).
            let secret_name = is_secret_filename(&rel_path);
            if !secret_name && is_ignored(&rel_path, false, &rules) {
                continue;
            }

            total_files += 1;
            let bytes = meta.len();
            total_bytes = total_bytes.saturating_add(bytes);
            all_files.push(rel_path.clone());

            if secret_name {
                // Hard rule: never read or emit contents of a secret-looking file.
                secret_files.push(rel_path.clone());
                let entry = FileSizeEntry {
                    path: rel_path.clone(),
                    bytes,
                    lines: 0,
                };
                if bytes >= options.large_file_bytes {
                    large_files.push(entry.clone());
                }
                all_size_entries.push(entry);
                continue;
            }

            let text_opt = read_prefix_text(path, options.max_read_bytes);
            let lines = text_opt.as_deref().map(count_lines).unwrap_or(0);
            total_lines = total_lines.saturating_add(lines);

            let size_entry = FileSizeEntry {
                path: rel_path.clone(),
                bytes,
                lines,
            };
            if bytes >= options.large_file_bytes {
                large_files.push(size_entry.clone());
            }
            all_size_entries.push(size_entry);

            if is_agent_rule_file(&rel_path, name) {
                agent_rules.push(AgentRuleFile {
                    path: rel_path.clone(),
                    bytes,
                    lines,
                });
            }

            if is_test_file_path(&rel_path, name) {
                has_tests = true;
            }

            if let Some(lang) = classify_language(name) {
                let acc = lang_map.entry(lang).or_default();
                acc.files += 1;
                acc.lines = acc.lines.saturating_add(lines);
                if acc.evidence.len() < MAX_LANGUAGE_EVIDENCE {
                    acc.evidence.push(rel_path.clone());
                }
            }

            if let Some(text) = text_opt {
                if !has_tests && name.ends_with(".rs") && text.contains("#[test]") {
                    has_tests = true;
                }

                let kinds = scan_text_for_secret_kinds(&rel_path, &text);
                if !kinds.is_empty() {
                    secret_pattern_hits.push((rel_path.clone(), kinds));
                }

                if should_keep_head(&rel_path, name) {
                    file_heads.insert(rel_path.clone(), text);
                }
            }
        }

        if limit_hit {
            break;
        }
    }

    if limit_hit {
        while let Some((_, rem_dir, _)) = queue.pop_front() {
            record_skipped(&mut not_looked_at, &mut extra_skipped, &rem_dir, true);
        }
        if extra_skipped > 0 {
            not_looked_at.push(format!("... and {extra_skipped} more"));
        }
    }

    let mut languages: Vec<LanguageStat> = lang_map
        .into_iter()
        .map(|(name, acc)| LanguageStat {
            name: name.to_string(),
            files: acc.files,
            lines: acc.lines,
            evidence: acc.evidence,
        })
        .collect();
    languages.sort_by(|a, b| {
        b.lines
            .cmp(&a.lines)
            .then_with(|| b.files.cmp(&a.files))
            .then_with(|| a.name.cmp(&b.name))
    });

    all_size_entries.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    all_size_entries.truncate(MAX_LARGEST_FILES);

    agent_rules.sort_by(|a, b| a.path.cmp(&b.path));
    secret_files.sort();
    secret_pattern_hits.sort_by(|a, b| a.0.cmp(&b.0));
    large_files.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));

    Ok(WalkResult {
        languages,
        agent_rules,
        size: SizeSummary {
            files: total_files,
            lines: total_lines,
            bytes: total_bytes,
            largest_files: all_size_entries,
        },
        limits: LimitNotice {
            hit: limit_hit,
            reason: limit_reason,
            files_seen: total_files,
            max_files: options.max_files,
            max_duration_ms: options.max_duration.as_millis() as u64,
            not_looked_at,
        },
        all_files,
        special_dirs,
        file_heads,
        secret_files,
        secret_pattern_hits,
        large_files,
        has_gitmodules,
        has_tests,
    })
}

fn record_skipped(list: &mut Vec<String>, extra: &mut usize, rel: &str, is_dir: bool) {
    let label = if rel.is_empty() {
        ".".to_string()
    } else if is_dir {
        format!("{rel}/")
    } else {
        rel.to_string()
    };
    if list.len() < MAX_NOT_LOOKED_AT {
        list.push(label);
    } else {
        *extra += 1;
    }
}

fn join_rel(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

fn read_prefix_text(path: &Path, max_bytes: usize) -> Option<String> {
    let file = File::open(path).ok()?;
    let mut buf = Vec::new();
    let _ = file.take(max_bytes as u64).read_to_end(&mut buf).ok()?;
    let check_len = buf.len().min(4096);
    if buf[..check_len].contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    text.lines().count()
}

fn is_agent_rule_file(rel_path: &str, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if AGENT_RULE_BASENAMES.contains(&lower.as_str()) {
        return true;
    }
    rel_path
        .to_ascii_lowercase()
        .ends_with(".github/copilot-instructions.md")
}

fn is_test_dir_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "test" | "tests" | "__tests__" | "spec" | "specs"
    )
}

fn is_test_file_path(rel_path: &str, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("test_")
        || lower.ends_with("_test.go")
        || lower.ends_with("_test.rs")
        || lower.ends_with("_test.py")
        || lower.ends_with(".test.js")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".test.jsx")
        || lower.ends_with(".test.tsx")
        || lower.ends_with(".spec.js")
        || lower.ends_with(".spec.ts")
        || lower.ends_with(".spec.jsx")
        || lower.ends_with(".spec.tsx")
        || lower.ends_with("test.java")
        || lower.ends_with("tests.java")
        || lower.ends_with("test.kt")
        || lower.ends_with("tests.kt")
        || lower.ends_with("tests.cs")
        || lower.ends_with("test.cs")
        || lower.ends_with("tests.swift")
    {
        return true;
    }
    rel_path
        .split('/')
        .any(|seg| is_test_dir_name(seg))
}

fn should_keep_head(rel_path: &str, name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "package.json"
            | "pyproject.toml"
            | "pytest.ini"
            | "tox.ini"
            | "setup.cfg"
            | "requirements.txt"
            | "requirements-dev.txt"
            | "makefile"
            | "gnumakefile"
            | "justfile"
            | ".justfile"
            | "cargo.toml"
            | "go.mod"
            | "pom.xml"
            | "build.gradle"
            | "build.gradle.kts"
            | "package.swift"
            | ".gitlab-ci.yml"
            | "azure-pipelines.yml"
            | ".woodpecker.yml"
    ) {
        return true;
    }
    let rel_lower = rel_path.to_ascii_lowercase();
    (rel_lower.starts_with(".github/workflows/")
        || rel_lower.starts_with(".forgejo/workflows/")
        || rel_lower.starts_with(".gitea/workflows/")
        || rel_lower.starts_with(".woodpecker/"))
        && (rel_lower.ends_with(".yml") || rel_lower.ends_with(".yaml"))
        || rel_lower == ".circleci/config.yml"
        || rel_lower == ".buildkite/pipeline.yml"
}

fn classify_language(name: &str) -> Option<&'static str> {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    match ext.as_str() {
        "rs" => Some("Rust"),
        "ts" | "tsx" | "mts" | "cts" => Some("TypeScript"),
        "js" | "jsx" | "mjs" | "cjs" => Some("JavaScript"),
        "py" | "pyi" => Some("Python"),
        "go" => Some("Go"),
        "cs" => Some("C#"),
        "fs" | "fsx" => Some("F#"),
        "java" => Some("Java"),
        "kt" | "kts" => Some("Kotlin"),
        "swift" => Some("Swift"),
        "c" | "h" => Some("C"),
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => Some("C++"),
        "m" | "mm" => Some("Objective-C"),
        "sh" | "bash" | "zsh" => Some("Shell"),
        "ps1" => Some("PowerShell"),
        "rb" => Some("Ruby"),
        "php" => Some("PHP"),
        "sql" => Some("SQL"),
        "html" | "htm" => Some("HTML"),
        "css" | "scss" | "sass" => Some("CSS"),
        "zig" => Some("Zig"),
        "lua" => Some("Lua"),
        "dart" => Some("Dart"),
        "scala" => Some("Scala"),
        "ex" | "exs" => Some("Elixir"),
        "hs" => Some("Haskell"),
        "r" => Some("R"),
        _ => None,
    }
}

fn parse_gitignore(base_dir: &str, content: &str, out: &mut Vec<IgnoreRule>) {
    for raw_line in content.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (negated, rest) = match trimmed.strip_prefix('!') {
            Some(r) => (true, r),
            None => (false, trimmed),
        };
        let (dir_only, rest) = match rest.strip_suffix('/') {
            Some(r) => (true, r),
            None => (false, rest),
        };
        let (leading_slash, rest) = match rest.strip_prefix('/') {
            Some(r) => (true, r),
            None => (false, rest),
        };
        if rest.is_empty() {
            continue;
        }
        let anchored = leading_slash || rest.contains('/');
        out.push(IgnoreRule {
            base: base_dir.to_string(),
            pattern: rest.to_string(),
            negated,
            dir_only,
            anchored,
        });
    }
}

fn is_ignored(rel_path: &str, is_dir: bool, rules: &[IgnoreRule]) -> bool {
    let mut ignored = false;
    for rule in rules {
        if rule.dir_only && !is_dir {
            continue;
        }
        let sub_path = if rule.base.is_empty() {
            rel_path
        } else if let Some(rest) = rel_path.strip_prefix(&rule.base) {
            match rest.strip_prefix('/') {
                Some(r) => r,
                None => continue,
            }
        } else {
            continue;
        };

        let matched = if rule.anchored {
            glob_match(&rule.pattern, sub_path)
        } else {
            let basename = sub_path.rsplit('/').next().unwrap_or(sub_path);
            glob_match(&rule.pattern, basename) || glob_match(&rule.pattern, sub_path)
        };

        if matched {
            ignored = !rule.negated;
        }
    }
    ignored
}

/// Simple glob matcher supporting `*`, `**`, and `?`.
fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_slice(&p, &t)
}

fn glob_match_slice(p: &[char], t: &[char]) -> bool {
    if p.is_empty() {
        return t.is_empty();
    }
    if p.len() >= 2 && p[0] == '*' && p[1] == '*' {
        let mut next_p = &p[2..];
        if next_p.first() == Some(&'/') {
            next_p = &next_p[1..];
        }
        for i in 0..=t.len() {
            if glob_match_slice(next_p, &t[i..]) {
                return true;
            }
        }
        return false;
    }
    if p[0] == '*' {
        for i in 0..=t.len() {
            if i > 0 && t[i - 1] == '/' {
                break;
            }
            if glob_match_slice(&p[1..], &t[i..]) {
                return true;
            }
        }
        return false;
    }
    if t.is_empty() {
        return false;
    }
    if p[0] == '?' || p[0] == t[0] {
        return glob_match_slice(&p[1..], &t[1..]);
    }
    false
}

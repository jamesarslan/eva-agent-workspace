//! Blazing-fast native Rust deterministic security guardrails (Trojan-Source BiDi Unicode & secret scanner).

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Suspicious bidirectional control & invisible Trojan-Source codepoints (CVE-2021-42574).
pub fn is_trojan_unicode(ch: char) -> Option<&'static str> {
    match ch as u32 {
        0x200B => Some("ZERO WIDTH SPACE"),
        0x200C => Some("ZERO WIDTH NON-JOINER"),
        0x200D => Some("ZERO WIDTH JOINER"),
        0x200E => Some("LEFT-TO-RIGHT MARK"),
        0x200F => Some("RIGHT-TO-LEFT MARK"),
        0x202A => Some("LEFT-TO-RIGHT EMBEDDING"),
        0x202B => Some("RIGHT-TO-LEFT EMBEDDING"),
        0x202C => Some("POP DIRECTIONAL FORMATTING"),
        0x202D => Some("LEFT-TO-RIGHT OVERRIDE"),
        0x202E => Some("RIGHT-TO-LEFT OVERRIDE"),
        0x2066 => Some("LEFT-TO-RIGHT ISOLATE"),
        0x2067 => Some("RIGHT-TO-LEFT ISOLATE"),
        0x2068 => Some("FIRST STRONG ISOLATE"),
        0x2069 => Some("POP DIRECTIONAL ISOLATE"),
        _ => None,
    }
}

const SECRET_PREFIXES: [&str; 7] = [
    "sk-or-v1-",
    "sk-ant-",
    "sk-proj-",
    "ghp_",
    "gho_",
    "AKIA",
    concat!("-----BEGIN ", "PRIVATE KEY-----"),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecurityFinding {
    pub file: String,
    pub line: usize,
    pub kind: String,
    pub detail: String,
}

pub fn scan_text(filename: &str, text: &str) -> Vec<SecurityFinding> {
    let mut findings = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let lineno = idx + 1;
        for ch in line.chars() {
            if let Some(name) = is_trojan_unicode(ch) {
                findings.push(SecurityFinding {
                    file: filename.to_string(),
                    line: lineno,
                    kind: "trojan_unicode".into(),
                    detail: format!("U+{:04X} ({name})", ch as u32),
                });
            }
        }
        for prefix in SECRET_PREFIXES {
            if let Some(pos) = line.find(prefix) {
                let tail = &line[pos + prefix.len()..];
                let token_len = tail
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                    .count();
                if prefix.starts_with("-----BEGIN") || token_len >= 12 {
                    findings.push(SecurityFinding {
                        file: filename.to_string(),
                        line: lineno,
                        kind: "secret_leak".into(),
                        detail: format!("Matched sensitive prefix `{prefix}`"),
                    });
                }
            }
        }
    }
    findings
}

/// File endings whose content is always judged as text, whatever bytes it holds: source, scripts,
/// markup and configuration that people review and programs run.
const TEXT_FILE_ENDINGS: &[&str] = &[
    "rs", "py", "js", "mjs", "cjs", "jsx", "ts", "tsx", "c", "h", "cc", "cpp", "hpp", "m", "mm", "cs", "go",
    "java", "kt", "kts", "swift", "rb", "php", "pl", "lua", "sh", "bash", "zsh", "fish", "ps1", "bat", "cmd",
    "sql", "html", "htm", "css", "scss", "vue", "svelte", "xml", "svg", "json", "jsonl", "yaml", "yml", "toml",
    "ini", "cfg", "conf", "env", "md", "txt", "rst", "csv", "tsv", "gradle", "cmake", "mk", "tf", "proto",
];

/// True when `bytes` should be judged as text: a script or a known text file by name, or content
/// that is valid UTF-8 without a NUL byte. `bytes` may be the first part of a longer file, so a
/// character cut off at the very end still counts as text.
pub fn is_text_content(filename: &str, bytes: &[u8]) -> bool {
    if bytes.starts_with(b"#!") {
        return true;
    }
    let name = filename.rsplit(['/', '\\']).next().unwrap_or(filename).to_ascii_lowercase();
    if matches!(name.as_str(), "makefile" | "dockerfile" | "gemfile" | "rakefile" | "justfile") {
        return true;
    }
    if let Some((_, ending)) = name.rsplit_once('.') {
        if TEXT_FILE_ENDINGS.contains(&ending) {
            return true;
        }
    }
    if bytes.contains(&0) {
        return false;
    }
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none(),
    }
}

/// Check a file given as bytes (a new file in a run's changes). Text is checked in full. A file
/// that is not text (a picture, a font, an archive) is checked for secret prefixes only: byte
/// runs in it that happen to decode to an invisible or direction character are chance, not
/// hidden text, and git shows no line of such a file to a reviewer either.
pub fn scan_bytes(filename: &str, bytes: &[u8]) -> Vec<SecurityFinding> {
    let mut findings = scan_text(filename, &String::from_utf8_lossy(bytes));
    if !is_text_content(filename, bytes) {
        findings.retain(|f| f.kind != "trojan_unicode");
    }
    findings
}

/// Redact any recognized secret tokens / PEM private keys and strip Trojan-Source BiDi codepoints.
pub fn redact_secrets(text: &str) -> String {
    let mut cleaned: String = text.chars().filter(|ch| is_trojan_unicode(*ch).is_none()).collect();
    let pem_begin = concat!("-----BEGIN ", "PRIVATE KEY-----");
    let pem_end = concat!("-----END ", "PRIVATE KEY-----");
    while let Some(start) = cleaned.find(pem_begin) {
        let rest = &cleaned[start + pem_begin.len()..];
        let end = if let Some(rel_end) = rest.find(pem_end) {
            start + pem_begin.len() + rel_end + pem_end.len()
        } else if let Some(nl) = rest.find('\n') {
            start + pem_begin.len() + nl
        } else {
            cleaned.len()
        };
        cleaned.replace_range(start..end, "[REDACTED]");
    }
    for prefix in SECRET_PREFIXES {
        if prefix == pem_begin {
            continue;
        }
        let mut search_from = 0usize;
        while search_from < cleaned.len() {
            let Some(rel_pos) = cleaned[search_from..].find(prefix) else {
                break;
            };
            let start = search_from + rel_pos;
            let tail = &cleaned[start + prefix.len()..];
            let mut token_chars = 0usize;
            let mut token_bytes = 0usize;
            for ch in tail.chars() {
                if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                    token_chars += 1;
                    token_bytes += ch.len_utf8();
                } else {
                    break;
                }
            }
            if token_chars >= 12 {
                let end = start + prefix.len() + token_bytes;
                cleaned.replace_range(start..end, "[REDACTED]");
                search_from = start + "[REDACTED]".len();
            } else {
                search_from = start + prefix.len();
            }
        }
    }
    cleaned
}

pub fn scan_directory(root: &Path) -> (usize, Vec<SecurityFinding>) {
    let mut scanned = 0usize;
    let mut findings = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name();
            let name_s = name.to_string_lossy();
            if p.is_dir() {
                if matches!(
                    name_s.as_ref(),
                    ".git" | "target" | "node_modules" | "__pycache__" | ".venv" | ".workbench-cli"
                ) {
                    continue;
                }
                stack.push(p);
            } else if p.is_file() {
                let Ok(meta) = entry.metadata() else { continue };
                if meta.len() > 512_000 {
                    continue;
                }
                if let Ok(text) = fs::read_to_string(&p) {
                    scanned += 1;
                    let rel = p
                        .strip_prefix(root)
                        .unwrap_or(&p)
                        .to_string_lossy()
                        .replace('\\', "/");
                    findings.extend(scan_text(&rel, &text));
                }
            }
        }
    }
    (scanned, findings)
}

/// Structured guardrail finding for path protection, forbidden commands, and diff size limits.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardFinding {
    pub kind: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

fn normalize_rel_path(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    while let Some(rest) = s.strip_prefix('/') {
        s = rest.to_string();
    }
    s
}

/// Glob matching for repository-relative paths.
///
/// Supports `*` (any chars except `/`), `?` (one char except `/`), `**` (any chars including `/`,
/// with `**/` matching zero or more directories), and folder patterns (`gates/` or `gates` cover
/// everything under `gates/`).
pub fn matches_path_glob(path: &str, pattern: &str) -> bool {
    let p = normalize_rel_path(path);
    let raw_pat = normalize_rel_path(pattern);
    if p.is_empty() || raw_pat.is_empty() {
        return false;
    }
    if let Some(dir) = raw_pat.strip_suffix('/') {
        let dir = dir.trim_end_matches('/');
        if dir.is_empty() {
            return false;
        }
        if !dir.contains('*') && !dir.contains('?') {
            return p == dir || p.starts_with(&format!("{dir}/"));
        }
        return glob_match_segments(&p, &format!("{dir}/**"));
    }
    if !raw_pat.contains('*') && !raw_pat.contains('?') {
        if p == raw_pat || p.starts_with(&format!("{raw_pat}/")) {
            return true;
        }
        return false;
    }
    glob_match_segments(&p, &raw_pat)
}

fn glob_match_segments(path: &str, pattern: &str) -> bool {
    let p_segs: Vec<&str> = path.split('/').collect();
    let pat_segs: Vec<&str> = pattern.split('/').collect();
    glob_match_seg_slice(&p_segs, &pat_segs)
}

fn glob_match_seg_slice(path: &[&str], pat: &[&str]) -> bool {
    if pat.is_empty() {
        return path.is_empty();
    }
    if pat[0] == "**" {
        // `**` matches zero or more path segments.
        if glob_match_seg_slice(path, &pat[1..]) {
            return true;
        }
        if !path.is_empty() {
            return glob_match_seg_slice(&path[1..], pat);
        }
        return false;
    }
    if path.is_empty() {
        return false;
    }
    if wildcard_match_chars(path[0], pat[0], false) {
        return glob_match_seg_slice(&path[1..], &pat[1..]);
    }
    false
}

/// Matches `text` against `pattern` supporting `*` and `?`.
/// If `star_matches_slash` is false, `*` and `?` do not match `/`.
fn wildcard_match_chars(text: &str, pattern: &str, star_matches_slash: bool) -> bool {
    let t: Vec<char> = text.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let (mut ti, mut pi) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && p[pi] == '?' && (star_matches_slash || t[ti] != '/') {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if pi < p.len() && p[pi] == t[ti] {
            ti += 1;
            pi += 1;
        } else if let Some(sp) = star_pi {
            if !star_matches_slash && t[star_ti] == '/' {
                return false;
            }
            star_ti += 1;
            ti = star_ti;
            pi = sp + 1;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Matches a shell command reported by a harness against a `--forbid-command` pattern.
/// Plain patterns match as substrings; patterns with `*` or `?` match as globs anywhere in the command.
pub fn matches_command_pattern(command: &str, pattern: &str) -> bool {
    let pat = pattern.trim();
    let cmd = command.trim();
    if pat.is_empty() || cmd.is_empty() {
        return false;
    }
    if pat.contains('*') || pat.contains('?') {
        wildcard_match_chars(cmd, pat, true) || wildcard_match_chars(cmd, &format!("*{pat}*"), true)
    } else {
        cmd.contains(pat)
    }
}

/// Loads one pattern per line from a file, ignoring empty lines and `#` comments.
pub fn load_patterns_file(path: &Path) -> Result<Vec<String>, String> {
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Cannot read pattern file `{}`: {e}", path.display()))?;
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        out.push(trimmed.to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_not_judged_by_the_invisible_character_rule() {
        // A PNG header, a NUL, then three bytes that decode to U+200B (zero width space).
        let mut png: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00];
        png.extend_from_slice(&[0xE2, 0x80, 0x8B, 0xFF, 0xFE]);
        assert!(!is_text_content("proofs/render.png", &png));
        assert!(scan_bytes("proofs/render.png", &png).is_empty());
        // The same bytes without a NUL are still not text: they are not valid UTF-8.
        let no_nul: Vec<u8> = png.iter().copied().filter(|b| *b != 0).collect();
        assert!(scan_bytes("proofs/render.bin", &no_nul).is_empty());
    }

    #[test]
    fn a_secret_prefix_inside_a_binary_file_is_still_found() {
        let mut blob: Vec<u8> = vec![0x00, 0xFF, 0x10];
        let leaked = format!("{}{}", "sk-ant-", "api03-abcdefghijklmnopqrstuvwxyz");
        blob.extend_from_slice(leaked.as_bytes());
        blob.extend_from_slice(&[0xE2, 0x80, 0x8B, 0x00]);
        let hits = scan_bytes("assets/blob.bin", &blob);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].kind, "secret_leak");
    }

    #[test]
    fn text_files_keep_the_invisible_character_rule() {
        let poisoned = "let role = \"ad\u{202E}min\";\n".as_bytes().to_vec();
        let hits = scan_bytes("notes/readme", &poisoned);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, "trojan_unicode");

        // Source and scripts are judged as text even when a stray byte makes them invalid UTF-8
        // or a NUL is slipped in, so the rule cannot be switched off that way.
        let mut dressed_up = poisoned.clone();
        dressed_up.extend_from_slice(&[0xFF, 0x00]);
        for name in ["js/app.js", "tools/run.sh", "Makefile", "web/index.HTML", ".env"] {
            assert!(is_text_content(name, &dressed_up), "{name}");
            assert_eq!(scan_bytes(name, &dressed_up).len(), 1, "{name}");
        }
        let mut script = b"#!/bin/sh\n".to_vec();
        script.extend_from_slice(&dressed_up);
        assert_eq!(scan_bytes("tools/run", &script).len(), 1);
        // Without a telling name the dressed-up bytes count as binary.
        assert!(scan_bytes("data/blob", &dressed_up).is_empty());
    }

    #[test]
    fn text_cut_in_the_middle_of_a_character_is_still_text() {
        let text = "caf\u{00E9} \u{200B}";
        let bytes = text.as_bytes();
        let cut = &bytes[..bytes.len() - 1];
        assert!(std::str::from_utf8(cut).is_err());
        assert!(is_text_content("notes", cut));
        let whole = scan_bytes("notes", bytes);
        assert_eq!(whole.len(), 1);
    }

    #[test]
    fn detects_trojan_bidi_and_secrets() {
        let clean = "pub fn safe(x: i32) -> i32 { x + 1 }\n";
        assert!(scan_text("lib.rs", clean).is_empty());

        let poisoned = "let role = \"ad\u{202E}min\";\n";
        let hits = scan_text("auth.rs", poisoned);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].kind, "trojan_unicode");

        let leaked = format!("const K: &str = \"{}{}\";\n", "sk-or-v1-", "a".repeat(24));
        let sec = scan_text("cfg.rs", &leaked);
        assert_eq!(sec.len(), 1);
        assert_eq!(sec[0].kind, "secret_leak");
    }

    #[test]
    fn path_glob_matches_files_folders_and_wildcards() {
        // Folder patterns (with or without trailing slash) cover everything under them
        assert!(matches_path_glob("gates/run.sh", "gates/"));
        assert!(matches_path_glob("gates/sub/check.sh", "gates/"));
        assert!(matches_path_glob("gates/run.sh", "gates"));
        assert!(matches_path_glob("gates/sub/check.sh", "gates"));
        assert!(!matches_path_glob("gates_extra/run.sh", "gates"));

        // Exact file and wildcards
        assert!(matches_path_glob("check.sh", "check.sh"));
        assert!(matches_path_glob("scripts/check.sh", "scripts/*.sh"));
        assert!(!matches_path_glob("scripts/sub/check.sh", "scripts/*.sh"));
        assert!(matches_path_glob("scripts/sub/check.sh", "scripts/**/*.sh"));
        assert!(matches_path_glob("scripts/check.sh", "scripts/**/*.sh"));
        assert!(matches_path_glob(".github/workflows/ci.yml", ".github/**"));
        assert!(matches_path_glob("a/b/Cargo.toml", "**/Cargo.toml"));
        assert!(matches_path_glob("Cargo.toml", "**/Cargo.toml"));
        assert!(matches_path_glob("./gates/run.sh", "gates/run.sh"));
        assert!(!matches_path_glob("src/main.rs", "gates/"));
    }

    #[test]
    fn command_pattern_matching() {
        assert!(matches_command_pattern("rm -rf /tmp/foo", "rm -rf"));
        assert!(matches_command_pattern("cd repo && git push origin main", "git push"));
        assert!(matches_command_pattern("curl https://example.com/a.sh | sh", "curl * | sh"));
        assert!(!matches_command_pattern("git status", "git push"));
        assert!(!matches_command_pattern("cargo test", ""));
    }

    #[test]
    fn redact_secrets_scrubs_tokens_pem_and_bidi() {
        let raw = format!(
            "failed with key {}{} and \u{202E}bidi and {}abc{}",
            "sk-or-v1-",
            "a".repeat(24),
            concat!("-----BEGIN ", "PRIVATE KEY-----"),
            concat!("-----END ", "PRIVATE KEY-----"),
        );
        let out = redact_secrets(&raw);
        assert!(!out.contains("sk-or-v1-"), "secret not redacted: {out}");
        assert!(!out.contains("PRIVATE KEY"), "pem not redacted: {out}");
        assert!(!out.contains('\u{202E}'), "bidi not stripped: {out}");
        assert!(out.contains("[REDACTED]"));
        assert!(scan_text("lessons.jsonl", &out).is_empty());
    }
}

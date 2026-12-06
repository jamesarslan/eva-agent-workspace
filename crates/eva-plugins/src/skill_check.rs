//! Deterministic skill-folder validator.
//!
//! Verifies that a skill directory has a valid `SKILL.md` (with `---` YAML frontmatter
//! containing a lowercase slug `name`, a `description` of at least 10 characters, and
//! non-empty body instructions), contains no paths or symlinks escaping the folder,
//! has no leaked secret tokens across its text files, and checks optional `scripts/` hygiene.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

const SKILL_FILENAME: &str = "SKILL.md";
const MIN_DESCRIPTION_LEN: usize = 10;
const MAX_SLUG_LEN: usize = 64;

/// Structured result of validating a skill directory with [`validate_skill_dir`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillValidationReport {
    pub valid: bool,
    pub name: Option<String>,
    pub description: Option<String>,
    pub file_count: usize,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Deterministically validate a skill directory on disk.
pub fn validate_skill_dir(dir: &Path) -> SkillValidationReport {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;

    if !dir.exists() {
        errors.push(format!("skill directory '{}' does not exist", dir.display()));
        return SkillValidationReport {
            valid: false,
            name,
            description,
            file_count: 0,
            errors,
            warnings,
        };
    }
    if !dir.is_dir() {
        errors.push(format!("'{}' is not a directory", dir.display()));
        return SkillValidationReport {
            valid: false,
            name,
            description,
            file_count: 0,
            errors,
            warnings,
        };
    }

    let canon_root = match fs::canonicalize(dir) {
        Ok(p) => p,
        Err(err) => {
            errors.push(format!(
                "could not resolve skill directory '{}': {err}",
                dir.display()
            ));
            return SkillValidationReport {
                valid: false,
                name,
                description,
                file_count: 0,
                errors,
                warnings,
            };
        }
    };

    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut visited_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    visited_dirs.insert(canon_root.clone());

    walk_skill_tree(
        &canon_root,
        dir,
        Path::new(""),
        &mut visited_dirs,
        &mut files,
        &mut errors,
        &mut warnings,
    );

    // Validate SKILL.md directly at the root of the skill directory.
    let skill_md_path = dir.join(SKILL_FILENAME);
    match fs::symlink_metadata(&skill_md_path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            errors.push(format!("missing required {SKILL_FILENAME}"));
        }
        Err(err) => {
            errors.push(format!("cannot inspect {SKILL_FILENAME}: {err}"));
        }
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                match fs::canonicalize(&skill_md_path) {
                    Ok(target) if target.starts_with(&canon_root) && target.is_file() => {
                        validate_skill_md(&target, &mut name, &mut description, &mut errors);
                    }
                    _ => {
                        errors.push(format!(
                            "{SKILL_FILENAME} must be a regular file inside the skill directory"
                        ));
                    }
                }
            } else if !meta.is_file() {
                errors.push(format!("{SKILL_FILENAME} must be a regular file"));
            } else {
                validate_skill_md(&skill_md_path, &mut name, &mut description, &mut errors);
            }
        }
    }

    // Deterministic secret scan and scripts/ hygiene across all discovered regular files.
    files.sort_by(|a, b| a.0.cmp(&b.0));
    for (rel_path, abs_path) in &files {
        let rel_display = rel_path.to_string_lossy();
        let bytes = match fs::read(abs_path) {
            Ok(b) => b,
            Err(err) => {
                errors.push(format!("failed to read '{rel_display}': {err}"));
                continue;
            }
        };

        let in_scripts = matches!(
            rel_path.components().next(),
            Some(Component::Normal(seg)) if seg == "scripts"
        );

        match std::str::from_utf8(&bytes) {
            Ok(text) => {
                for rule in scan_secrets(text) {
                    errors.push(format!(
                        "potential secret detected in '{rel_display}' ({rule})"
                    ));
                }
                if in_scripts {
                    check_script_hygiene(&rel_display, text, &mut warnings);
                }
            }
            Err(_) => {
                if in_scripts {
                    warnings.push(format!(
                        "script '{rel_display}' is not valid UTF-8 text"
                    ));
                }
            }
        }
    }

    SkillValidationReport {
        valid: errors.is_empty(),
        name,
        description,
        file_count: files.len(),
        errors,
        warnings,
    }
}

fn walk_skill_tree(
    canon_root: &Path,
    current_dir: &Path,
    rel_prefix: &Path,
    visited_dirs: &mut BTreeSet<PathBuf>,
    files: &mut Vec<(PathBuf, PathBuf)>,
    errors: &mut Vec<String>,
    warnings: &mut Vec<String>,
) {
    let entries = match fs::read_dir(current_dir) {
        Ok(rd) => rd,
        Err(err) => {
            errors.push(format!(
                "failed to read directory '{}': {err}",
                rel_prefix.display()
            ));
            return;
        }
    };

    let mut sorted_entries: Vec<fs::DirEntry> = Vec::new();
    for entry in entries {
        match entry {
            Ok(e) => sorted_entries.push(e),
            Err(err) => errors.push(format!("failed to read directory entry: {err}")),
        }
    }
    sorted_entries.sort_by_key(|e| e.file_name());

    for entry in sorted_entries {
        let file_name = entry.file_name();
        let rel_path = rel_prefix.join(&file_name);
        let rel_display = rel_path.to_string_lossy();

        if rel_path
            .components()
            .any(|c| matches!(c, Component::ParentDir))
        {
            errors.push(format!("path '{rel_display}' contains forbidden '..' segment"));
            continue;
        }

        let entry_path = entry.path();
        let meta = match fs::symlink_metadata(&entry_path) {
            Ok(m) => m,
            Err(err) => {
                errors.push(format!("failed to inspect '{rel_display}': {err}"));
                continue;
            }
        };

        if meta.file_type().is_symlink() {
            match fs::canonicalize(&entry_path) {
                Ok(target) => {
                    if !target.starts_with(canon_root) {
                        errors.push(format!(
                            "symlink '{rel_display}' escapes the skill directory"
                        ));
                    } else {
                        warnings.push(format!(
                            "symlink '{rel_display}' points inside the skill directory"
                        ));
                    }
                }
                Err(_) => {
                    errors.push(format!(
                        "symlink '{rel_display}' is broken or escapes the skill directory"
                    ));
                }
            }
            continue;
        }

        if meta.is_dir() {
            match fs::canonicalize(&entry_path) {
                Ok(canon_dir) => {
                    if !canon_dir.starts_with(canon_root) {
                        errors.push(format!(
                            "directory '{rel_display}' escapes the skill directory"
                        ));
                        continue;
                    }
                    if visited_dirs.insert(canon_dir) {
                        walk_skill_tree(
                            canon_root,
                            &entry_path,
                            &rel_path,
                            visited_dirs,
                            files,
                            errors,
                            warnings,
                        );
                    }
                }
                Err(err) => {
                    errors.push(format!("failed to resolve directory '{rel_display}': {err}"));
                }
            }
        } else if meta.is_file() {
            files.push((rel_path, entry_path));
        } else {
            warnings.push(format!(
                "skipping non-regular file entry '{rel_display}'"
            ));
        }
    }
}

fn validate_skill_md(
    path: &Path,
    out_name: &mut Option<String>,
    out_description: &mut Option<String>,
    errors: &mut Vec<String>,
) {
    let raw = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            errors.push(format!("{SKILL_FILENAME} is not readable UTF-8: {err}"));
            return;
        }
    };

    let content = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut lines = content.split('\n');
    let first_line = lines
        .next()
        .map(|l| l.trim_end_matches('\r'))
        .unwrap_or_default();

    if first_line != "---" {
        errors.push(format!(
            "{SKILL_FILENAME} must start with YAML frontmatter delimited by '---'"
        ));
        return;
    }

    let mut frontmatter_lines: Vec<&str> = Vec::new();
    let mut found_closing = false;
    let mut body_lines: Vec<&str> = Vec::new();

    for line in lines {
        let clean = line.trim_end_matches('\r');
        if !found_closing {
            if clean == "---" {
                found_closing = true;
            } else {
                frontmatter_lines.push(clean);
            }
        } else {
            body_lines.push(clean);
        }
    }

    if !found_closing {
        errors.push(format!(
            "{SKILL_FILENAME} frontmatter is missing a closing '---' delimiter"
        ));
        return;
    }

    let fields = parse_frontmatter(&frontmatter_lines, errors);

    match fields.get("name") {
        Some(raw_name) => {
            let trimmed = raw_name.trim();
            if trimmed.is_empty() {
                errors.push("frontmatter 'name' must not be empty".to_string());
            } else {
                *out_name = Some(trimmed.to_string());
                if !is_valid_slug(trimmed) {
                    errors.push(format!(
                        "frontmatter 'name' ('{trimmed}') must be a lowercase slug ([a-z0-9][a-z0-9-]*, max {MAX_SLUG_LEN} chars)"
                    ));
                }
            }
        }
        None => {
            errors.push("frontmatter is missing required 'name' field".to_string());
        }
    }

    match fields.get("description") {
        Some(raw_desc) => {
            let trimmed = raw_desc.trim();
            if !trimmed.is_empty() {
                *out_description = Some(trimmed.to_string());
            }
            if trimmed.chars().count() < MIN_DESCRIPTION_LEN {
                errors.push(format!(
                    "frontmatter 'description' must be at least {MIN_DESCRIPTION_LEN} characters"
                ));
            }
        }
        None => {
            errors.push("frontmatter is missing required 'description' field".to_string());
        }
    }

    let body = body_lines.join("\n");
    if body.trim().is_empty() {
        errors.push(format!(
            "{SKILL_FILENAME} must contain non-empty body instructions after frontmatter"
        ));
    }
}

fn parse_frontmatter(lines: &[&str], errors: &mut Vec<String>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((raw_key, raw_val)) = line.split_once(':') else {
            errors.push(format!(
                "invalid frontmatter line {}: expected 'key: value'",
                idx + 2
            ));
            continue;
        };
        let key = raw_key.trim().to_string();
        if key.is_empty() {
            errors.push(format!("empty frontmatter key on line {}", idx + 2));
            continue;
        }
        let val = unquote_yaml_scalar(raw_val.trim());
        map.insert(key, val);
    }
    map
}

fn unquote_yaml_scalar(raw: &str) -> String {
    if raw.len() >= 2
        && ((raw.starts_with('"') && raw.ends_with('"'))
            || (raw.starts_with('\'') && raw.ends_with('\'')))
    {
        raw[1..raw.len() - 1].to_string()
    } else {
        raw.to_string()
    }
}

fn is_valid_slug(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_SLUG_LEN {
        return false;
    }
    let bytes = s.as_bytes();
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Deterministic secret scanner returning matched rule names (never the secret text).
fn scan_secrets(text: &str) -> Vec<&'static str> {
    let mut hits = Vec::new();
    if contains_aws_access_key(text) {
        hits.push("AWS access key");
    }
    if contains_prefixed_token(text, "ghp_", 10, is_token_alnum_underscore) {
        hits.push("GitHub personal access token");
    }
    if contains_prefixed_token(text, "xoxb-", 8, is_token_alnum_dash) {
        hits.push("Slack bot token");
    }
    if contains_prefixed_token(text, "sk-", 16, is_token_alnum_dash_underscore) {
        hits.push("API secret key");
    }
    if contains_private_key_header(text) {
        hits.push("private key PEM block");
    }
    hits
}

fn is_boundary_before(bytes: &[u8], idx: usize) -> bool {
    idx == 0 || !bytes[idx - 1].is_ascii_alphanumeric()
}

fn is_token_alnum_underscore(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_token_alnum_dash(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-'
}

fn is_token_alnum_dash_underscore(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn contains_aws_access_key(text: &str) -> bool {
    let bytes = text.as_bytes();
    let needle = b"AKIA";
    let mut pos = 0;
    while pos + 20 <= bytes.len() {
        if &bytes[pos..pos + 4] == needle && is_boundary_before(bytes, pos) {
            let tail = &bytes[pos + 4..pos + 20];
            if tail
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            {
                return true;
            }
        }
        pos += 1;
    }
    false
}

fn contains_prefixed_token(
    text: &str,
    prefix: &str,
    min_tail: usize,
    is_char: fn(u8) -> bool,
) -> bool {
    let bytes = text.as_bytes();
    let p = prefix.as_bytes();
    let mut pos = 0;
    while pos + p.len() + min_tail <= bytes.len() {
        if &bytes[pos..pos + p.len()] == p && is_boundary_before(bytes, pos) {
            let tail = &bytes[pos + p.len()..pos + p.len() + min_tail];
            if tail.iter().all(|b| is_char(*b)) {
                return true;
            }
        }
        pos += 1;
    }
    false
}

fn contains_private_key_header(text: &str) -> bool {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.contains("BEGIN ") && trimmed.contains("PRIVATE KEY") {
            return true;
        }
    }
    false
}

fn check_script_hygiene(rel_display: &str, text: &str, warnings: &mut Vec<String>) {
    for line in text.lines() {
        let lower = line.to_ascii_lowercase();
        if (lower.contains("curl ") || lower.contains("wget "))
            && (lower.contains("| sh") || lower.contains("| bash"))
        {
            warnings.push(format!(
                "script '{rel_display}' pipes a remote download into a shell"
            ));
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write_valid_skill(root: &Path) {
        let content = "\
---
name: demo-helper
description: Helps run routine local checks cleanly.
---

# Demo Helper

Run the checks in order and report exact results.
";
        fs::write(root.join("SKILL.md"), content).expect("write SKILL.md");
    }

    #[test]
    fn valid_skill_folder_passes() {
        let dir = tempdir().expect("tempdir");
        write_valid_skill(dir.path());
        let scripts = dir.path().join("scripts");
        fs::create_dir(&scripts).expect("mkdir scripts");
        fs::write(scripts.join("check.sh"), "#!/usr/bin/env bash\necho ok\n").expect("write script");

        let report = validate_skill_dir(dir.path());
        assert!(report.valid, "expected valid skill, errors: {:?}", report.errors);
        assert_eq!(report.name.as_deref(), Some("demo-helper"));
        assert_eq!(
            report.description.as_deref(),
            Some("Helps run routine local checks cleanly.")
        );
        assert_eq!(report.file_count, 2);
        assert!(report.errors.is_empty());
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn missing_skill_md_fails() {
        let dir = tempdir().expect("tempdir");
        let report = validate_skill_dir(dir.path());
        assert!(!report.valid);
        assert!(report.errors.iter().any(|e| e.contains("SKILL.md")));
    }

    #[test]
    fn missing_or_bad_frontmatter_fails() {
        // No frontmatter at all.
        let dir1 = tempdir().expect("tempdir");
        fs::write(dir1.path().join("SKILL.md"), "# Just a heading\n").expect("write");
        let r1 = validate_skill_dir(dir1.path());
        assert!(!r1.valid);
        assert!(r1.errors.iter().any(|e| e.contains("frontmatter")));

        // Invalid slug name, short description, empty body.
        let dir2 = tempdir().expect("tempdir");
        fs::write(
            dir2.path().join("SKILL.md"),
            "---\nname: Bad_Name\ndescription: too short\n---\n   \n",
        )
        .expect("write");
        let r2 = validate_skill_dir(dir2.path());
        assert!(!r2.valid);
        assert!(r2.errors.iter().any(|e| e.contains("lowercase slug")));
        assert!(r2.errors.iter().any(|e| e.contains("at least 10")));
        assert!(r2.errors.iter().any(|e| e.contains("body instructions")));
    }

    #[test]
    fn secret_token_in_skill_md_or_scripts_fails() {
        // Construct fake tokens dynamically so static repo secret scanning does not flag test source.
        let fake_gh = format!("{}{}", "ghp_", "0123456789abcdef");
        let fake_aws = format!("{}{}", "AKIA", "0123456789ABCDEF");
        let fake_slack = format!("{}{}", "xoxb-", "1234567890-abcdef");
        let fake_api = format!("{}{}", "sk-", "0123456789abcdefghij");
        let fake_pem = format!("-----{} {}-----", "BEGIN", "PRIVATE KEY");

        // Secret inside SKILL.md.
        let dir1 = tempdir().expect("tempdir");
        fs::write(
            dir1.path().join("SKILL.md"),
            format!(
                "---\nname: leak-skill\ndescription: A skill that leaks a token.\n---\n\nToken: {fake_gh}\n"
            ),
        )
        .expect("write");
        let r1 = validate_skill_dir(dir1.path());
        assert!(!r1.valid);
        assert!(r1.errors.iter().any(|e| e.contains("SKILL.md") && e.contains("GitHub")));
        assert!(!r1.errors.iter().any(|e| e.contains(&fake_gh)));

        // Secrets inside scripts/.
        for (idx, token) in [fake_aws, fake_slack, fake_api, fake_pem].into_iter().enumerate() {
            let dir = tempdir().expect("tempdir");
            write_valid_skill(dir.path());
            let scripts = dir.path().join("scripts");
            fs::create_dir(&scripts).expect("mkdir scripts");
            fs::write(scripts.join("run.sh"), format!("#!/bin/sh\necho {token}\n")).expect("write");

            let report = validate_skill_dir(dir.path());
            assert!(
                !report.valid,
                "case {idx} should fail secret scan, got valid report"
            );
            assert!(
                report.errors.iter().any(|e| e.contains("scripts")),
                "case {idx} error should name scripts file: {:?}",
                report.errors
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn escaping_symlink_fails() {
        use std::os::unix::fs::symlink;

        let outside = tempdir().expect("outside tempdir");
        let outside_file = outside.path().join("outside.txt");
        fs::write(&outside_file, "outside").expect("write outside");

        let dir = tempdir().expect("skill tempdir");
        write_valid_skill(dir.path());
        symlink(&outside_file, dir.path().join("escape.txt")).expect("create symlink");

        let report = validate_skill_dir(dir.path());
        assert!(!report.valid);
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains("escape.txt") && e.contains("escapes")),
            "expected symlink escape error, got: {:?}",
            report.errors
        );
    }
}

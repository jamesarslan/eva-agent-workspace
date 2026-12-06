//! Skill discovery from `SKILL.md` folders and confined reading of skill files.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::workspace::Workspace;

/// Metadata parsed from a skill folder's `SKILL.md` front matter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillMeta {
    /// Skill name from `SKILL.md` front matter.
    pub name: String,
    /// Short description from `SKILL.md` front matter.
    pub description: String,
    /// Canonical path to the skill folder.
    pub root: PathBuf,
}

/// Collection of valid loaded skills plus any non-fatal warnings from skipped folders.
#[derive(Debug, Clone, Default)]
pub struct SkillRegistry {
    skills: Vec<SkillMeta>,
    warnings: Vec<String>,
}

impl SkillRegistry {
    /// Load skills from the given list of skill folders.
    ///
    /// Broken, missing, or duplicate skills are skipped and recorded as plain-English
    /// warnings rather than returning an error.
    pub fn load(dirs: &[PathBuf]) -> Self {
        let mut registry = Self::default();
        for dir in dirs {
            registry.add_dir(dir);
        }
        registry
    }

    /// Add one skill folder to the registry, recording a warning if it is broken.
    pub fn add_dir(&mut self, dir: &Path) {
        let canonical = match std::fs::canonicalize(dir) {
            Ok(p) if p.is_dir() => p,
            Ok(_) => {
                self.warnings.push(format!(
                    "Skipped skill folder '{}': path is not a directory.",
                    dir.display()
                ));
                return;
            }
            Err(e) => {
                self.warnings.push(format!(
                    "Skipped skill folder '{}': cannot access folder ({e}).",
                    dir.display()
                ));
                return;
            }
        };

        let ws = match Workspace::new(&canonical) {
            Ok(w) => w,
            Err(e) => {
                self.warnings.push(format!(
                    "Skipped skill folder '{}': {e}.",
                    dir.display()
                ));
                return;
            }
        };

        let skill_md = match ws.resolve_existing("SKILL.md") {
            Ok(p) if p.is_file() => p,
            Ok(_) => {
                self.warnings.push(format!(
                    "Skipped skill folder '{}': SKILL.md is not a regular file.",
                    dir.display()
                ));
                return;
            }
            Err(_) => {
                self.warnings.push(format!(
                    "Skipped skill folder '{}': missing or unreadable SKILL.md.",
                    dir.display()
                ));
                return;
            }
        };

        let raw = match std::fs::read_to_string(&skill_md) {
            Ok(text) => text,
            Err(e) => {
                self.warnings.push(format!(
                    "Skipped skill '{}': cannot read SKILL.md ({e}).",
                    dir.display()
                ));
                return;
            }
        };

        let (name, description) = match parse_skill_front_matter(&raw) {
            Ok(pair) => pair,
            Err(reason) => {
                self.warnings.push(format!(
                    "Skipped skill '{}': {reason}.",
                    dir.display()
                ));
                return;
            }
        };

        if self.skills.iter().any(|s| s.name == name) {
            self.warnings.push(format!(
                "Skipped skill '{}': duplicate skill name '{name}'.",
                dir.display()
            ));
            return;
        }

        self.skills.push(SkillMeta {
            name,
            description,
            root: canonical,
        });
    }

    pub fn skills(&self) -> &[SkillMeta] {
        &self.skills
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }

    pub fn find(&self, name: &str) -> Option<&SkillMeta> {
        self.skills.iter().find(|s| s.name == name)
    }

    /// Format a short system-message block listing all valid skills.
    pub fn system_block(&self) -> Option<String> {
        if self.skills.is_empty() {
            return None;
        }
        let mut out = String::from(
            "Available skills (call `read_skill` with a skill name to read its instructions or companion files):\n",
        );
        for skill in &self.skills {
            out.push_str(&format!("- {}: {}\n", skill.name, skill.description));
        }
        Some(out.trim_end().to_string())
    }

    /// Format the skills listing within `max_tokens` (estimated at ~4 chars per token).
    ///
    /// Emits full `- name: description` lines when they fit; degrades to names only when over
    /// budget, and notes how many skills were left out if even the full name list exceeds the cap.
    pub fn system_block_within_budget(&self, max_tokens: usize) -> Option<String> {
        let full = self.system_block()?;
        if text_tokens(&full) <= max_tokens {
            return Some(full);
        }

        let prefix = "Available skills (call `read_skill`): ";
        let all_names: Vec<&str> = self.skills.iter().map(|s| s.name.as_str()).collect();
        let names_only = format!("{prefix}{}", all_names.join(", "));
        if text_tokens(&names_only) <= max_tokens {
            return Some(names_only);
        }

        let total = all_names.len();
        let mut chosen: Vec<&str> = Vec::new();
        for (idx, name) in all_names.iter().enumerate() {
            let remaining = total - (idx + 1);
            let mut candidate = String::from(prefix);
            if !chosen.is_empty() {
                candidate.push_str(&chosen.join(", "));
                candidate.push_str(", ");
            }
            candidate.push_str(name);
            if remaining > 0 {
                candidate.push_str(&format!(" (+{remaining} more not listed)"));
            }
            if text_tokens(&candidate) <= max_tokens {
                chosen.push(name);
            } else {
                break;
            }
        }

        let omitted = total - chosen.len();
        if chosen.is_empty() {
            Some(format!(
                "Available skills (call `read_skill`): {omitted} not listed"
            ))
        } else if omitted > 0 {
            Some(format!(
                "{prefix}{} (+{omitted} more not listed)",
                chosen.join(", ")
            ))
        } else {
            Some(format!("{prefix}{}", chosen.join(", ")))
        }
    }

    /// Read `SKILL.md` (when `rel_path` is `None`) or a companion file inside the skill folder.
    ///
    /// Never reads anything outside the skill's own canonical folder.
    pub fn read_file(
        &self,
        skill_name: &str,
        rel_path: Option<&str>,
        output_limit: usize,
    ) -> Result<(String, String), String> {
        let Some(skill) = self.find(skill_name) else {
            let known: Vec<&str> = self.skills.iter().map(|s| s.name.as_str()).collect();
            return Err(format!(
                "Unknown skill '{skill_name}'; available skills: {}.",
                if known.is_empty() {
                    "(none)".to_string()
                } else {
                    known.join(", ")
                }
            ));
        };

        let target_rel = rel_path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("SKILL.md");

        let confined = Workspace::new(&skill.root)
            .map_err(|e| format!("cannot open skill folder '{}': {e}", skill.name))?;
        let resolved = confined.resolve_existing(target_rel).map_err(|e| {
            format!("cannot read '{target_rel}' in skill '{}': {e}", skill.name)
        })?;

        if !resolved.is_file() {
            return Err(format!(
                "'{target_rel}' in skill '{}' is not a file",
                skill.name
            ));
        }

        let content = std::fs::read_to_string(&resolved).map_err(|e| {
            format!("failed reading '{target_rel}' in skill '{}': {e}", skill.name)
        })?;

        let display_rel = confined.display_path(&resolved);
        if content.len() > output_limit {
            let mut end = output_limit;
            while end > 0 && !content.is_char_boundary(end) {
                end -= 1;
            }
            let truncated = format!(
                "{}\n[... truncated to {output_limit} bytes of {} total ...]",
                &content[..end],
                content.len()
            );
            Ok((truncated, format!("read skill {}:{display_rel} (truncated)", skill.name)))
        } else {
            Ok((content, format!("read skill {}:{display_rel}", skill.name)))
        }
    }
}

/// Parse `name` and `description` from a `SKILL.md` YAML front-matter block (`---` ... `---`).
pub(crate) fn parse_skill_front_matter(raw: &str) -> Result<(String, String), String> {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return Err("SKILL.md is empty".to_string());
    };
    if first.trim() != "---" {
        return Err("SKILL.md must begin with YAML front matter ('---')".to_string());
    }

    let mut fm_lines = Vec::new();
    let mut closed = false;
    for line in lines {
        if line.trim() == "---" {
            closed = true;
            break;
        }
        fm_lines.push(line);
    }
    if !closed {
        return Err("SKILL.md front matter is missing closing '---'".to_string());
    }

    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut idx = 0usize;
    while idx < fm_lines.len() {
        let line = fm_lines[idx];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            idx += 1;
            continue;
        }
        // Skip indented sub-blocks (for example under `metadata:`).
        if line.starts_with(' ') || line.starts_with('\t') {
            idx += 1;
            continue;
        }
        let Some((key_raw, val_raw)) = line.split_once(':') else {
            return Err(format!("malformed front-matter line '{}'", trimmed));
        };
        let key = key_raw.trim();
        if key.is_empty() {
            return Err("empty key in SKILL.md front matter".to_string());
        }
        let val_trimmed = val_raw.trim();
        if val_trimmed == "|" || val_trimmed == ">" || val_trimmed == "|-" || val_trimmed == ">-" {
            let mut block = Vec::new();
            idx += 1;
            while idx < fm_lines.len() {
                let next_line = fm_lines[idx];
                if next_line.starts_with(' ') || next_line.starts_with('\t') {
                    block.push(next_line.trim());
                    idx += 1;
                } else if next_line.trim().is_empty() {
                    block.push("");
                    idx += 1;
                } else {
                    break;
                }
            }
            let joined = if val_trimmed.starts_with('>') {
                block.join(" ").trim().to_string()
            } else {
                block.join("\n").trim().to_string()
            };
            fields.insert(key.to_string(), joined);
            continue;
        }
        if !val_trimmed.is_empty() {
            let parsed = parse_yaml_scalar(val_trimmed)?;
            fields.insert(key.to_string(), parsed);
        }
        idx += 1;
    }

    let name = fields
        .get("name")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "SKILL.md front matter is missing a non-empty 'name'".to_string())?;
    let description = fields
        .get("description")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "SKILL.md front matter is missing a non-empty 'description'".to_string())?;

    Ok((name, description))
}

fn parse_yaml_scalar(raw: &str) -> Result<String, String> {
    if raw.starts_with('"') {
        return parse_double_quoted(raw);
    }
    if raw.starts_with('\'') {
        return parse_single_quoted(raw);
    }
    // Strip trailing inline comment preceded by whitespace.
    let bytes = raw.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') {
            return Ok(raw[..i].trim_end().to_string());
        }
    }
    Ok(raw.trim().to_string())
}

fn parse_double_quoted(s: &str) -> Result<String, String> {
    let mut chars = s.chars();
    let _ = chars.next();
    let mut out = String::new();
    let mut closed = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                closed = true;
                break;
            }
            '\\' => {
                let esc = chars
                    .next()
                    .ok_or_else(|| "unterminated escape in double-quoted string".to_string())?;
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    _ => {
                        out.push('\\');
                        out.push(esc);
                    }
                }
            }
            _ => out.push(c),
        }
    }
    if !closed {
        return Err("unterminated double-quoted string in front matter".to_string());
    }
    let rest = chars.as_str().trim();
    if !rest.is_empty() && !rest.starts_with('#') {
        return Err("unexpected trailing characters after double-quoted string".to_string());
    }
    Ok(out)
}

fn parse_single_quoted(s: &str) -> Result<String, String> {
    let mut chars = s.chars().peekable();
    let _ = chars.next();
    let mut out = String::new();
    let mut closed = false;
    while let Some(c) = chars.next() {
        if c == '\'' {
            if chars.peek() == Some(&'\'') {
                chars.next();
                out.push('\'');
            } else {
                closed = true;
                break;
            }
        } else {
            out.push(c);
        }
    }
    if !closed {
        return Err("unterminated single-quoted string in front matter".to_string());
    }
    let rest: String = chars.collect();
    let rest = rest.trim();
    if !rest.is_empty() && !rest.starts_with('#') {
        return Err("unexpected trailing characters after single-quoted string".to_string());
    }
    Ok(out)
}

fn text_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

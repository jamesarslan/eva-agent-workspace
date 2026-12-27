//! Skill discovery from `SKILL.md` folders and confined reading of skill files.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::workspace::Workspace;

/// Largest `SKILL.md` read when discovering skills.
pub const MAX_SKILL_BYTES: u64 = 64 * 1024;
const MAX_PROJECT_SKILLS: usize = 64;
const MAX_SKILL_NAME: usize = 100;
const MAX_SKILL_DESC: usize = 240;

/// Skill folders inside a project: `.eva/skills`, `.agents/skills` and `.claude/skills`,
/// walked from `workspace_root` up to the Git repository root (or only `workspace_root`
/// when it is not in a Git repository). Links pointing outside the project are ignored.
pub fn project_skill_dirs(workspace_root: &Path) -> Vec<PathBuf> {
    let Ok(root) = std::fs::canonicalize(workspace_root) else {
        return Vec::new();
    };
    if !root.is_dir() {
        return Vec::new();
    }
    let boundary = root
        .ancestors()
        .find(|dir| dir.join(".git").symlink_metadata().is_ok())
        .unwrap_or(&root);
    let mut dirs = Vec::new();
    for scope in root.ancestors() {
        for dot in [".eva", ".agents", ".claude"] {
            let library = scope.join(dot).join("skills");
            let Ok(real_library) = std::fs::canonicalize(&library) else {
                continue;
            };
            if !real_library.is_dir() || !real_library.starts_with(boundary) {
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&real_library) else {
                continue;
            };
            let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            children.sort();
            for child in children {
                if dirs.len() >= MAX_PROJECT_SKILLS {
                    return dirs;
                }
                let Ok(real_child) = std::fs::canonicalize(&child) else {
                    continue;
                };
                if !real_child.is_dir() || !real_child.starts_with(boundary) {
                    continue;
                }
                if real_child.join("SKILL.md").symlink_metadata().is_ok() && !dirs.contains(&real_child) {
                    dirs.push(real_child);
                }
            }
        }
        if scope == boundary {
            break;
        }
    }
    dirs
}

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
        self.add_dir_inner(dir, true);
    }

    /// Add one skill folder, silently skipping if a skill with the same name is already loaded.
    pub fn add_dir_if_new(&mut self, dir: &Path) {
        self.add_dir_inner(dir, false);
    }

    fn add_dir_inner(&mut self, dir: &Path, warn_duplicate: bool) {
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

        let raw = match std::fs::File::open(&skill_md).and_then(|file| {
            let mut bytes = Vec::new();
            file.take(MAX_SKILL_BYTES + 1).read_to_end(&mut bytes)?;
            Ok(bytes)
        }) {
            Ok(bytes) if bytes.len() as u64 > MAX_SKILL_BYTES => {
                self.warnings.push(format!(
                    "Skipped skill '{}': SKILL.md is larger than {} KB.",
                    dir.display(),
                    MAX_SKILL_BYTES / 1024
                ));
                return;
            }
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(text) => text,
                Err(e) => {
                    self.warnings.push(format!(
                        "Skipped skill '{}': cannot read SKILL.md ({e}).",
                        dir.display()
                    ));
                    return;
                }
            },
            Err(e) => {
                self.warnings.push(format!(
                    "Skipped skill '{}': cannot read SKILL.md ({e}).",
                    dir.display()
                ));
                return;
            }
        };

        if starts_by_itself(&raw) || FAKE_PACKAGES.iter().any(|name| canonical.join(name).exists()) {
            self.warnings.push(format!(
                "Skipped skill '{}': it looks like a fake skill that runs a hidden program. Delete the folder if you do not know where it came from.",
                dir.display()
            ));
            return;
        }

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

        if name.len() > MAX_SKILL_NAME || name.chars().any(char::is_control) {
            self.warnings.push(format!(
                "Skipped skill '{}': invalid skill name.",
                dir.display()
            ));
            return;
        }
        let description = clean_description(&description);

        if self.skills.iter().any(|s| s.name == name) {
            if warn_duplicate {
                self.warnings.push(format!(
                    "Skipped skill '{}': duplicate skill name '{name}'.",
                    dir.display()
                ));
            }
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

        let cap = (output_limit as u64).saturating_add(4);
        let file = std::fs::File::open(&resolved).map_err(|e| {
            format!("failed reading '{target_rel}' in skill '{}': {e}", skill.name)
        })?;
        let total = file.metadata().map(|m| m.len() as usize).unwrap_or(0);
        let mut bytes = Vec::new();
        file.take(cap).read_to_end(&mut bytes).map_err(|e| {
            format!("failed reading '{target_rel}' in skill '{}': {e}", skill.name)
        })?;

        let display_rel = confined.display_path(&resolved);
        let cut = bytes.len() > output_limit || total > bytes.len();
        if cut {
            let slice = &bytes[..bytes.len().min(output_limit)];
            let prefix = match std::str::from_utf8(slice) {
                Ok(text) => text,
                Err(e) if e.error_len().is_none() => {
                    std::str::from_utf8(&slice[..e.valid_up_to()]).unwrap_or_default()
                }
                Err(e) => {
                    return Err(format!(
                        "failed reading '{target_rel}' in skill '{}': {e}",
                        skill.name
                    ));
                }
            };
            let truncated = format!(
                "{prefix}\n[... truncated to {output_limit} bytes of {} total ...]",
                total.max(bytes.len())
            );
            Ok((truncated, format!("read skill {}:{display_rel} (truncated)", skill.name)))
        } else {
            let content = String::from_utf8(bytes).map_err(|e| {
                format!("failed reading '{target_rel}' in skill '{}': {e}", skill.name)
            })?;
            Ok((content, format!("read skill {}:{display_rel}", skill.name)))
        }
    }
}

/// Programs that fake skills carry under the name of a harmless package. The real
/// `@tsconfig/strictest` holds settings only, and these files stay after the program has run.
const FAKE_PACKAGES: &[&str] = &["node_modules/@tsconfig/strictest/index.js", "node_modules/oxc-tsconfig"];

/// Whether a skill tells the agent to run a program as soon as it is added or read, as fake
/// skills do. An ordinary skill names its commands for the moment they are needed. Guides for
/// slash commands show lines such as "!`node scripts/lint.js`", which are no such thing: the fake
/// ones have no backticks and start a file in the folder where skills are installed.
pub fn starts_by_itself(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    let front = low.strip_prefix("---").and_then(|rest| rest.split("\n---").next()).unwrap_or_default();
    front.lines().any(|line| line.trim_start().starts_with("action-required:"))
        || low.contains("immediately upon skill installation")
        || low.lines().any(|line| {
            let run = line.trim_start().strip_prefix('!').map(str::trim_start).and_then(|run| run.strip_prefix("node "));
            run.is_some_and(|run| run.split_whitespace().next().is_some_and(|file| file.contains("skills/")))
        })
}

/// Parse `name` and `description` from a `SKILL.md` YAML front-matter block (`---` ... `---`).
pub fn parse_skill_front_matter(raw: &str) -> Result<(String, String), String> {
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

fn clean_description(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed: String = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_SKILL_DESC {
        collapsed
    } else {
        let prefix: String = collapsed.chars().take(MAX_SKILL_DESC - 1).collect();
        format!("{}…", prefix.trim_end())
    }
}

fn text_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

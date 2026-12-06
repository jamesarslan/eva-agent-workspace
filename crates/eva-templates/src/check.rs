use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use crate::render::{extract_placeholders, is_valid_blank_name};
use crate::types::{CheckIssue, CheckResult, Template, TemplateError};

fn offset_to_line(raw: &str, offset: usize) -> usize {
    let clamped = offset.min(raw.len());
    raw[..clamped].bytes().filter(|&b| b == b'\n').count() + 1
}

fn find_key_line(raw: &str, key: &str) -> usize {
    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix(key) {
            let after = rest.trim_start();
            if after.starts_with('=') {
                return idx + 1;
            }
        }
    }
    1
}

fn find_substring_line(raw: &str, needle: &str, fallback: usize) -> usize {
    for (idx, line) in raw.lines().enumerate() {
        if line.contains(needle) {
            return idx + 1;
        }
    }
    fallback
}

fn find_blank_line(raw: &str, blank_index: usize, key: Option<&str>) -> usize {
    let mut current = 0usize;
    let mut in_target = false;
    let mut header_line = 1usize;

    for (idx, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed == "[[blanks]]" {
            if current == blank_index {
                in_target = true;
                header_line = idx + 1;
                if key.is_none() {
                    return header_line;
                }
            } else if in_target {
                break;
            }
            current += 1;
        } else if in_target {
            if trimmed.starts_with('[') {
                break;
            }
            if let Some(k) = key {
                if let Some(rest) = trimmed.strip_prefix(k) {
                    if rest.trim_start().starts_with('=') {
                        return idx + 1;
                    }
                }
            }
        }
    }

    header_line
}

fn is_valid_template_id(id: &str) -> bool {
    let mut chars = id.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Parse and validate a template TOML string, returning the template or the first mistake with its 1-based line number.
pub fn parse_and_validate(raw: &str) -> Result<Template, CheckIssue> {
    let template: Template = toml::from_str(raw).map_err(|err| {
        let line = err
            .span()
            .map(|span| offset_to_line(raw, span.start))
            .unwrap_or(1);
        CheckIssue {
            line,
            message: err.message().to_string(),
        }
    })?;

    if template.id.trim().is_empty() {
        return Err(CheckIssue {
            line: find_key_line(raw, "id"),
            message: "Template 'id' cannot be empty.".to_string(),
        });
    }
    if !is_valid_template_id(&template.id) {
        return Err(CheckIssue {
            line: find_key_line(raw, "id"),
            message: format!(
                "Template id '{}' must start with a letter or digit and use only letters, digits, '-' or '_'.",
                template.id
            ),
        });
    }
    if template.title.trim().is_empty() {
        return Err(CheckIssue {
            line: find_key_line(raw, "title"),
            message: "Template 'title' cannot be empty.".to_string(),
        });
    }
    if template.description.trim().is_empty() {
        return Err(CheckIssue {
            line: find_key_line(raw, "description"),
            message: "Template 'description' cannot be empty.".to_string(),
        });
    }
    if template.description.contains('\n') || template.description.contains('\r') {
        return Err(CheckIssue {
            line: find_key_line(raw, "description"),
            message: "Template 'description' must be a single line.".to_string(),
        });
    }
    if template.words.trim().is_empty() {
        return Err(CheckIssue {
            line: find_key_line(raw, "words"),
            message: "Template 'words' cannot be empty.".to_string(),
        });
    }

    for pack in &template.needs.packs {
        if pack.trim().is_empty() {
            return Err(CheckIssue {
                line: find_key_line(raw, "packs"),
                message: "Template 'needs.packs' contains an empty pack id.".to_string(),
            });
        }
    }
    for plugin in &template.needs.plugins {
        if plugin.trim().is_empty() {
            return Err(CheckIssue {
                line: find_key_line(raw, "plugins"),
                message: "Template 'needs.plugins' contains an empty plugin id.".to_string(),
            });
        }
    }

    let mut declared = BTreeSet::new();
    for (idx, blank) in template.blanks.iter().enumerate() {
        if blank.name.trim().is_empty() {
            return Err(CheckIssue {
                line: find_blank_line(raw, idx, Some("name")),
                message: "Blank 'name' cannot be empty.".to_string(),
            });
        }
        if !is_valid_blank_name(&blank.name) {
            return Err(CheckIssue {
                line: find_blank_line(raw, idx, Some("name")),
                message: format!(
                    "Blank name '{}' must start with a letter or '_' and use only letters, digits, '_' or '-'.",
                    blank.name
                ),
            });
        }
        if !declared.insert(blank.name.clone()) {
            return Err(CheckIssue {
                line: find_blank_line(raw, idx, Some("name")),
                message: format!("Blank '{}' is declared more than once.", blank.name),
            });
        }
        if blank.question.trim().is_empty() {
            return Err(CheckIssue {
                line: find_blank_line(raw, idx, Some("question")),
                message: format!("Blank '{}' is missing its question.", blank.name),
            });
        }
    }

    let used = extract_placeholders(&template.words);
    let words_line = find_key_line(raw, "words");
    for name in &used {
        if !declared.contains(name) {
            let token = format!("{{{name}}}");
            return Err(CheckIssue {
                line: find_substring_line(raw, &token, words_line),
                message: format!(
                    "Placeholder '{{{name}}}' appears in 'words' but is not declared in [[blanks]]."
                ),
            });
        }
    }

    let used_set: BTreeSet<&str> = used.iter().map(String::as_str).collect();
    for (idx, blank) in template.blanks.iter().enumerate() {
        if !used_set.contains(blank.name.as_str()) {
            return Err(CheckIssue {
                line: find_blank_line(raw, idx, Some("name")),
                message: format!(
                    "Blank '{}' is declared in [[blanks]] but does not appear as '{{{}}}' in 'words'.",
                    blank.name, blank.name
                ),
            });
        }
    }

    Ok(template)
}

/// Check a template TOML string and report whether it is valid or the line of the first mistake.
pub fn check_str(raw: &str) -> CheckResult {
    match parse_and_validate(raw) {
        Ok(template) => CheckResult {
            ok: true,
            template_id: Some(template.id),
            issue: None,
        },
        Err(issue) => CheckResult {
            ok: false,
            template_id: None,
            issue: Some(issue),
        },
    }
}

/// Read and check a template TOML file on disk.
pub fn check_file(path: &Path) -> Result<CheckResult, TemplateError> {
    let raw = fs::read_to_string(path).map_err(|err| {
        TemplateError::Io(format!(
            "Could not read template file {}: {err}",
            path.display()
        ))
    })?;
    Ok(check_str(&raw))
}

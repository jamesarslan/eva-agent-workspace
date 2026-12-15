use std::collections::{BTreeMap, BTreeSet};

use crate::types::{FilledTemplate, Template, TemplateError};

/// Returns whether `name` is a valid blank identifier (`[A-Za-z_][A-Za-z0-9_-]*`).
pub(crate) fn is_valid_blank_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Extract unique `{name}` placeholder names from `words` in order of first appearance.
///
/// Escaped `{{` and `}}` sequences are skipped so templates can include literal braces.
pub fn extract_placeholders(words: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut ordered = Vec::new();
    let bytes = words.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'{' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                i += 2;
                continue;
            }
            if let Some(close_rel) = words[i + 1..].find('}') {
                let candidate = &words[i + 1..i + 1 + close_rel];
                if is_valid_blank_name(candidate) {
                    if seen.insert(candidate.to_string()) {
                        ordered.push(candidate.to_string());
                    }
                    i += close_rel + 2;
                    continue;
                }
            }
        } else if bytes[i] == b'}' && i + 1 < bytes.len() && bytes[i + 1] == b'}' {
            i += 2;
            continue;
        }
        i += 1;
    }

    ordered
}

/// Fill a template's blanks using `provided` values and each blank's optional default.
///
/// Empty or whitespace-only answers use the default, just like pressing Enter in the CLI.
/// Returns `TemplateError::MissingBlanks` for unanswered blanks without a default.
pub fn fill_template(
    template: &Template,
    provided: &BTreeMap<String, String>,
) -> Result<FilledTemplate, TemplateError> {
    fill(template, provided, usize::MAX)
}

/// Bound the expanded preview too. A single answer can appear many times.
pub fn fill_preview(
    template: &Template,
    provided: &BTreeMap<String, String>,
) -> Result<FilledTemplate, TemplateError> {
    fill(template, provided, 2 * 1024 * 1024)
}

fn fill(
    template: &Template,
    provided: &BTreeMap<String, String>,
    limit: usize,
) -> Result<FilledTemplate, TemplateError> {
    let mut values = BTreeMap::new();
    let mut missing = Vec::new();

    for blank in &template.blanks {
        if let Some(val) = provided.get(&blank.name).filter(|v| !v.trim().is_empty()) {
            values.insert(blank.name.clone(), val.clone());
        } else if let Some(default) = &blank.default {
            values.insert(blank.name.clone(), default.clone());
        } else {
            missing.push(blank.name.clone());
        }
    }

    if !missing.is_empty() {
        return Err(TemplateError::MissingBlanks(missing));
    }

    let rendered = substitute_placeholders(&template.words, &values, limit)?;

    Ok(FilledTemplate {
        id: template.id.clone(),
        title: template.title.clone(),
        kind: template.kind,
        level: template.level,
        action: template.effective_action(),
        words: rendered,
        values,
    })
}

fn substitute_placeholders(
    words: &str,
    values: &BTreeMap<String, String>,
    limit: usize,
) -> Result<String, TemplateError> {
    let mut out = String::with_capacity(words.len().min(limit));
    let bytes = words.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if out.len() > limit {
            return Err(TemplateError::PreviewTooLarge);
        }
        if bytes[i] == b'{' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                out.push('{');
                i += 2;
                continue;
            }
            if let Some(close_rel) = words[i + 1..].find('}') {
                let candidate = &words[i + 1..i + 1 + close_rel];
                if let Some(val) = values.get(candidate) {
                    if val.len() > limit - out.len() {
                        return Err(TemplateError::PreviewTooLarge);
                    }
                    out.push_str(val);
                    i += close_rel + 2;
                    continue;
                }
            }
        } else if bytes[i] == b'}' && i + 1 < bytes.len() && bytes[i + 1] == b'}' {
            out.push('}');
            i += 2;
            continue;
        }

        let ch = words[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }

    if out.len() > limit {
        return Err(TemplateError::PreviewTooLarge);
    }
    Ok(out)
}

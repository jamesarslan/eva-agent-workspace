use std::collections::BTreeMap;

use crate::paths::{is_printable_str, plain};
use crate::types::MAX_BODY_LINES;

const FRONT_KEYS: &[&str] = &["name", "description", "license", "compatibility", "metadata"];

#[derive(Debug, Clone, PartialEq, Eq)]
enum YamlValue {
    Str(String),
    Map(BTreeMap<String, YamlValue>),
    Other,
}

fn is_valid_calendar_date(y: u32, m: u32, d: u32) -> bool {
    if !(1..=12).contains(&m) || d == 0 {
        return false;
    }
    let leap = (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0);
    let max_d = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => return false,
    };
    d <= max_d
}

/// Checks if a plain scalar looks like `YYYY-MM-DD`.
/// Returns `Some(true)` if valid date (non-string in YAML 1.1), `Some(false)` if impossible date (invalid YAML).
fn check_iso_date(s: &str) -> Option<bool> {
    let bytes = s.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    if !bytes[0..4].iter().all(|b| b.is_ascii_digit())
        || !bytes[5..7].iter().all(|b| b.is_ascii_digit())
        || !bytes[8..10].iter().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let y: u32 = s[0..4].parse().ok()?;
    let m: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    Some(is_valid_calendar_date(y, m, d))
}

fn strip_plain_comment(s: &str) -> &str {
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') {
            return s[..i].trim_end();
        }
    }
    s.trim_end()
}

fn parse_double_quoted(s: &str) -> Result<String, ()> {
    let mut chars = s.chars();
    if chars.next() != Some('"') {
        return Err(());
    }
    let mut out = String::new();
    let mut closed = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                closed = true;
                break;
            }
            '\\' => {
                let esc = chars.next().ok_or(())?;
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '0' => out.push('\0'),
                    'b' => out.push('\u{0008}'),
                    'f' => out.push('\u{000C}'),
                    ' ' => out.push(' '),
                    'u' => {
                        let hex: String = chars.by_ref().take(4).collect();
                        if hex.len() != 4 {
                            return Err(());
                        }
                        let cp = u32::from_str_radix(&hex, 16).map_err(|_| ())?;
                        out.push(char::from_u32(cp).ok_or(())?);
                    }
                    _ => return Err(()),
                }
            }
            _ => out.push(c),
        }
    }
    if !closed {
        return Err(());
    }
    let rest = chars.as_str().trim();
    if !rest.is_empty() && !rest.starts_with('#') {
        return Err(());
    }
    Ok(out)
}

fn parse_single_quoted(s: &str) -> Result<String, ()> {
    let mut chars = s.chars().peekable();
    if chars.next() != Some('\'') {
        return Err(());
    }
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
        return Err(());
    }
    let rest: String = chars.collect();
    let rest = rest.trim();
    if !rest.is_empty() && !rest.starts_with('#') {
        return Err(());
    }
    Ok(out)
}

fn parse_scalar(raw: &str) -> Result<YamlValue, ()> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Ok(YamlValue::Other);
    }
    if trimmed.starts_with('"') {
        return parse_double_quoted(trimmed).map(YamlValue::Str);
    }
    if trimmed.starts_with('\'') {
        return parse_single_quoted(trimmed).map(YamlValue::Str);
    }
    if trimmed == "{}" {
        return Ok(YamlValue::Map(BTreeMap::new()));
    }
    if trimmed.starts_with('[') || trimmed.starts_with('{') {
        return Ok(YamlValue::Other);
    }
    // Plain scalar: strip inline comment
    let val = strip_plain_comment(trimmed);
    // PyYAML rejects `: ` or trailing `:` in plain mapping values
    if val.contains(": ") || val.ends_with(':') {
        return Err(());
    }
    // Check YAML 1.1 ISO dates
    if let Some(valid) = check_iso_date(val) {
        return if valid {
            Ok(YamlValue::Other)
        } else {
            Err(())
        };
    }
    // YAML 1.1 booleans / null / numbers are not strings in PyYAML safe_load
    let lower = val.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "~"
    ) {
        return Ok(YamlValue::Other);
    }
    if val.parse::<i64>().is_ok() || val.parse::<f64>().is_ok() {
        return Ok(YamlValue::Other);
    }
    Ok(YamlValue::Str(val.to_string()))
}

fn split_key_value(line: &str) -> Result<(&str, &str), ()> {
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b':' && (i + 1 == bytes.len() || bytes[i + 1] == b' ' || bytes[i + 1] == b'\t') {
            let key = line[..i].trim();
            if key.is_empty() {
                return Err(());
            }
            let val = if i + 1 < bytes.len() {
                &line[i + 1..]
            } else {
                ""
            };
            return Ok((key, val));
        }
    }
    Err(())
}

fn parse_yaml_mapping(lines: &[&str]) -> Result<BTreeMap<String, YamlValue>, ()> {
    let mut map = BTreeMap::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            i += 1;
            continue;
        }
        // Top-level mapping entries must not be indented
        if line.starts_with(' ') || line.starts_with('\t') {
            return Err(());
        }
        let (key, rest) = split_key_value(line)?;
        let rest_trimmed = rest.trim();
        if rest_trimmed.is_empty() || rest_trimmed.starts_with('#') {
            // Check for nested indented block
            i += 1;
            let mut sub_lines = Vec::new();
            let mut base_indent: Option<usize> = None;
            while i < lines.len() {
                let sub = lines[i];
                let sub_trimmed = sub.trim();
                if sub_trimmed.is_empty() || sub_trimmed.starts_with('#') {
                    i += 1;
                    continue;
                }
                let indent = sub.len() - sub.trim_start_matches(' ').len();
                if indent == 0 {
                    break;
                }
                if sub.starts_with('\t') {
                    return Err(());
                }
                match base_indent {
                    None => base_indent = Some(indent),
                    Some(expected) if indent != expected => return Err(()),
                    _ => {}
                }
                sub_lines.push(&sub[indent..]);
                i += 1;
            }
            if sub_lines.is_empty() {
                map.insert(key.to_string(), YamlValue::Other);
            } else {
                let mut nested = BTreeMap::new();
                for sub_line in sub_lines {
                    let (sk, sr) = split_key_value(sub_line)?;
                    let sv = parse_scalar(sr)?;
                    nested.insert(sk.to_string(), sv);
                }
                map.insert(key.to_string(), YamlValue::Map(nested));
            }
        } else {
            let val = parse_scalar(rest_trimmed)?;
            map.insert(key.to_string(), val);
            i += 1;
        }
    }
    if map.is_empty() {
        return Err(());
    }
    Ok(map)
}

/// Validate `SKILL.md` front matter and body length, returning the trimmed description.
pub fn skill_description(name: &str, text: &str, where_path: &str) -> Result<String, String> {
    let lines: Vec<&str> = text.split('\n').collect();
    let end = lines
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, line)| line.trim() == "---")
        .map(|(i, _)| i);
    let Some(end) = end.filter(|_| lines.first().is_some_and(|l| l.trim() == "---")) else {
        return Err(format!(
            "{where_path}/SKILL.md must start with front matter between two --- lines"
        ));
    };

    let meta = parse_yaml_mapping(&lines[1..end])
        .map_err(|()| format!("{where_path}/SKILL.md has front matter that is not valid YAML"))?;

    let body_joined = lines[end + 1..].join("\n");
    let body_lines = body_joined.trim_matches('\n').split('\n').count();

    for key in meta.keys() {
        if !FRONT_KEYS.contains(&key.as_str()) {
            return Err(format!(
                "{where_path}/SKILL.md uses the front-matter key {}, which not every agent accepts",
                plain(key, 60)
            ));
        }
    }

    match meta.get("name") {
        Some(YamlValue::Str(s)) if s == name => {}
        _ => {
            return Err(format!(
                "{where_path}/SKILL.md must be named {name}, like its folder"
            ));
        }
    }

    let description = match meta.get("description") {
        Some(YamlValue::Str(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > 200
                || !is_printable_str(trimmed)
            {
                return Err(format!(
                    "{where_path}/SKILL.md needs a description of at most 200 characters"
                ));
            }
            trimmed.to_string()
        }
        _ => {
            return Err(format!(
                "{where_path}/SKILL.md needs a description of at most 200 characters"
            ));
        }
    };

    match meta.get("license") {
        Some(YamlValue::Str(s)) if s == "LicenseRef-MITNC-1.0" => {}
        _ => {
            return Err(format!("{where_path}/SKILL.md must say license: LicenseRef-MITNC-1.0"));
        }
    }

    if let Some(compat) = meta.get("compatibility") {
        match compat {
            YamlValue::Str(s) if !s.is_empty() && s.chars().count() <= 500 => {}
            _ => {
                return Err(format!(
                    "{where_path}/SKILL.md has a compatibility line that is not short text"
                ));
            }
        }
    }

    if let Some(metadata) = meta.get("metadata") {
        match metadata {
            YamlValue::Map(m) if m.values().all(|v| matches!(v, YamlValue::Str(_))) => {}
            _ => {
                return Err(format!(
                    "{where_path}/SKILL.md metadata must map text to text"
                ));
            }
        }
    }

    if body_lines > MAX_BODY_LINES {
        return Err(format!(
            "{where_path}/SKILL.md has more than {MAX_BODY_LINES} lines after its front matter"
        ));
    }

    Ok(description)
}

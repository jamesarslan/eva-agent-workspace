//! Plain-language start and finish phrases for harness tools.
//!
//! Built from each tool's arguments and result, never from internal tool names.

use std::collections::BTreeSet;

use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use serde_json::Value;

/// Extract only the host portion of a URL for display, stripping scheme, credentials, port,
/// path, query string, and fragment. Never returns a query string.
pub fn url_host_only(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "a web page".to_string();
    }
    let after_scheme = match trimmed.find("://") {
        Some(idx) => &trimmed[idx + 3..],
        None => trimmed,
    };
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    let host_port = match authority.rsplit_once('@') {
        Some((_, hp)) => hp,
        None => authority,
    };
    let host = if let Some(rest) = host_port.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        match host_port.rsplit_once(':') {
            Some((h, port)) if !h.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h,
            _ => host_port,
        }
    };
    let host = host.trim();
    if host.is_empty() {
        "a web page".to_string()
    } else {
        host.to_string()
    }
}

fn clip_phrase(s: &str, max_chars: usize) -> String {
    let collapsed: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= max_chars {
        collapsed
    } else {
        let prefix: String = collapsed.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{}…", prefix.trim_end())
    }
}

fn clean_rel_path(raw: Option<&str>) -> Option<String> {
    let p = raw?.trim();
    if p.is_empty() || p == "." || p == "./" {
        return None;
    }
    let trimmed = p.strip_prefix("./").unwrap_or(p).trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        None
    } else {
        Some(clip_phrase(trimmed, 60))
    }
}

fn command_preview(args: &Value) -> String {
    let program = args
        .get("program")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("a command");
    let mut parts = vec![program.to_string()];
    if let Some(arr) = args.get("args").and_then(Value::as_array) {
        for item in arr.iter().take(3) {
            if let Some(s) = item.as_str() {
                if !s.is_empty() {
                    parts.push(s.to_string());
                }
            }
        }
    }
    clip_phrase(&parts.join(" "), 50)
}

/// Build a plain-language phrase describing a tool call that is about to start.
pub fn tool_start_phrase(tool_name: &str, args: &Value, fallback: &str) -> String {
    match tool_name {
        "list_dir" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Listing {path}"),
            None => "Listing the workspace folder".to_string(),
        },
        "read_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Reading {path}"),
            None => "Reading a file".to_string(),
        },
        "write_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Writing {path}"),
            None => "Writing a file".to_string(),
        },
        "edit_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Editing {path}"),
            None => "Editing a file".to_string(),
        },
        "search_files" => {
            let q = args
                .get("query")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(s, 40))
                .filter(|s| !s.is_empty());
            let dir = clean_rel_path(args.get("path").and_then(Value::as_str));
            match (q, dir) {
                (Some(q), Some(dir)) => format!("Searching for {q} in {dir}"),
                (Some(q), None) => format!("Searching for {q}"),
                (None, Some(dir)) => format!("Searching in {dir}"),
                (None, None) => "Searching workspace files".to_string(),
            }
        }
        "run_command" => format!("Running {}", command_preview(args)),
        "read_skill" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(s, 40))
                .filter(|s| !s.is_empty());
            match name {
                Some(n) => format!("Opening the skill {n}"),
                None => "Opening a skill".to_string(),
            }
        }
        "load_tools" => "Loading additional tools".to_string(),
        "read_page" => {
            let host = args
                .get("url")
                .and_then(Value::as_str)
                .map(url_host_only)
                .unwrap_or_else(|| "a web page".to_string());
            format!("Reading {host}")
        }
        "search_web" => {
            let q = args
                .get("query")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(s, 45))
                .filter(|s| !s.is_empty());
            match q {
                Some(q) => format!("Searching the web for {q}"),
                None => "Searching the web".to_string(),
            }
        }
        _ => {
            let clean = clip_phrase(fallback, 70);
            if clean.is_empty() {
                "Using a tool".to_string()
            } else {
                clean
            }
        }
    }
}

/// Build a plain-language phrase describing a completed tool call.
pub fn tool_finish_phrase(tool_name: &str, args: &Value, output: &ToolOutput) -> String {
    if output.is_error {
        return failure_phrase(tool_name, args, output);
    }

    match tool_name {
        "list_dir" => {
            let count = count_list_entries(&output.content);
            let dir = clean_rel_path(args.get("path").and_then(Value::as_str));
            match (count, dir) {
                (0, None) => "Workspace folder is empty".to_string(),
                (0, Some(d)) => format!("{d} is empty"),
                (1, None) => "Listed 1 item in the workspace folder".to_string(),
                (1, Some(d)) => format!("Listed 1 item in {d}"),
                (n, None) => format!("Listed {n} items in the workspace folder"),
                (n, Some(d)) => format!("Listed {n} items in {d}"),
            }
        }
        "read_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Read {path}"),
            None => "Read a file".to_string(),
        },
        "write_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Wrote {path}"),
            None => "Wrote a file".to_string(),
        },
        "edit_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Edited {path}"),
            None => "Edited a file".to_string(),
        },
        "search_files" => {
            let files = count_matched_files(&output.content);
            if files == 0 {
                return "Nothing found".to_string();
            }
            let q = args
                .get("query")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(s, 40))
                .filter(|s| !s.is_empty());
            let unit = if files == 1 { "file" } else { "files" };
            match q {
                Some(q) => format!("Searched for {q} in {files} {unit}"),
                None => format!("Found matches in {files} {unit}"),
            }
        }
        "run_command" => format!("Ran {}", command_preview(args)),
        "read_skill" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(s, 40))
                .filter(|s| !s.is_empty());
            match name {
                Some(n) => format!("Opened the skill {n}"),
                None => "Opened a skill".to_string(),
            }
        }
        "load_tools" => "Loaded additional tools".to_string(),
        "read_page" => {
            let host = args
                .get("url")
                .and_then(Value::as_str)
                .map(url_host_only)
                .unwrap_or_else(|| "a web page".to_string());
            format!("Read {host}")
        }
        "search_web" => {
            let trimmed = output.content.trim();
            if trimmed.is_empty()
                || trimmed.starts_with("No web results")
                || output.summary.starts_with("0 ")
            {
                return "Nothing found".to_string();
            }
            let q = args
                .get("query")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(s, 45))
                .filter(|s| !s.is_empty());
            match q {
                Some(q) => format!("Searched the web for {q}"),
                None => "Searched the web".to_string(),
            }
        }
        _ => {
            let clean = clip_phrase(&output.summary, 70);
            if clean.is_empty() {
                "Finished tool step".to_string()
            } else {
                clean
            }
        }
    }
}

fn failure_phrase(tool_name: &str, args: &Value, output: &ToolOutput) -> String {
    let raw_summary = output
        .summary
        .trim()
        .strip_prefix("Error:")
        .unwrap_or(output.summary.trim());
    let reason = clip_phrase(raw_summary, 70);
    match tool_name {
        "read_page" => {
            let host = args
                .get("url")
                .and_then(Value::as_str)
                .map(url_host_only)
                .unwrap_or_else(|| "that page".to_string());
            let combined_lower = format!(
                "{} {}",
                raw_summary.to_ascii_lowercase(),
                output.content.to_ascii_lowercase()
            );
            if is_blocked_private_address_error(&combined_lower) {
                return format!(
                    "Could not read {host}: Eva does not read addresses on this computer or your private network"
                );
            }
            if reason.is_empty() {
                format!("Could not read {host}")
            } else {
                format!("Could not read {host}: {}", strip_query_from_text(&reason))
            }
        }
        "search_web" => {
            if reason.is_empty() {
                "Web search failed".to_string()
            } else {
                format!("Web search failed: {}", strip_query_from_text(&reason))
            }
        }
        "read_skill" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(s, 40))
                .filter(|s| !s.is_empty());
            match name {
                Some(n) => format!("Could not open the skill {n}"),
                None => "Could not open that skill".to_string(),
            }
        }
        _ => {
            if reason.is_empty() {
                "Could not finish that step".to_string()
            } else {
                strip_query_from_text(&reason)
            }
        }
    }
}

fn is_blocked_private_address_error(lower: &str) -> bool {
    lower.contains("refused to connect to")
        || lower.contains("address is not allowed")
        || lower.contains("non-public")
        || lower.contains("private network")
}

fn strip_query_from_text(text: &str) -> String {
    let mut words = Vec::new();
    for word in text.split_whitespace() {
        if word.contains("://") {
            let trimmed = word.trim_matches(|c: char| matches!(c, '\'' | '"' | '(' | ')' | ',' | ';' | '.'));
            let host = url_host_only(trimmed);
            words.push(host);
        } else {
            words.push(word.to_string());
        }
    }
    words.join(" ")
}

fn count_list_entries(content: &str) -> usize {
    let trimmed = content.trim();
    if trimmed.is_empty() || trimmed == "(empty directory)" {
        return 0;
    }
    trimmed
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
}

fn count_matched_files(content: &str) -> usize {
    let trimmed = content.trim();
    if trimmed.is_empty() || trimmed == "No matches found." {
        return 0;
    }
    let mut files = BTreeSet::new();
    for line in trimmed.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('[') {
            continue;
        }
        if let Some((path, rest)) = t.split_once(':') {
            if !path.is_empty() && rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                files.insert(path);
            }
        }
    }
    files.len()
}

/// Rewrite a harness approval refusal (`"The user refused to run <tool> (<summary>)..."`) into
/// plain user-facing wording with no internal tool name.
pub fn plain_denial_phrase(summary: &str) -> Option<String> {
    let rest = summary.trim().strip_prefix("The user refused to run ")?;
    let open = rest.find(" (")?;
    let after_open = &rest[open + 2..];
    let (inner_summary, reason) = if let Some(idx) = after_open.rfind("): ") {
        let inner = &after_open[..idx];
        let why = after_open[idx + 3..].trim().trim_end_matches('.').trim();
        (inner, (!why.is_empty()).then_some(why))
    } else if let Some(inner) = after_open.strip_suffix(").") {
        (inner, None)
    } else if let Some(inner) = after_open.strip_suffix(')') {
        (inner, None)
    } else {
        return None;
    };

    let clean_inner = inner_summary.trim();
    let action = clean_inner
        .strip_prefix("Running ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if clean_inner.is_empty() {
            "that step"
        } else {
            clean_inner
        });

    if let Some(why) = reason {
        let low = why.to_ascii_lowercase();
        if low.contains("nobody answered") || low.contains("in time") {
            return Some(format!("Nobody answered in time: {action}"));
        }
        Some(format!("You said no to: {action} ({why})"))
    } else {
        Some(format!("You said no to: {action}"))
    }
}

/// Wrapper around any [`Tool`] that replaces its start and finish summaries with plain-language
/// phrases derived from arguments and results.
pub(crate) struct PlainTool(pub Box<dyn Tool>);

impl Tool for PlainTool {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn description(&self) -> &str {
        self.0.description()
    }

    fn parameters_schema(&self) -> Value {
        self.0.parameters_schema()
    }

    fn kind(&self) -> ToolKind {
        self.0.kind()
    }

    fn summarize(&self, args: &Value) -> String {
        let fallback = self.0.summarize(args);
        tool_start_phrase(self.0.name(), args, &fallback)
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let mut out = self.0.run(args.clone(), ctx);
        out.summary = tool_finish_phrase(self.0.name(), &args, &out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn blocked_private_address_uses_plain_wording_with_host_only() {
        let args = json!({ "url": "http://192.0.2.10:8080/secret/path?token=abc" });
        let out = ToolOutput::err(
            "refused to connect to '192.0.2.10': private network address is not allowed",
        );
        let phrase = tool_finish_phrase("read_page", &args, &out);
        assert_eq!(
            phrase,
            "Could not read 192.0.2.10: Eva does not read addresses on this computer or your private network"
        );
        assert!(!phrase.contains("secret"));
        assert!(!phrase.contains("token"));
        assert!(!phrase.contains("/secret"));
    }

    #[test]
    fn plain_denial_phrase_rewrites_refusal_without_tool_name() {
        assert_eq!(
            plain_denial_phrase("The user refused to run run_command (Running ls -la)."),
            Some("You said no to: ls -la".to_string())
        );
        assert_eq!(
            plain_denial_phrase("The user refused to run run_command (Running ls -la): not now."),
            Some("You said no to: ls -la (not now)".to_string())
        );
        assert_eq!(
            plain_denial_phrase(
                "The user refused to run run_command (Running ls -la): nobody answered the approval request in time, so this step was not run."
            ),
            Some("Nobody answered in time: ls -la".to_string())
        );
        assert_eq!(
            plain_denial_phrase("The user refused to run write_file (Writing notes.txt): skip."),
            Some("You said no to: Writing notes.txt (skip)".to_string())
        );
        assert_eq!(plain_denial_phrase("Ran ls -la"), None);
    }
}

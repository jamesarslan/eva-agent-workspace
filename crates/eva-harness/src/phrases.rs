//! Plain-language start, finish, and refusal phrases for harness events.
//!
//! Built from each tool's arguments and result, never from internal tool names.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::command_words::shown_command;
use crate::tool::ToolOutput;
use crate::tools::fs::is_no_change_output;

const KNOWN_INTERNAL_TOOL_NAMES: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "list_dir",
    "search_files",
    "run_command",
    "run_shell",
    "load_tools",
    "read_skill",
    "read_page",
    "search_web",
    "ask_user",
    "update_todo",
];

/// What sort of step a call of this tool is: `read`, `search`, `change`, `run`, `web`, `app`,
/// `helper`, `own` or `other`. An `own` step is seen in another way: the plan changes, a question is asked.
pub fn step_kind(tool_name: &str) -> &'static str {
    match tool_name {
        "read_file" | "list_dir" | "read_skill" => "read",
        "search_files" => "search",
        "write_file" | "edit_file" => "change",
        "run_command" | "run_shell" => "run",
        "read_page" | "search_web" => "web",
        "load_plugin" | "call_plugin" | "use_plugin_tool" => "app",
        "task" => "helper",
        "update_todo" | "ask_user" | "load_tools" => "own",
        _ => "other",
    }
}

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

/// The name a person knows. A skill from the library also carries its checksum.
pub fn skill_label(name: &str) -> &str {
    let rest = name.strip_prefix("library-").and_then(|r| r.split_once('-'));
    rest.filter(|(sum, _)| sum.len() == 20 && sum.bytes().all(|b| b.is_ascii_hexdigit())).map_or(name, |(_, label)| label)
}

pub(crate) fn clip_phrase(s: &str, max_chars: usize) -> String {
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

fn contains_internal_tool_name(text: &str, tool_name: &str) -> bool {
    if !tool_name.is_empty() && text.contains(tool_name) {
        return true;
    }
    KNOWN_INTERNAL_TOOL_NAMES
        .iter()
        .any(|name| text.contains(name))
}

fn sanitize_user_phrase(text: &str, tool_name: &str, default_phrase: &str) -> String {
    phrase_of(text, tool_name, default_phrase, 90)
}

/// Why a step was not done can end with what to do about it, so it is not cut short.
const LONGEST_REASON: usize = 400;

fn phrase_of(text: &str, tool_name: &str, default_phrase: &str, most: usize) -> String {
    let stripped = strip_query_from_text(text);
    let clipped = clip_phrase(&stripped, most);
    if clipped.is_empty() || contains_internal_tool_name(&clipped, tool_name) {
        default_phrase.to_string()
    } else {
        clipped
    }
}

/// Build a plain-language gerund phrase for a tool action (e.g. `"writing notes.txt"`).
pub fn tool_action_phrase(tool_name: &str, args: &Value) -> String {
    match tool_name {
        "list_dir" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("listing {path}"),
            None => "listing the workspace folder".to_string(),
        },
        "read_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("reading {path}"),
            None => "reading a file".to_string(),
        },
        "write_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("writing {path}"),
            None => "writing a file".to_string(),
        },
        "edit_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("editing {path}"),
            None => "editing a file".to_string(),
        },
        "search_files" => {
            let q = args
                .get("query")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(s, 40))
                .filter(|s| !s.is_empty());
            let dir = clean_rel_path(args.get("path").and_then(Value::as_str));
            match (q, dir) {
                (Some(q), Some(dir)) => format!("searching for {q} in {dir}"),
                (Some(q), None) => format!("searching for {q}"),
                (None, Some(dir)) => format!("searching in {dir}"),
                (None, None) => "searching workspace files".to_string(),
            }
        }
        "run_command" => format!("running {}", shown_command(args)),
        "read_skill" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(s, 40))
                .filter(|s| !s.is_empty());
            match name {
                Some(n) => format!("opening the skill {n}"),
                None => "opening a skill".to_string(),
            }
        }
        "load_tools" => "loading additional tools".to_string(),
        "read_page" => {
            let host = args
                .get("url")
                .and_then(Value::as_str)
                .map(url_host_only)
                .unwrap_or_else(|| "a web page".to_string());
            format!("reading {host}")
        }
        "search_web" => {
            let q = args
                .get("query")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(s, 45))
                .filter(|s| !s.is_empty());
            match q {
                Some(q) => format!("searching the web for {q}"),
                None => "searching the web".to_string(),
            }
        }
        "ask_user" => "asking clarifying questions".to_string(),
        "update_todo" => "updating the task checklist".to_string(),
        _ => "using a tool".to_string(),
    }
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
        "run_command" => format!("Running {}", shown_command(args)),
        "read_skill" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(skill_label(s), 40))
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
            if fallback.starts_with("read page ") {
                format!("read page {host}")
            } else {
                format!("Reading {host}")
            }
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
        "ask_user" => "Asking clarifying questions".to_string(),
        "update_todo" => "Updating the task checklist".to_string(),
        _ => sanitize_user_phrase(fallback, tool_name, "Using a tool"),
    }
}

/// Build a plain-language phrase describing a completed tool call.
pub fn tool_finish_phrase(tool_name: &str, args: &Value, output: &ToolOutput) -> String {
    if output.is_error {
        return failure_phrase(tool_name, args, output);
    }

    if is_no_change_output(output) {
        return output.summary.clone();
    }

    match tool_name {
        "list_dir" => {
            let count = listed_total(&output.summary).unwrap_or_else(|| count_list_entries(&output.content));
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
        "run_command" => match crate::tools::command_exit::benign_note(&output.summary) {
            Some(note) => format!("Ran {} · {note}", shown_command(args)),
            None => format!("Ran {}", shown_command(args)),
        },
        "read_skill" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .map(|s| clip_phrase(skill_label(s), 40))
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
        "ask_user" => sanitize_user_phrase(&output.summary, tool_name, "Received answers"),
        "update_todo" => sanitize_user_phrase(&output.summary, tool_name, "Updated checklist"),
        _ => sanitize_user_phrase(&output.summary, tool_name, "Finished tool step"),
    }
}

pub(crate) fn sanitize_reason(text: &str, tool_name: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let clean = phrase_of(trimmed, tool_name, "", LONGEST_REASON);
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

/// Reason a gated step did not run, used to pick the plain-language summary.
pub(crate) enum RefusalKind<'a> {
    /// The person explicitly declined this step just now.
    Declined(Option<&'a str>),
    /// The very same step was already declined earlier in this turn.
    AlreadyDeclined,
    /// A different step was not asked because the person already said no `limit` times.
    NotAskedAfterDeclines(usize),
    /// Nobody answered the approval question in time.
    NoAnswer(Option<&'a str>),
    /// Refused by a rule or policy rather than a person saying no.
    RefusedByRule(Option<&'a str>),
}

/// Plain-language `ToolFinished` summary when an approval gate declined or skipped a step.
pub(crate) fn tool_refusal_phrase(
    tool_name: &str,
    args: &Value,
    kind: RefusalKind<'_>,
) -> String {
    let action = tool_action_phrase(tool_name, args);

    match kind {
        RefusalKind::AlreadyDeclined => {
            format!("Skipped {action}: you already said no to this")
        }
        RefusalKind::NotAskedAfterDeclines(limit) => match limit {
            1 => format!("Skipped {action}: not asked, because you said no once already"),
            2 => format!("Skipped {action}: not asked, because you said no twice already"),
            n => format!("Skipped {action}: not asked, because you said no {n} times already"),
        },
        RefusalKind::NoAnswer(reason) => match reason.and_then(|r| sanitize_reason(r, tool_name)) {
            Some(why) => format!("Skipped {action}: nobody answered ({why})"),
            None => format!("Skipped {action}: nobody answered"),
        },
        RefusalKind::RefusedByRule(reason) => {
            match reason.and_then(|r| sanitize_reason(r, tool_name)) {
                Some(why) => format!("Skipped {action}: not allowed here ({why})"),
                None => format!("Skipped {action}: not allowed here"),
            }
        }
        RefusalKind::Declined(reason) => match reason.and_then(|r| sanitize_reason(r, tool_name)) {
            Some(why) => format!("Declined {action}: {why}"),
            None => format!("Declined {action}"),
        },
    }
}

pub(crate) fn unloaded_tool_start_phrase(tool_name: &str) -> String {
    let action = tool_action_phrase(tool_name, &Value::Null);
    format!("Checking tool availability before {action}")
}

pub(crate) fn unloaded_tool_finish_phrase(tool_name: &str) -> String {
    let action = tool_action_phrase(tool_name, &Value::Null);
    format!("Tool must be loaded before {action}")
}

pub(crate) fn unknown_tool_start_phrase() -> String {
    "Checking an unavailable tool".to_string()
}

pub(crate) fn unknown_tool_finish_phrase() -> String {
    "That tool is not available".to_string()
}

pub(crate) fn invalid_args_start_phrase(tool_name: &str) -> String {
    let action = tool_action_phrase(tool_name, &Value::Null);
    format!("Checking details for {action}")
}

pub(crate) fn invalid_args_finish_phrase(tool_name: &str, args: &Value) -> String {
    let action = tool_action_phrase(tool_name, args);
    format!("Could not finish {action}: invalid arguments")
}

pub(crate) fn cut_off_call_finish_phrase(tool_name: &str) -> String {
    let action = tool_action_phrase(tool_name, &Value::Null);
    format!("Could not finish {action}: the request was cut short")
}

/// A blocked read can be resolved by the person in Chat. Keep paths out of the notice.
pub const OUTSIDE_WORKSPACE: &str = "File outside this workspace. Attach it or open its folder.";

fn failure_phrase(tool_name: &str, args: &Value, output: &ToolOutput) -> String {
    let raw_summary = output
        .summary
        .trim()
        .strip_prefix("Error:")
        .unwrap_or(output.summary.trim());
    let clean_reason = sanitize_user_phrase(raw_summary, tool_name, "");

    match tool_name {
        "read_file" if output.summary == OUTSIDE_WORKSPACE => OUTSIDE_WORKSPACE.to_string(),
        "read_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Could not read {path}"),
            None => "Could not read that file".to_string(),
        },
        "write_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Could not write {path}"),
            None => "Could not write that file".to_string(),
        },
        "edit_file" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Could not edit {path}"),
            None => "Could not edit that file".to_string(),
        },
        "list_dir" => match clean_rel_path(args.get("path").and_then(Value::as_str)) {
            Some(path) => format!("Could not list {path}"),
            None => "Could not list the workspace folder".to_string(),
        },
        "search_files" => "Could not search workspace files".to_string(),
        "run_command" if raw_summary.starts_with(crate::tools::command::STOPPED) => {
            format!("{raw_summary}: {}", shown_command(args))
        }
        "run_command" => format!("Command failed: {}", shown_command(args)),
        "load_tools" => "Could not load additional tools".to_string(),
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
            if clean_reason.is_empty() {
                format!("Could not read {host}")
            } else {
                format!("Could not read {host}: {clean_reason}")
            }
        }
        "search_web" => {
            if clean_reason.is_empty() {
                "Web search failed".to_string()
            } else {
                format!("Web search failed: {clean_reason}")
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
            if clean_reason.is_empty() {
                "Could not finish that step".to_string()
            } else {
                clean_reason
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
            let trimmed = word
                .trim_matches(|c: char| matches!(c, '\'' | '"' | '(' | ')' | ',' | ';' | '.'));
            let host = url_host_only(trimmed);
            words.push(host);
        } else {
            words.push(word.to_string());
        }
    }
    words.join(" ")
}

/// How many entries the folder has, also when only a part of them is shown.
fn listed_total(summary: &str) -> Option<usize> {
    summary.strip_prefix("listed ")?.split(' ').next()?.parse().ok()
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
        if t.is_empty()
            || t.starts_with('[')
            || t == crate::tools::fs::LINE_NUMBERS_HEADER
        {
            continue;
        }
        if let Some((path, rest)) = t.split_once(':') {
            let after_spaces = rest.trim_start_matches(' ');
            if !path.is_empty()
                && after_spaces
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_digit())
            {
                files.insert(path);
            }
        }
    }
    files.len()
}

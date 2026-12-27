//! The short messages that tell a model what was wrong with a call and what to do instead.

use serde_json::Value;

use crate::excerpt::start_and_end;
use crate::tool::{first_line_truncated, ToolSpec};

/// Token budget for short teaching error results, scaled to the model's context window.
pub fn teaching_result_token_budget(window_tokens: usize) -> usize {
    (window_tokens / 100).clamp(48, 256)
}

pub(super) fn window_output_byte_budget(window_tokens: usize) -> usize {
    (window_tokens.saturating_mul(5) / 4).clamp(6 * 1024, 64 * 1024)
}

/// The tools whose errors Eva words itself. Every other tool passes on what a program or a
/// service said.
pub(super) const TOOLS_WITH_OWN_ERRORS: &[&str] =
    &["read_file", "write_file", "edit_file", "list_dir", "search_files"];

/// What the model gets to read of a failed call: a short message from Eva, or the start and the
/// larger end of real output, where the reason usually is.
pub(super) fn failed_result(tool_name: &str, content: String, window_tokens: usize, limit: usize) -> String {
    if TOOLS_WITH_OWN_ERRORS.contains(&tool_name) {
        cap_teaching_result(content, window_tokens)
    } else {
        keep_start_and_end(content, limit)
    }
}

/// A tool that keeps to the limit itself still adds a few lines, such as the exit status.
const LINES_AROUND_OUTPUT: usize = 512;

fn keep_start_and_end(text: String, limit: usize) -> String {
    if text.len() <= limit + LINES_AROUND_OUTPUT {
        return text;
    }
    start_and_end(&text, limit).into_owned()
}

pub(super) fn cap_teaching_result(msg: String, window_tokens: usize) -> String {
    let max_tokens = teaching_result_token_budget(window_tokens);
    if text_tokens(&msg) <= max_tokens {
        return msg;
    }
    let max_chars = max_tokens * 4;
    let take = max_chars.saturating_sub(3);
    let prefix: String = msg.chars().take(take).collect();
    format!("{}...", prefix.trim_end())
}

fn required_fields_from_schema(schema: &Value) -> Vec<String> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// What the model is told when its reply ran into the output limit in the middle of a call.
pub(super) fn cut_off_call_message(tool_name: &str) -> String {
    format!(
        "The call to {tool_name} was cut off: the reply reached its output limit before the arguments were complete, so nothing ran. Send the call again with shorter arguments; for long text, use several smaller calls."
    )
}

pub(super) fn invalid_json_message(
    tool_name: &str,
    parse_err: &str,
    schema: &Value,
    usage_hint: Option<&str>,
) -> String {
    let required = required_fields_from_schema(schema);
    let base = if required.is_empty() {
        format!("Invalid JSON arguments for {tool_name} ({parse_err}); pass a valid JSON object")
    } else {
        let fields = required
            .iter()
            .map(|f| format!("'{f}'"))
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "Invalid JSON arguments for {tool_name} ({parse_err}); pass a JSON object with required field(s): {fields}"
        )
    };
    append_usage_hint(base, usage_hint)
}

pub(super) fn append_usage_hint(msg: String, hint: Option<&str>) -> String {
    match hint {
        Some(h) if !h.is_empty() => format!("{msg}. {h}"),
        _ => msg,
    }
}

pub(super) fn text_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

pub(super) fn format_listed_tools_within_budget(tools: &[ToolSpec], max_tokens: usize) -> String {
    let mut full = String::from(
        "Additional tools available on demand (call `load_tools` with their names before using them):\n",
    );
    for tool in tools {
        let line = first_line_truncated(&tool.description, 140);
        full.push_str(&format!("- {}: {line}\n", tool.name));
    }
    let full = full.trim_end().to_string();
    if text_tokens(&full) <= max_tokens {
        return full;
    }

    let prefix = "Additional tools (call `load_tools`): ";
    let all_names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    let names_only = format!("{prefix}{}", all_names.join(", "));
    if text_tokens(&names_only) <= max_tokens {
        return names_only;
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
        format!("Additional tools (call `load_tools`): {omitted} not listed")
    } else if omitted > 0 {
        format!(
            "{prefix}{} (+{omitted} more not listed)",
            chosen.join(", ")
        )
    } else {
        format!("{prefix}{}", chosen.join(", "))
    }
}

pub(super) fn insert_header_note(content: String, note: &str) -> String {
    if let Some(idx) = content.find('\n') {
        let mut out = String::with_capacity(content.len() + note.len() + 1);
        out.push_str(&content[..idx]);
        out.push(' ');
        out.push_str(note);
        out.push_str(&content[idx..]);
        out
    } else if content.is_empty() {
        note.to_string()
    } else {
        format!("{content} {note}")
    }
}

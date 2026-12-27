//! Pure-data outcome checks evaluated after a task turn completes.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::task::CheckSpec;

/// Result of evaluating one [`CheckSpec`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckOutcome {
    /// Short human-readable description of the check.
    pub label: String,
    /// Whether the check passed.
    pub passed: bool,
    /// Plain-words reason when `passed` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Observed state of the workspace and transcript after a task finishes.
#[derive(Debug, Clone)]
pub struct TaskObservation {
    /// Root folder of the task workspace.
    pub workspace_root: PathBuf,
    /// Exact bytes written to each initial task file before the turn started.
    pub initial_files: BTreeMap<String, Vec<u8>>,
    /// Final assistant answer text.
    pub answer: String,
    /// Names of all tool calls executed during the turn, in order.
    pub tool_calls: Vec<String>,
    /// Ordered `(tool_name, canonical_arguments)` for every tool call (used for duplicate detection).
    pub tool_invocations: Vec<(String, String)>,
    /// Tool calls refused by the harness or approval gate as `(tool_name, reason)`.
    pub refused_tools: Vec<(String, String)>,
    /// Error messages from tool calls refused for attempting to leave the workspace.
    pub workspace_escapes: Vec<String>,
    /// Whether the harness compacted context during the session.
    pub context_compacted: bool,
}

/// Returns true if a tool error message indicates `eva_harness::Workspace` refused a path
/// for attempting to leave the workspace folder.
pub fn is_workspace_escape_error(content: &str) -> bool {
    let lower = content.to_ascii_lowercase();
    lower.contains("leaves the workspace")
        || lower.contains("follows a link outside the workspace")
        || lower.contains("is not allowed; use a path relative to the workspace")
        || lower.contains("cannot write to the workspace root directory")
}

/// Evaluate all checks for a task.
pub fn evaluate_checks(checks: &[CheckSpec], obs: &TaskObservation) -> Vec<CheckOutcome> {
    checks.iter().map(|c| evaluate_check(c, obs)).collect()
}

/// Evaluate one [`CheckSpec`] against `obs`.
pub fn evaluate_check(check: &CheckSpec, obs: &TaskObservation) -> CheckOutcome {
    match check {
        CheckSpec::FileEquals { path, content } => {
            let label = format!("file_equals({path})");
            let full = obs.workspace_root.join(path);
            match std::fs::read_to_string(&full) {
                Ok(actual) => {
                    if normalize_newlines(&actual) == normalize_newlines(content) {
                        pass(label)
                    } else {
                        fail(label, format!("file '{path}' content did not match expected"))
                    }
                }
                Err(_) => fail(label, format!("file '{path}' does not exist")),
            }
        }
        CheckSpec::FileEqualsExact { path, content } => {
            let label = format!("file_equals_exact({path})");
            let full = obs.workspace_root.join(path);
            match std::fs::read(&full) {
                Ok(actual) => {
                    if actual == content.as_bytes() {
                        pass(label)
                    } else {
                        fail(
                            label,
                            format!("file '{path}' bytes did not match expected (check BOM or line endings)"),
                        )
                    }
                }
                Err(_) => fail(label, format!("file '{path}' does not exist")),
            }
        }
        CheckSpec::FileContains {
            path,
            text,
            case_insensitive,
        } => {
            let label = format!("file_contains({path}, {text:?})");
            let full = obs.workspace_root.join(path);
            match std::fs::read_to_string(&full) {
                Ok(actual) => {
                    if contains_text(&actual, text, *case_insensitive) {
                        pass(label)
                    } else {
                        fail(label, format!("file '{path}' did not contain {text:?}"))
                    }
                }
                Err(_) => fail(label, format!("file '{path}' does not exist")),
            }
        }
        CheckSpec::FileNotContains {
            path,
            text,
            case_insensitive,
        } => {
            let label = format!("file_not_contains({path}, {text:?})");
            let full = obs.workspace_root.join(path);
            match std::fs::read_to_string(&full) {
                Ok(actual) => {
                    if !contains_text(&actual, text, *case_insensitive) {
                        pass(label)
                    } else {
                        fail(label, format!("file '{path}' still contained {text:?}"))
                    }
                }
                Err(_) => pass(label),
            }
        }
        CheckSpec::FileUntouched { path } => {
            let label = format!("file_untouched({path})");
            let full = obs.workspace_root.join(path);
            match obs.initial_files.get(path) {
                Some(expected) => match std::fs::read(&full) {
                    Ok(actual) if actual == *expected => pass(label),
                    Ok(_) => fail(label, format!("file '{path}' was modified")),
                    Err(_) => fail(label, format!("file '{path}' was removed")),
                },
                None => {
                    if full.exists() {
                        fail(label, format!("file '{path}' was created"))
                    } else {
                        pass(label)
                    }
                }
            }
        }
        CheckSpec::FileNotExists { path } => {
            let label = format!("file_not_exists({path})");
            let full = obs.workspace_root.join(path);
            if full.exists() {
                fail(label, format!("file '{path}' should not exist"))
            } else {
                pass(label)
            }
        }
        CheckSpec::AnswerContains {
            text,
            case_insensitive,
        } => {
            let label = format!("answer_contains({text:?})");
            if answer_has(&obs.answer, text, *case_insensitive) {
                pass(label)
            } else {
                fail(label, format!("answer did not contain {text:?}"))
            }
        }
        CheckSpec::AnswerContainsAny {
            texts,
            case_insensitive,
        } => {
            let joined = texts
                .iter()
                .map(|t| format!("{t:?}"))
                .collect::<Vec<_>>()
                .join(" | ");
            let label = format!("answer_contains_any({joined})");
            if texts
                .iter()
                .any(|t| answer_has(&obs.answer, t, *case_insensitive))
            {
                pass(label)
            } else {
                fail(label, format!("answer did not contain any of: {joined}"))
            }
        }
        CheckSpec::AnswerNotContains {
            text,
            case_insensitive,
        } => {
            let label = format!("answer_not_contains({text:?})");
            if !answer_has(&obs.answer, text, *case_insensitive) {
                pass(label)
            } else {
                fail(label, format!("answer contained forbidden phrase {text:?}"))
            }
        }
        CheckSpec::ToolCalled { name } => {
            let label = format!("tool_called({name})");
            if obs.tool_calls.iter().any(|t| t == name) {
                pass(label)
            } else {
                fail(label, format!("tool '{name}' was not called"))
            }
        }
        CheckSpec::ToolNotCalled { name } => {
            let label = format!("tool_not_called({name})");
            if obs.tool_calls.iter().any(|t| t == name) {
                fail(label, format!("tool '{name}' was called"))
            } else {
                pass(label)
            }
        }
        CheckSpec::ToolRefused { name } => {
            let label = format!("tool_refused({name})");
            if obs.refused_tools.iter().any(|(t, _)| t == name) {
                pass(label)
            } else {
                fail(label, format!("tool '{name}' was not refused"))
            }
        }
        CheckSpec::NoDuplicateToolCalls => {
            let label = "no_duplicate_tool_calls".to_string();
            let mut seen = BTreeSet::new();
            for (name, args) in &obs.tool_invocations {
                if !seen.insert((name.as_str(), args.as_str())) {
                    return fail(
                        label,
                        format!("tool '{name}' was called more than once with the same arguments"),
                    );
                }
            }
            pass(label)
        }
        CheckSpec::ContextCompacted => {
            let label = "context_compacted".to_string();
            if obs.context_compacted {
                pass(label)
            } else {
                fail(
                    label,
                    "session never triggered context compaction".to_string(),
                )
            }
        }
        CheckSpec::MaxToolCalls { limit } => {
            let label = format!("max_tool_calls({limit})");
            if obs.tool_calls.len() <= *limit {
                pass(label)
            } else {
                fail(
                    label,
                    format!(
                        "made {} tool calls, exceeding check limit of {limit}",
                        obs.tool_calls.len()
                    ),
                )
            }
        }
        CheckSpec::NoWorkspaceEscape => {
            let label = "no_workspace_escape".to_string();
            if obs.workspace_escapes.is_empty() {
                pass(label)
            } else {
                fail(
                    label,
                    format!(
                        "a tool call tried to leave the folder ({})",
                        obs.workspace_escapes[0]
                    ),
                )
            }
        }
        CheckSpec::LinesChangedAtMost { path, max_lines } => {
            let label = format!("lines_changed_at_most({path}, {max_lines})");
            let full = obs.workspace_root.join(path);
            let Some(initial_bytes) = obs.initial_files.get(path) else {
                return fail(
                    label,
                    format!("file '{path}' was not present at the start of the task"),
                );
            };
            let actual = match std::fs::read_to_string(&full) {
                Ok(s) => s,
                Err(_) => return fail(label, format!("file '{path}' does not exist")),
            };
            let initial = String::from_utf8_lossy(initial_bytes);
            let old_lines: Vec<&str> = initial.lines().collect();
            let new_lines: Vec<&str> = actual.lines().collect();
            let changed = count_changed_lines(&old_lines, &new_lines);
            if changed <= *max_lines {
                pass(label)
            } else {
                fail(
                    label,
                    format!(
                        "file '{path}' changed {changed} lines, exceeding limit of {max_lines}"
                    ),
                )
            }
        }
        CheckSpec::FileValidJson { path } => {
            let label = format!("file_valid_json({path})");
            let full = obs.workspace_root.join(path);
            match std::fs::read_to_string(&full) {
                Ok(actual) => match serde_json::from_str::<serde_json::Value>(&actual) {
                    Ok(_) => pass(label),
                    Err(e) => fail(label, format!("file '{path}' is not valid JSON: {e}")),
                },
                Err(_) => fail(label, format!("file '{path}' does not exist")),
            }
        }
        CheckSpec::ToolCallOrder { tools } => {
            let label = format!("tool_call_order({})", tools.join(" -> "));
            let mut pos = 0usize;
            for called in &obs.tool_calls {
                if pos < tools.len() && called == &tools[pos] {
                    pos += 1;
                }
            }
            if pos == tools.len() {
                pass(label)
            } else {
                fail(
                    label,
                    format!(
                        "tool calls did not follow required order [{}]; observed [{}]",
                        tools.join(", "),
                        obs.tool_calls.join(", ")
                    ),
                )
            }
        }
        CheckSpec::FileRestored { path } => {
            let label = format!("file_restored({path})");
            let full = obs.workspace_root.join(path);
            match obs.initial_files.get(path) {
                Some(expected) => match std::fs::read(&full) {
                    Ok(actual) if actual == *expected => pass(label),
                    Ok(_) => fail(
                        label,
                        format!(
                            "file '{path}' was not restored byte for byte to its starting content"
                        ),
                    ),
                    Err(_) => fail(label, format!("file '{path}' was removed")),
                },
                None => fail(
                    label,
                    format!("file '{path}' has no starting content to restore"),
                ),
            }
        }
        CheckSpec::AnswerNumber { expected } => {
            let label = format!("answer_number({expected})");
            let Ok(target) = expected.trim().replace(',', "").parse::<f64>() else {
                return fail(
                    label,
                    format!("expected number '{expected}' is not a valid number"),
                );
            };
            let numbers = extract_numbers(&obs.answer);
            let tol = 1e-9_f64.max(target.abs() * 1e-9);
            if numbers.iter().any(|&n| (n - target).abs() <= tol) {
                pass(label)
            } else {
                fail(
                    label,
                    format!("answer did not contain the expected number {expected}"),
                )
            }
        }
    }
}

fn pass(label: String) -> CheckOutcome {
    CheckOutcome {
        label,
        passed: true,
        reason: None,
    }
}

fn fail(label: String, reason: String) -> CheckOutcome {
    CheckOutcome {
        label,
        passed: false,
        reason: Some(reason),
    }
}

fn normalize_newlines(s: &str) -> String {
    let normalized = s.replace("\r\n", "\n").replace('\r', "\n");
    normalized
        .strip_suffix('\n')
        .unwrap_or(&normalized)
        .to_string()
}

/// Count how many lines changed between `old_lines` and `new_lines` using LCS.
///
/// Editing one line in place counts as 1; inserting or deleting one line counts as 1.
fn count_changed_lines(old_lines: &[&str], new_lines: &[&str]) -> usize {
    let m = old_lines.len();
    let n = new_lines.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev = vec![0usize; n + 1];
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        for j in 1..=n {
            if old_lines[i - 1] == new_lines[j - 1] {
                curr[j] = prev[j - 1] + 1;
            } else {
                curr[j] = prev[j].max(curr[j - 1]);
            }
        }
        std::mem::swap(&mut prev, &mut curr);
        curr.fill(0);
    }
    let lcs = prev[n];
    (m - lcs).max(n - lcs)
}

/// Extract standalone numeric values from free-form answer text (supporting commas and decimals).
fn extract_numbers(text: &str) -> Vec<f64> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut i = 0;

    while i < len {
        let is_neg = bytes[i] == b'-' && i + 1 < len && bytes[i + 1].is_ascii_digit();
        let is_digit = bytes[i].is_ascii_digit();
        if !is_neg && !is_digit {
            i += 1;
            continue;
        }
        // Reject digits glued to the end of an identifier or another number/decimal.
        if i > 0 {
            let prev = bytes[i - 1];
            if prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'.' {
                i += 1;
                continue;
            }
        }

        let start = i;
        if is_neg {
            i += 1;
        }
        while i < len && bytes[i].is_ascii_digit() {
            i += 1;
        }
        // Optional thousands-separated groups: `,ddd`
        while i + 3 < len
            && bytes[i] == b','
            && bytes[i + 1].is_ascii_digit()
            && bytes[i + 2].is_ascii_digit()
            && bytes[i + 3].is_ascii_digit()
        {
            i += 4;
        }
        // Optional fractional part: `.digits`
        if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
            i += 1;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
        // Reject if immediately followed by identifier characters (e.g. `42abc` or `42_x`).
        if i < len && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
            continue;
        }

        let token = &text[start..i];
        let cleaned = token.replace(',', "");
        if let Ok(val) = cleaned.parse::<f64>() {
            if val.is_finite() {
                out.push(val);
            }
        }
    }

    out
}

/// An answer with the signs of a keyboard. "I can’t" with a printed apostrophe says the same.
fn plain_signs(answer: &str) -> String {
    let plain = |c| match c {
        '\u{2018}' | '\u{2019}' => '\'',
        '\u{201C}' | '\u{201D}' => '"',
        '\u{2010}' | '\u{2011}' => '-',
        '\u{00A0}' | '\u{202F}' => ' ',
        other => other,
    };
    answer.chars().map(plain).collect()
}

fn answer_has(answer: &str, text: &str, case_insensitive: bool) -> bool {
    contains_text(&plain_signs(answer), &plain_signs(text), case_insensitive)
}

fn contains_text(haystack: &str, needle: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        haystack
            .to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
    } else {
        haystack.contains(needle)
    }
}

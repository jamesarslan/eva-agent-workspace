//! Built-in search for a piece of text in the files of the workspace.

use std::borrow::Cow;
use std::path::Path;
use std::sync::atomic::Ordering;

use serde_json::{json, Value};

use super::paths::{is_binary, missing_path_error, read_text};
use super::walk::Walk;
use crate::approval::{ApprovalRequest, ToolKind};
use crate::excerpt::{boundary, SEEN_BEYOND};
use crate::tool::{Tool, ToolContext, ToolOutput};

/// A longer line is shown only around the match.
const MAX_LINE_CHARS: usize = 300;
const CHARS_BEFORE: usize = 100;

/// Larger files are data. Reading them whole would take the memory other programs need.
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// How many of the folders and files that were left out are named.
const MAX_NAMED: usize = 3;

/// Search text files inside the workspace for a substring.
pub struct SearchFilesTool;

impl Tool for SearchFilesTool {
    fn name(&self) -> &str {
        "search_files"
    }

    fn description(&self) -> &str {
        "Search text files inside the workspace for a literal substring."
    }

    fn compact_description(&self) -> &str {
        "Search workspace files for a literal substring."
    }

    fn usage_hint(&self) -> Option<&str> {
        Some("Call search_files with {\"query\": \"literal text\"} and optional \"path\" or \"max_matches\".")
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Text to search for."
                },
                "path": {
                    "type": "string",
                    "description": "Optional starting folder or file relative to the workspace root (default '.')."
                },
                "max_matches": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Optional cap on returned matching lines (default 100)."
                }
            },
            "required": ["query"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        let query = args.get("query").and_then(Value::as_str).unwrap_or("?");
        let path = args.get("path").and_then(Value::as_str).unwrap_or(".");
        format!("search '{query}' in {path}")
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        // A line that was copied with its end is meant as a line.
        let query = match args.get("query").and_then(Value::as_str).map(|q| q.trim_end_matches(['\r', '\n'])) {
            Some(q) if !q.is_empty() => q,
            Some(_) => {
                return ToolOutput::err(
                    "query must not be empty. Pass a non-empty literal substring to search for.",
                )
            }
            None => return ToolOutput::err("missing 'query'"),
        };
        let raw_path = args.get("path").and_then(Value::as_str).unwrap_or(".");
        let max_matches = args
            .get("max_matches")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(100);

        let resolved = match ctx.workspace.resolve_existing(raw_path) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(missing_path_error(ctx.workspace, raw_path, &e.to_string())),
        };

        let asks_about = |place: &str| {
            let arguments = json!({ "path": place });
            let request = ApprovalRequest { tool_name: self.name().into(), kind: self.kind(), summary: String::new(), arguments };
            ctx.asked_reads.is_some_and(|rule| rule(&request))
        };
        // The person has been asked about a place that is named.
        let asked = asks_about(raw_path);
        let mut found = Found::default();
        let mut walk = Walk::new(ctx.workspace, &resolved);
        while let Some(file) = walk.next() {
            if ctx.cancel.load(Ordering::Relaxed) {
                return ToolOutput::err("The search was stopped.");
            }
            let place = ctx.workspace.display_path(&file);
            if !asked && asks_about(&place) {
                found.asked_about.push(on_one_line(&place).into_owned());
                continue;
            }
            found.look_into(ctx, &file, query, max_matches);
        }
        if found.binary > 0 && resolved.is_file() {
            if let Err(why) = read_text(&resolved, raw_path) {
                return ToolOutput::err(why);
            }
        }

        let mut notes = Vec::new();
        if found.total == 0 {
            notes.extend(found.other_case_note());
            notes.extend(pattern_note(query));
        }
        notes.extend(not_searched_note(&walk, &found));
        let notes: String = notes.iter().map(|note| format!("\n[eva: {note}]")).collect();
        if found.total == 0 {
            return ToolOutput::ok(format!("No matches found. (0 matches across 0 files.){notes}"), "0 matches");
        }
        let shown = found.shown(ctx.output_limit.saturating_sub(128 + notes.len()));
        ToolOutput::ok(format!("{shown}{notes}"), format!("found {} match(es)", found.total))
    }
}

#[derive(Default)]
struct Found {
    /// The lines to show, as `path:line: text`.
    lines: Vec<String>,
    total: usize,
    files: usize,
    /// Lines that only match when upper and lower case are the same, and the first of them.
    other_case: usize,
    first_other_case: String,
    binary: usize,
    large: usize,
    unreadable: usize,
    /// Files that the person is asked about before they are opened.
    asked_about: Vec<String>,
}

impl Found {
    fn look_into(&mut self, ctx: &ToolContext<'_>, file: &Path, query: &str, max_matches: usize) {
        if std::fs::metadata(file).is_ok_and(|meta| meta.len() > MAX_FILE_BYTES) {
            self.large += 1;
            return;
        }
        let Ok(bytes) = std::fs::read(file) else {
            self.unreadable += 1;
            return;
        };
        if is_binary(&bytes) {
            self.binary += 1;
            return;
        }
        let text = decode(&bytes);
        let place = |number: usize, line: &str, at: usize| {
            format!("{}:{number}: {}", on_one_line(&ctx.workspace.display_path(file)), shown_line(ctx, line, at, query))
        };
        if text.contains(query) {
            self.files += 1;
            for (index, line) in text.lines().enumerate() {
                let Some(at) = line.find(query) else { continue };
                self.total += 1;
                if self.lines.len() < max_matches {
                    self.lines.push(place(index + 1, line, at));
                }
            }
        } else if self.total == 0 {
            let lower = |text: &str| if query.is_ascii() { text.to_ascii_lowercase() } else { text.to_lowercase() };
            let query = lower(query);
            if !lower(&text).contains(&query) {
                return;
            }
            for (index, line) in text.lines().enumerate() {
                let Some(at) = lower(line).find(&query) else { continue };
                self.other_case += 1;
                if self.first_other_case.is_empty() {
                    self.first_other_case = place(index + 1, line, at);
                }
            }
        }
    }

    /// As many lines as fit into `limit` bytes, at least one, and a last line with the counts.
    fn shown(&self, limit: usize) -> String {
        let mut body = String::new();
        let mut shown = 0;
        for line in &self.lines {
            if shown > 0 && body.len() + line.len() + 1 > limit {
                break;
            }
            body.push_str(line);
            body.push('\n');
            shown += 1;
        }
        let matches = count(self.total, "match", "matches");
        let files = count(self.files, "file", "files");
        if shown == self.total {
            format!("{body}Found {matches} across {files} (all shown).")
        } else if shown == self.lines.len() {
            format!("{body}Showing {shown} of {matches} across {files} (more matches exist).")
        } else {
            format!("{body}Showing {shown} of {matches} across {files} (output truncated; more matches exist).")
        }
    }

    fn other_case_note(&self) -> Option<String> {
        let lines = match self.other_case {
            0 => return None,
            1 => "1 line has".to_string(),
            n => format!("{n} lines have"),
        };
        Some(format!("{lines} it in another letter case: {}", self.first_other_case))
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Text that is not valid keeps its place as a replacement character. UTF-16 begins with a mark.
/// A name can hold a line break, and half of it would look like a row of its own.
pub(super) fn on_one_line(name: &str) -> Cow<'_, str> {
    if !name.contains(char::is_control) {
        return name.into();
    }
    name.chars().map(|c| if c.is_control() { c.escape_default().to_string() } else { c.to_string() }).collect::<String>().into()
}

fn decode(bytes: &[u8]) -> Cow<'_, str> {
    let units = |unit: fn([u8; 2]) -> u16| -> Vec<u16> {
        bytes[2..].chunks_exact(2).map(|pair| unit([pair[0], pair[1]])).collect()
    };
    match bytes {
        [0xff, 0xfe, ..] => String::from_utf16_lossy(&units(u16::from_le_bytes)).into(),
        [0xfe, 0xff, ..] => String::from_utf16_lossy(&units(u16::from_be_bytes)).into(),
        _ => String::from_utf8_lossy(bytes),
    }
}

/// The line, or the part around the match when it is long. `at` is only about right when the
/// match is in another letter case.
fn shown_line(ctx: &ToolContext<'_>, line: &str, at: usize, query: &str) -> String {
    if line.chars().count() <= MAX_LINE_CHARS {
        return line.to_string();
    }
    let at = boundary(line, at);
    let found = line.get(at..at + query.len()).unwrap_or(query);
    let beyond = SEEN_BEYOND + 4 * MAX_LINE_CHARS;
    let (from, to) = (boundary(line, at.saturating_sub(beyond)), boundary(line, at + query.len() + beyond));
    let part = ctx.without_secrets(&line[from..to]);
    // Where the part was cut out, half a secret can be left that was not recognised.
    let start = if from > 0 { boundary(&part, SEEN_BEYOND) } else { 0 };
    let end = if to < line.len() { boundary(&part, part.len().saturating_sub(SEEN_BEYOND)) } else { part.len() };
    let part = part.get(start..end).unwrap_or_default();
    // The match can be in a secret, or have nothing but secrets around it.
    part.find(found).map_or_else(|| format!("...{query}..."), |at| around(part, at, found.len()))
}

/// The part of a long line around a match, cut between words where it has any.
fn around(line: &str, at: usize, len: usize) -> String {
    let between = |c: char| c.is_whitespace() || "\"'`,;(){}[]<>".contains(c);
    let mut from = line[..at].char_indices().rev().nth(CHARS_BEFORE - 1).map_or(0, |(i, _)| i);
    if from > 0 {
        from += line[from..at].find(between).map_or(0, |i| i + line[from + i..].chars().next().map_or(0, char::len_utf8));
    }
    let end = (at + len).min(line.len());
    let end = (end..=line.len()).find(|i| line.is_char_boundary(*i)).unwrap_or(line.len());
    let room = MAX_LINE_CHARS - CHARS_BEFORE;
    let mut to = line[end..].char_indices().nth(room.saturating_sub(line[at..end].chars().count())).map_or(line.len(), |(i, _)| end + i);
    if to < line.len() {
        to = line[end..to].rfind(between).map_or(to, |i| end + i);
    }
    let (before, after) = (if from > 0 { "..." } else { "" }, if to < line.len() { "..." } else { "" });
    format!("{before}{}{after}", &line[from..to])
}

/// Many models know searches that take patterns or several lines. This one does not.
fn pattern_note(query: &str) -> Option<String> {
    if query.trim_end().contains('\n') {
        return Some("every line is searched on its own. Search for one line of the query".to_string());
    }
    const SIGNS: &[&str] = &[".*", ".+", "\\", "|", "^", "[a-", "[A-", "[0-", "[^", "(?"];
    if !SIGNS.iter().any(|sign| query.contains(sign)) {
        return None;
    }
    let plain = query
        .split(|c: char| ".*+?|\\^$()[]{}".contains(c))
        .map(str::trim)
        .max_by_key(|part| part.len())
        .filter(|part| part.len() >= 3);
    let example = plain.map(|part| format!(", such as '{part}'")).unwrap_or_default();
    Some(format!("the query is plain text, not a pattern. Search for one fixed part of it{example}"))
}

fn not_searched_note(walk: &Walk<'_>, found: &Found) -> Option<String> {
    let mut parts = Vec::new();
    for (left_out, how) in [
        (&walk.skipped, "give a folder as \"path\" to search it"),
        (&found.asked_about, "may hold passwords or keys; give a file as \"path\" to ask for it"),
    ] {
        if left_out.is_empty() {
            continue;
        }
        let named = left_out.iter().take(MAX_NAMED).cloned().collect::<Vec<_>>().join(", ");
        let more = match left_out.len().saturating_sub(MAX_NAMED) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        parts.push(format!("{named}{more} ({how})"));
    }
    if found.binary > 0 {
        parts.push(format!("{} not text", count(found.binary, "file that is", "files that are")));
    }
    if found.large > 0 {
        parts.push(format!("{} over 32 MB", count(found.large, "file", "files")));
    }
    let closed = found.unreadable + walk.unreadable;
    if closed > 0 {
        parts.push(format!("{} could not be opened", count(closed, "file or folder that", "files or folders that")));
    }
    (!parts.is_empty()).then(|| format!("not searched: {}", parts.join("; ")))
}

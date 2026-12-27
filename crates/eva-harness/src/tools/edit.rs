//! Replace pieces of text in a file of the workspace.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use super::edit_help::{explain, Miss};
use super::file_lines::FileLines;
use super::fs::{
    normalize_to_crlf, parse_legacy_line_number_prefix, parse_new_line_number_prefix, truncate_chars,
    HARNESS_NOTES_LEFT_OUT_NOTE, NO_CHANGE_SUMMARY_PREFIX, PREVIEW_MAX_LINES, PREVIEW_MAX_LINE_CHARS,
};
use super::paths::{missing_path_error, read_text, similar};
use super::writing::{is_only_line_ends, like_around, not_meant, places};
use crate::approval::ToolKind;
use crate::line_numbers::strip_reading_notes_and_headers;
use crate::tool::{Tool, ToolContext, ToolOutput};

/// Edit a UTF-8 file inside the workspace by replacing `old_text` with `new_text`.
pub struct EditFileTool;

impl Tool for EditFileTool {
    fn name(&self) -> &str {
        "edit_file"
    }

    fn description(&self) -> &str {
        "Replace one exact occurrence of old_text with new_text in a workspace file. Set replace_all to true to replace every occurrence."
    }

    fn compact_description(&self) -> &str {
        "Replace old_text with new_text in a file; set replace_all true to replace all."
    }

    fn usage_hint(&self) -> Option<&str> {
        Some("Call edit_file with {\"path\": \"relative/file.txt\", \"old_text\": \"exact text\", \"new_text\": \"replacement\"} and optional \"replace_all\": true.")
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Path relative to the workspace root."
                },
                "old_text": {
                    "type": "string",
                    "description": "Exact text to find; must match once unless replace_all is true."
                },
                "new_text": {
                    "type": "string",
                    "description": "Replacement text."
                },
                "replace_all": {
                    "type": "boolean",
                    "description": "Replace every occurrence of old_text (default false)."
                }
            },
            "required": ["path", "old_text", "new_text"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::FileWrite
    }

    fn summarize(&self, args: &Value) -> String {
        format!("edit {}", args.get("path").and_then(Value::as_str).unwrap_or("?"))
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let edited = match Edited::of(&args, ctx) {
            Ok(edited) => edited,
            Err(answer) => return answer,
        };
        let Edited { file, raw_path, rel, updated, new, notes_left_out, .. } = edited;
        let change = match ctx.write_file(&file, &rel, &updated) {
            Ok(change) => change,
            Err(e) => return ToolOutput::err(format!("failed to write '{raw_path}': {e}")),
        };
        let mut answer = match new.len() {
            1 => format!("Edited {rel}."),
            count => format!("Edited {rel} (replaced {count} occurrences)."),
        };
        if notes_left_out {
            answer = format!("{answer} {HARNESS_NOTES_LEFT_OUT_NOTE}");
        }
        answer.push_str(&format!("\n{}", new_lines(&updated, &new)));
        ToolOutput { change: Some(change), ..ToolOutput::ok(answer, format!("edited {rel}")) }
    }
}

/// A file before and after an edit. Nothing is written yet.
struct Edited {
    file: PathBuf,
    raw_path: String,
    rel: String,
    current: String,
    updated: String,
    /// Which bytes of it are new.
    new: Vec<(usize, usize)>,
    notes_left_out: bool,
}

/// The text of the file before and after a call. `None` when it would change nothing.
pub(crate) fn would_change(args: &Value, ctx: &ToolContext<'_>) -> Option<(String, String)> {
    Edited::of(args, ctx).ok().map(|edited| (edited.current, edited.updated))
}

impl Edited {
    /// The error is the answer to a call that changes nothing.
    fn of(args: &Value, ctx: &ToolContext<'_>) -> Result<Self, ToolOutput> {
        let Some(raw_path) = args.get("path").and_then(Value::as_str) else {
            return Err(ToolOutput::err("missing 'path'"));
        };
        let Some(edit) = Edit::of(args) else {
            return Err(ToolOutput::err("missing 'old_text' or 'new_text'"));
        };
        let file = match file_to_edit(ctx, raw_path) {
            Ok(file) => file,
            Err(why) => return Err(ToolOutput::err(why)),
        };
        if edit.old_text.is_empty() {
            return Err(ToolOutput::err(nothing_to_find(&file, raw_path)));
        }
        let rel = ctx.workspace.display_path(&file);
        if edit.old_text == edit.new_text {
            return Err(nothing_changed(&rel));
        }
        let current = match read_text(&file, raw_path) {
            Ok(text) => text,
            Err(why) => return Err(ToolOutput::err(why)),
        };
        let change = match find(&edit, &current, ctx) {
            Ok(change) => change,
            Err(miss) => return Err(missed(miss, raw_path, &rel)),
        };
        let (updated, new) = replaced(&current, &change);
        if updated == current {
            return Err(nothing_changed(&rel));
        }
        Ok(Self { file, raw_path: raw_path.into(), rel, current, updated, new, notes_left_out: change.notes_left_out })
    }
}

/// One text to replace with another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edit<'a> {
    pub old_text: &'a str,
    pub new_text: &'a str,
    pub replace_all: bool,
}

impl<'a> Edit<'a> {
    /// What a call of `edit_file` replaces. `None` when a text is missing.
    pub fn of(arguments: &'a Value) -> Option<Self> {
        let text = |name: &str| arguments.get(name).and_then(Value::as_str);
        Some(Self {
            old_text: text("old_text")?,
            new_text: text("new_text")?,
            replace_all: arguments.get("replace_all").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

fn file_to_edit(ctx: &ToolContext<'_>, raw_path: &str) -> Result<PathBuf, String> {
    match ctx.workspace.resolve_existing(raw_path) {
        Ok(path) if path.is_dir() => Err(format!(
            "'{raw_path}' is a directory, not a file. Pass a file path relative to the workspace root."
        )),
        Ok(path) => Ok(path),
        Err(_) if ctx.workspace.resolve_for_write(raw_path).is_ok() => {
            let hint = similar(ctx.workspace, raw_path).map(|hint| format!("; {hint}")).unwrap_or_default();
            Err(format!("'{raw_path}' does not exist{hint}. To create a new file, use write_file."))
        }
        Err(e) => Err(missing_path_error(ctx.workspace, raw_path, &e.to_string())),
    }
}

fn nothing_to_find(file: &Path, raw_path: &str) -> String {
    if std::fs::metadata(file).is_ok_and(|meta| meta.len() == 0) {
        return format!("'{raw_path}' is empty, so there is no text to replace. To fill it, use write_file.");
    }
    "old_text must not be empty. Read the file first and pass the exact text to replace.".to_string()
}

fn nothing_changed(rel: &str) -> ToolOutput {
    ToolOutput::ok(
        format!(
            "Nothing was changed in {rel} because old_text and new_text are the same; provide the new text you want or move on to the next step."
        ),
        format!("{NO_CHANGE_SUMMARY_PREFIX}{rel}"),
    )
}

/// An edit that fits the file.
struct Change {
    /// Where the old text begins, in bytes, from the start of the file to its end.
    starts: Vec<usize>,
    old_len: usize,
    new_text: String,
    notes_left_out: bool,
}

/// The text after the change, and which bytes of it are new.
fn replaced(current: &str, change: &Change) -> (String, Vec<(usize, usize)>) {
    let mut updated = String::with_capacity(current.len());
    let mut new = Vec::with_capacity(change.starts.len());
    let mut done = 0;
    for &start in &change.starts {
        updated.push_str(&current[done..start]);
        let from = updated.len();
        updated.push_str(&change.new_text);
        new.push((from, updated.len()));
        done = start + change.old_len;
    }
    updated.push_str(&current[done..]);
    (updated, new)
}

/// Find the old text, with the line ends of the file and without notes of Eva that were copied.
fn find(edit: &Edit<'_>, current: &str, ctx: &ToolContext<'_>) -> Result<Change, Miss> {
    let starts_of = |text: &str| match edit.replace_all {
        true => current.match_indices(text).map(|(at, _)| at).collect(),
        false => places(current, text),
    };
    let clean_old =
        strip_reading_notes_and_headers(edit.old_text).filter(|clean| !clean.is_empty() && current.contains(clean));
    let clean_new = strip_reading_notes_and_headers(edit.new_text);
    let notes_left_out = clean_old.is_some() || clean_new.is_some();
    let mut old_text = clean_old.unwrap_or_else(|| edit.old_text.to_string());
    let mut new_text = clean_new.unwrap_or_else(|| edit.new_text.to_string());

    let is_windows = current.contains("\r\n");
    let mut starts = starts_of(&old_text);
    if starts.is_empty() && is_windows && !old_text.contains("\r\n") {
        old_text = normalize_to_crlf(&old_text);
        starts = starts_of(&old_text);
    }
    let Some(last) = starts.last() else {
        return Err(why_not_found(edit.old_text, &new_text, current, ctx));
    };
    if starts.len() > 1 && !edit.replace_all {
        let places = FileLines::new(current, ctx).places(&starts, &old_text);
        return Err(Miss::Other {
            what: format!("old_text matched {} times (lines {})", starts.len(), line_list(current, &starts, 10)),
            help: format!("; pass replace_all: true to replace every occurrence, or provide more surrounding context so it matches once.{places}"),
        });
    }
    if let Some(why) = not_meant(current, &new_text) {
        return Err(Miss::Other { what: why, help: ".".to_string() });
    }
    let only_line_ends = is_only_line_ends(&old_text, &new_text);
    new_text = like_around(current, &old_text, new_text);
    let reaches_end = last + old_text.len() == current.len();
    if reaches_end && current.ends_with('\n') && !new_text.is_empty() && !new_text.ends_with('\n') && !only_line_ends {
        new_text.push_str(if current.ends_with("\r\n") { "\r\n" } else { "\n" });
    }
    Ok(Change { starts, old_len: old_text.len(), new_text, notes_left_out })
}

fn why_not_found(old_text: &str, new_text: &str, current: &str, ctx: &ToolContext<'_>) -> Miss {
    if let Some(example) = first_line_number_prefix(old_text) {
        return Miss::Other {
            what: format!("old_text includes line numbers such as '{example}'"),
            help: "; they are only shown by read_file and are not in the file".to_string(),
        };
    }
    if !ctx.edit_help {
        return Miss::NotFound;
    }
    let looked_for = strip_reading_notes_and_headers(old_text).unwrap_or_else(|| old_text.to_string());
    explain(&FileLines::new(current, ctx), &looked_for, new_text)
}

/// The answer for an edit that does not fit.
fn missed(miss: Miss, raw_path: &str, rel: &str) -> ToolOutput {
    let not_found = "old_text was not found".to_string();
    let (what, help) = match miss {
        Miss::AlreadyThere(line) => {
            return ToolOutput::ok(
                format!("This change appears to be in {rel} already, at line {line}: old_text is not in the file and new_text is. Nothing was written. If that is right, go on with the next step."),
                format!("{NO_CHANGE_SUMMARY_PREFIX}{rel}"),
            )
        }
        Miss::NotFound => (not_found, String::new()),
        Miss::Explained(help) => (not_found, help),
        Miss::Other { what, help } => (what, help),
    };
    let help = if help.is_empty() { format!(". Call read_file on '{raw_path}' to copy the exact lines before retrying.") } else { help };
    ToolOutput::err(format!("refused to edit '{raw_path}': {what}{help}"))
}

fn line_at(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].matches('\n').count() + 1
}

fn line_list(text: &str, starts: &[usize], most: usize) -> String {
    let mut parts: Vec<String> = starts.iter().take(most).map(|&start| line_at(text, start).to_string()).collect();
    if starts.len() > most {
        parts.push(format!("... (+{} more)", starts.len() - most));
    }
    parts.join(", ")
}

/// The first lines of what is new, without what is around them.
fn new_lines(updated: &str, new: &[(usize, usize)]) -> String {
    let lines: Vec<&str> = updated.lines().collect();
    if lines.is_empty() {
        return "(file is now empty)".to_string();
    }
    let mut numbers: Vec<usize> = Vec::new();
    for &(from, to) in new {
        let ends_line = to > from && updated.as_bytes()[to - 1] == b'\n';
        let first = line_at(updated, from).min(lines.len());
        let last = line_at(updated, if ends_line { to - 1 } else { to }).min(lines.len());
        numbers.extend((first..=last).filter(|number| numbers.last() != Some(number)).collect::<Vec<_>>());
    }
    let shown = numbers.iter().take(PREVIEW_MAX_LINES).map(|number| truncate_chars(lines[number - 1], PREVIEW_MAX_LINE_CHARS));
    let shown = shown.collect::<Vec<_>>().join("\n");
    match numbers.len().saturating_sub(PREVIEW_MAX_LINES) {
        0 => shown,
        1 => format!("{shown}\n[... 1 more changed line]"),
        more => format!("{shown}\n[... {more} more changed lines]"),
    }
}

fn first_line_number_prefix(text: &str) -> Option<String> {
    let prefix = |line| parse_new_line_number_prefix(line).or_else(|| parse_legacy_line_number_prefix(line));
    text.lines().find_map(|line| prefix(line).map(|(_, _, prefix)| prefix.to_string()))
}

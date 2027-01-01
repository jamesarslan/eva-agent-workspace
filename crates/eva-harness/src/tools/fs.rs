//! Built-in file tools confined to the workspace.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eva_video::{Machine, ThisComputer};
use serde_json::{json, Value};

use super::paths::{missing_path_error, names, read_text};
use super::writing::{like_before, not_meant, text_before};
use crate::approval::ToolKind;
use crate::tool::{Tool, ToolContext, ToolOutput};

pub(crate) const NO_CHANGE_SUMMARY_PREFIX: &str = "No change to ";

/// Whether a write or an edit left the file as it was.
pub fn is_no_change_output(output: &ToolOutput) -> bool {
    !output.is_error && output.summary.starts_with(NO_CHANGE_SUMMARY_PREFIX)
}

/// The longest time that a program may take to read one PDF or video.
const READING: Duration = Duration::from_secs(60);

/// A last line that says "up to the end of the file".
pub(crate) const TO_THE_END: usize = usize::MAX;

/// First and last line, both counted from 1 and both included.
pub(crate) type LineRange = (usize, usize);

/// The lines that a call of `read_file` asks for. One that names none asks for the whole file.
pub(crate) fn asked(args: &Value) -> Result<LineRange, String> {
    let line = |field: &str| args.get(field).and_then(Value::as_u64).map(|line| line as usize);
    let (first, last) = (line("start_line").unwrap_or(1).max(1), line("end_line").unwrap_or(TO_THE_END));
    if last < first {
        return Err(format!(
            "end_line ({last}) cannot be smaller than start_line ({first}). Pass 1-based integers with start_line <= end_line."
        ));
    }
    Ok((first, last))
}

/// Read a file inside the workspace, or a range of its lines.
pub struct ReadFileTool;

impl Tool for ReadFileTool {
    fn name(&self) -> &str {
        "read_file"
    }

    fn description(&self) -> &str {
        "Read a file inside the workspace, also pictures, PDFs, DOCX, XLSX, PPTX and videos without Python, optionally between start_line and end_line. Set numbered: true only when you need line numbers to name a line to a person; never write numbered text back into a file."
    }

    fn compact_description(&self) -> &str {
        "Read a workspace file (text, picture, PDF, DOCX, XLSX, Office, video), optionally by 1-based line range. Set numbered: true only to name a line to a person; never write numbered text back."
    }

    fn usage_hint(&self) -> Option<&str> {
        Some("Call read_file with {\"path\": \"relative/file.txt\"}, optional 1-based integers start_line <= end_line, and optional numbered: true.")
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Path relative to the workspace root."
                },
                "start_line": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Optional 1-based first line to include."
                },
                "end_line": {
                    "type": "integer",
                    "minimum": 1,
                    "description": "Optional 1-based last line to include."
                },
                "numbered": {
                    "type": "boolean",
                    "description": "Optional; set true to show line numbers when naming a line to a person (default false). Never write numbered text back."
                }
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        let path = args.get("path").and_then(Value::as_str).unwrap_or("?");
        match (
            args.get("start_line").and_then(Value::as_u64),
            args.get("end_line").and_then(Value::as_u64),
        ) {
            (Some(s), Some(e)) => format!("read {path} (lines {s}-{e})"),
            (Some(s), None) => format!("read {path} (from line {s})"),
            (None, Some(e)) => format!("read {path} (up to line {e})"),
            (None, None) => format!("read {path}"),
        }
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        read_file(&args, ctx, Arc::new(ThisComputer { limit: READING }))
    }
}

/// `machine` has the programs that read a PDF or a video.
fn read_file(args: &Value, ctx: &ToolContext<'_>, machine: Arc<dyn Machine>) -> ToolOutput {
    let raw_path = match args.get("path").and_then(Value::as_str) {
        Some(p) => p,
        None => return ToolOutput::err("missing 'path'"),
    };
    let sent = ctx.workspace.attached(raw_path).map(Path::to_path_buf);
    let resolved = match sent.map_or_else(|| ctx.workspace.resolve_existing(raw_path), Ok) {
        Ok(p) => p,
        Err(e) => {
            let mut error = ToolOutput::err(missing_path_error(ctx.workspace, raw_path, &e.to_string()));
            if error.content.ends_with(super::paths::OUTSIDE_GUIDANCE) {
                error.summary = crate::phrases::OUTSIDE_WORKSPACE.into();
            }
            return error;
        }
    };
    if resolved.is_dir() {
        return ToolOutput::err(format!(
            "'{raw_path}' is a directory, not a file. Use list_dir to list its entries."
        ));
    }

    // Document conversion may start host programs. Only read text in a sandbox.
    let shown = if ctx.workspace.commands_sandboxed() {
        None
    } else {
        match eva_files::read(&resolved, raw_path, machine, ctx.cancel) {
            Ok(shown) => shown,
            Err(why) => return ToolOutput::err(format!("'{raw_path}' was not read. {why}")),
        }
    };
    let (content, about, pictures) = match shown {
        Some(shown) if shown.text.trim().is_empty() => {
            let said = match shown.what {
                "picture" => format!("[eva: picture {raw_path} for inspection. Only say it was displayed if the interface confirms it.]\n"),
                what => format!("[eva: this {what} holds no text. {}]\n", shown.note).replace(" ]", "]"),
            };
            let mut out = ToolOutput::ok(said, format!("read {raw_path}"));
            out.pictures = shown.pictures;
            return out;
        }
        Some(shown) => (shown.text, about(shown.what, &shown.note), shown.pictures),
        None => match read_text(&resolved, raw_path) {
            Ok(c) => (c, String::new(), Vec::new()),
            Err(why) => return ToolOutput::err(why),
        },
    };

    let (first, last) = match asked(args) {
        Ok(range) => range,
        Err(why) => return ToolOutput::err(why),
    };
    let numbered = args.get("numbered").and_then(Value::as_bool).unwrap_or(false);
    let lines: Vec<&str> = content.lines().collect();
    let total = lines.len();
    let mut out = about;
    let mut shown = 0;
    if total == 0 {
        out.push_str("[eva: empty file (0 lines)]\n");
    } else if first > total {
        out.push_str(&format!("[eva: {total} lines total; start_line {first} is past the end, ask for lines 1-{total}]\n"));
    } else {
        let last = last.min(total);
        let part = Part::of(&lines, (first, last), numbered, ctx.output_limit.saturating_sub(out.len()));
        shown = part.shown;
        out.push_str(&part.text);
        let cut = if !part.cut {
            String::new()
        } else if part.last < last {
            format!("; truncated, call read_file with start_line={} and end_line={last} next", part.last + 1)
        } else {
            "; truncated".into()
        };
        out.push_str(&format!("[eva: lines {first}-{} of {total}{cut}]\n", part.last));
    }

    let mut out = ToolOutput::ok(out, format!("read {shown} lines from {raw_path}"));
    if first == 1 {
        out.pictures = pictures;
    }
    out
}

/// What an answer shows of the asked lines.
struct Part {
    text: String,
    shown: usize,
    /// The last line that is shown.
    last: usize,
    cut: bool,
}

impl Part {
    /// The lines from `first` to `last` as far as they fit in `room` bytes. When not even one does,
    /// its start is shown.
    fn of(lines: &[&str], (first, last): LineRange, numbered: bool, room: usize) -> Self {
        let width = line_number_width(last);
        let mut part = Self { text: String::new(), shown: 0, last: first - 1, cut: false };
        for (line_no, line) in (first..=last).zip(&lines[first - 1..last]) {
            let entry = if numbered {
                format!("{}\n", format_numbered_line(line_no, width, line))
            } else {
                format!("{line}\n")
            };
            part.cut = part.text.len() + entry.len() > room;
            if part.cut && part.shown > 0 {
                return part;
            }
            let fits = if part.cut { boundary(&entry, room) } else { entry.len() };
            part.text.push_str(&entry[..fits]);
            part.shown += 1;
            part.last = line_no;
            if part.cut {
                if !part.text.ends_with('\n') {
                    part.text.push('\n');
                }
                return part;
            }
        }
        part
    }
}

/// A line above a text that was made from the file.
fn about(what: &str, note: &str) -> String {
    let edit = match what {
        "video" => "",
        "notebook" => " The file holds its cells as JSON, so edit_file needs the text of that JSON and not these lines.",
        _ => " The file itself does not hold these lines, so edit_file cannot change them.",
    };
    let note = if note.is_empty() { String::new() } else { format!(" {note}") };
    format!("{MADE_FROM}{what}.{edit}{note}]\n")
}

/// Whether `read_file` made this text from a file that itself holds something else.
pub(crate) fn is_made_from_a_file(output: &str) -> bool {
    output.starts_with(MADE_FROM)
}

const MADE_FROM: &str = "[eva: read from a ";

/// The last place up to `at` that is not inside a character.
fn boundary(text: &str, at: usize) -> usize {
    (0..=at.min(text.len())).rev().find(|at| text.is_char_boundary(*at)).unwrap_or(0)
}

/// Write a UTF-8 file inside the workspace, creating parent directories if needed.
pub struct WriteFileTool;

impl Tool for WriteFileTool {
    fn name(&self) -> &str {
        "write_file"
    }

    fn description(&self) -> &str {
        "Create or overwrite a text file inside the workspace."
    }

    fn compact_description(&self) -> &str {
        "Create or overwrite a workspace file."
    }

    fn usage_hint(&self) -> Option<&str> {
        Some("Call write_file with {\"path\": \"relative/file.txt\", \"content\": \"full text\"}.")
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Path relative to the workspace root."
                },
                "content": {
                    "type": "string",
                    "description": "Full text content to write to the file."
                }
            },
            "required": ["path", "content"],
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::FileWrite
    }

    fn summarize(&self, args: &Value) -> String {
        let path = args.get("path").and_then(Value::as_str).unwrap_or("?");
        let bytes = args
            .get("content")
            .and_then(Value::as_str)
            .map(str::len)
            .unwrap_or(0);
        format!("write {path} ({bytes} bytes)")
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let Written { file, rel, text: effective_content, dropped_notes, .. } = match Written::of(&args, ctx) {
            Ok(written) => written,
            Err(answer) => return answer,
        };
        let raw_path = args.get("path").and_then(Value::as_str).unwrap_or_default();
        if let Some(parent) = file.parent() {
            if !parent.exists() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    return ToolOutput::err(format!(
                        "failed to create parent directory for '{raw_path}': {e}"
                    ));
                }
            }
        }
        let change = match ctx.write_file(&file, &rel, &effective_content) {
            Ok(change) => change,
            Err(e) => return ToolOutput::err(format!("failed to write '{raw_path}': {e}")),
        };

        let mut header = format!("Wrote {} bytes to {rel}.", effective_content.len());
        if dropped_notes {
            header.push(' ');
            header.push_str(HARNESS_NOTES_LEFT_OUT_NOTE);
        }
        let preview = write_file_preview(&effective_content);
        let done = ToolOutput::ok(
            format!("{header}\n{preview}"),
            format!("wrote {rel} ({} bytes)", effective_content.len()),
        );
        ToolOutput { change: Some(change), ..done }
    }
}

/// A file before and after a call. Nothing is written yet.
struct Written {
    file: PathBuf,
    rel: String,
    before: String,
    text: String,
    dropped_notes: bool,
}

/// The text of the file before and after a call. `None` when it would change nothing.
pub(crate) fn would_write(args: &Value, ctx: &ToolContext<'_>) -> Option<(String, String)> {
    Written::of(args, ctx).ok().map(|written| (written.before, written.text))
}

impl Written {
    /// The error is the answer to a call that writes nothing.
    fn of(args: &Value, ctx: &ToolContext<'_>) -> Result<Self, ToolOutput> {
        let raw_path = match args.get("path").and_then(Value::as_str) {
            Some(p) => p,
            None => return Err(ToolOutput::err("missing 'path'")),
        };
        let content = match args.get("content").and_then(Value::as_str) {
            Some(c) => c,
            None => return Err(ToolOutput::err("missing 'content'")),
        };

        let resolved = match ctx.workspace.resolve_for_write(raw_path) {
            Ok(p) => p,
            Err(e) => return Err(ToolOutput::err(missing_path_error(ctx.workspace, raw_path, &e.to_string()))),
        };
        if resolved.is_dir() {
            let folder = raw_path.trim_end_matches('/');
            return Err(ToolOutput::err(format!(
                "'{raw_path}' is a folder. Pass the path of a file in it, for example '{folder}/name.txt'."
            )));
        }
        let existing = text_before(&resolved, raw_path).map_err(ToolOutput::err)?;

        // Unix refuses such a path above, Windows only when the file is written.
        if resolved.ancestors().skip(1).any(std::path::Path::is_file) {
            return Err(ToolOutput::err(missing_path_error(ctx.workspace, raw_path, "a file stands where a folder is needed")));
        }

        let (cleaned_content, dropped_notes) =
            match crate::line_numbers::strip_reading_notes_and_headers(content) {
                Some(clean) => (clean, true),
                None => (content.to_string(), false),
            };
        if let Some(why) = existing.as_deref().and_then(|before| not_meant(before, &cleaned_content)) {
            return Err(ToolOutput::err(format!("refused to write '{raw_path}': {why}.")));
        }
        let effective_content = like_before(existing.as_deref().unwrap_or_default(), cleaned_content);

        let rel = ctx.workspace.display_path(&resolved);
        if existing.as_deref() == Some(effective_content.as_str()) {
            return Err(ToolOutput::ok(
                format!("{rel} already has exactly this content; nothing was written."),
                format!("{NO_CHANGE_SUMMARY_PREFIX}{rel}"),
            ));
        }

        Ok(Self { file: resolved, rel, before: existing.unwrap_or_default(), text: effective_content, dropped_notes })
    }
}

/// List the entries of a folder inside the workspace.
pub struct ListDirTool;

impl Tool for ListDirTool {
    fn name(&self) -> &str {
        "list_dir"
    }

    fn description(&self) -> &str {
        "List files and folders inside a workspace directory."
    }

    fn compact_description(&self) -> &str {
        "List entries in a workspace directory."
    }

    fn usage_hint(&self) -> Option<&str> {
        Some("Call list_dir with {} or {\"path\": \"relative/dir\"} (defaults to '.').")
    }

    fn parameters_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Directory relative to the workspace root (default '.')."
                }
            },
            "additionalProperties": false
        })
    }

    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }

    fn summarize(&self, args: &Value) -> String {
        let path = args.get("path").and_then(Value::as_str).unwrap_or(".");
        format!("list {path}")
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let raw_path = args.get("path").and_then(Value::as_str).unwrap_or(".");
        let resolved = match ctx.workspace.resolve_existing(raw_path) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(missing_path_error(ctx.workspace, raw_path, &e.to_string())),
        };
        if !resolved.is_dir() {
            return ToolOutput::err(format!(
                "'{raw_path}' is not a directory. Use read_file to inspect a file."
            ));
        }

        let entries = match names(&resolved) {
            Ok(entries) => entries,
            Err(e) => return ToolOutput::err(format!("failed to list '{raw_path}': {e}")),
        };
        let count = entries.len();
        let body = if entries.is_empty() {
            "(empty directory)".to_string()
        } else {
            listing(entries, ctx.output_limit / 2)
        };

        ToolOutput::ok(body, format!("listed {count} entries in {raw_path}"))
    }
}

/// One name per line. When they take more than `limit` bytes, the folders come first, because they
/// lead to the rest, and a last line says how many there are and where the list stops.
fn listing(mut names: Vec<String>, limit: usize) -> String {
    let total = names.len();
    if names.iter().map(|name| name.len() + 1).sum::<usize>() <= limit {
        return names.join("\n");
    }
    names.sort_by_key(|name| !name.ends_with('/'));
    let has_folders = names.first().is_some_and(|name| name.ends_with('/'));
    let mut room = limit;
    names.retain(|name| {
        room = room.saturating_sub(name.len() + 1);
        room > 0
    });
    let up_to = names.last().map(|name| format!(", up to '{name}'")).unwrap_or_default();
    let advice = if has_folders { ". Folders are first: give one of them as \"path\" to see what is in it" } else { "" };
    names.push(format!("[eva: {} of {total} entries shown{up_to}{advice}]", names.len()));
    names.join("\n")
}

pub(super) const PREVIEW_MAX_LINES: usize = 8;
pub(super) const PREVIEW_MAX_LINE_CHARS: usize = 160;

pub(super) fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let taken: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{taken}...")
    } else {
        taken
    }
}

fn write_file_preview(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return "(empty file)".to_string();
    }
    let mut out = String::new();
    for line in lines.iter().take(PREVIEW_MAX_LINES) {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&truncate_chars(line, PREVIEW_MAX_LINE_CHARS));
    }
    if lines.len() > PREVIEW_MAX_LINES {
        let remaining = lines.len() - PREVIEW_MAX_LINES;
        let word = if remaining == 1 { "line" } else { "lines" };
        out.push_str(&format!("\n[... {remaining} more {word}]"));
    }
    out
}

pub use eva_approvals::listing::LINE_NUMBERS_HEADER;

/// Minimum width of the right-aligned line-number column.
const LINE_NUMBER_MIN_WIDTH: usize = 4;

fn line_number_width(max_line: usize) -> usize {
    max_line.max(1).to_string().len().max(LINE_NUMBER_MIN_WIDTH)
}

fn format_numbered_line(line_no: usize, width: usize, text: &str) -> String {
    format!("{line_no:>width$}\t| {text}")
}

pub(crate) const LINE_NUMBERS_LEFT_OUT_NOTE: &str =
    "Line numbers were left out because they are not part of the file.";

pub(crate) const HARNESS_NOTES_LEFT_OUT_NOTE: &str =
    "Harness notes were left out because they are not part of the file.";

/// Parse a leading 1-based `<spaces><N>\t| ` line-number prefix produced by the current layout.
/// Returns `(line_number, line_text, matched_prefix)`.
pub(crate) fn parse_new_line_number_prefix(line: &str) -> Option<(usize, &str, &str)> {
    let bytes = line.as_bytes();
    let mut pos = 0usize;
    while pos < bytes.len() && bytes[pos] == b' ' {
        pos += 1;
    }
    let digit_start = pos;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos == digit_start {
        return None;
    }
    let num: usize = line[digit_start..pos].parse().ok()?;
    if num == 0 {
        return None;
    }
    let tail = &line[pos..];
    if tail.starts_with("\t| ") {
        Some((num, &line[pos + 3..], &line[..pos + 3]))
    } else if tail == "\t|" {
        Some((num, "", &line[..pos + 2]))
    } else {
        None
    }
}

/// Parse a leading 1-based `<N>: ` line-number prefix from the legacy layout.
/// Returns `(line_number, line_text, matched_prefix)`.
pub(super) fn parse_legacy_line_number_prefix(line: &str) -> Option<(usize, &str, &str)> {
    let bytes = line.as_bytes();
    let mut digits = 0usize;
    while digits < bytes.len() && bytes[digits].is_ascii_digit() {
        digits += 1;
    }
    if digits == 0 || digits + 2 > bytes.len() {
        return None;
    }
    if bytes[digits] != b':' || bytes[digits + 1] != b' ' {
        return None;
    }
    let num: usize = line[..digits].parse().ok()?;
    if num == 0 {
        return None;
    }
    Some((num, &line[digits + 2..], &line[..digits + 2]))
}

pub(crate) use eva_approvals::listing::{
    is_harness_note_line, is_reading_note_line, normalize_to_crlf,
};

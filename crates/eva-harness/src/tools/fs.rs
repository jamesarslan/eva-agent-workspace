//! Built-in file tools confined to the workspace.

use std::path::Path;

use serde_json::{json, Value};

use crate::approval::ToolKind;
use crate::tool::{Tool, ToolContext, ToolOutput};
use crate::workspace::Workspace;

pub(crate) const NO_CHANGE_SUMMARY_PREFIX: &str = "no change to ";

pub(crate) fn is_no_change_output(output: &ToolOutput) -> bool {
    !output.is_error && output.summary.starts_with(NO_CHANGE_SUMMARY_PREFIX)
}

fn no_change_edit_output(rel: &str) -> ToolOutput {
    ToolOutput::ok(
        format!(
            "Nothing was changed in {rel} because old_text and new_text are the same; provide the new text you want or move on to the next step."
        ),
        format!("{NO_CHANGE_SUMMARY_PREFIX}{rel}"),
    )
}

/// Read a UTF-8 file inside the workspace, optionally limited to a 1-based line range.
pub struct ReadFileTool;

impl Tool for ReadFileTool {
    fn name(&self) -> &str {
        "read_file"
    }

    fn description(&self) -> &str {
        "Read a text file inside the workspace, optionally between start_line and end_line. Set numbered: true only when you need line numbers to name a line to a person; never write numbered text back into a file."
    }

    fn compact_description(&self) -> &str {
        "Read a workspace file, optionally by 1-based line range. Set numbered: true only to name a line to a person; never write numbered text back."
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
        let raw_path = match args.get("path").and_then(Value::as_str) {
            Some(p) => p,
            None => return ToolOutput::err("missing 'path'"),
        };
        let resolved = match ctx.workspace.resolve_existing(raw_path) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(missing_path_error(ctx.workspace, raw_path, &e.to_string())),
        };
        if resolved.is_dir() {
            return ToolOutput::err(format!(
                "'{raw_path}' is a directory, not a file. Use list_dir to list its entries."
            ));
        }

        let content = match std::fs::read_to_string(&resolved) {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(format!("failed to read '{raw_path}': {e}")),
        };

        let start = args
            .get("start_line")
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(1);
        let end = args
            .get("end_line")
            .and_then(Value::as_u64)
            .map(|n| n as usize);
        let numbered = args
            .get("numbered")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if let Some(e) = end {
            if e < start {
                return ToolOutput::err(format!(
                    "end_line ({e}) cannot be smaller than start_line ({start}). Pass 1-based integers with start_line <= end_line."
                ));
            }
        }

        let lines: Vec<&str> = content.lines().collect();
        let total_lines = lines.len();
        let start_idx = start.saturating_sub(1);
        let end_idx = end.map(|e| e.min(total_lines)).unwrap_or(total_lines);

        if start_idx >= total_lines {
            let msg = if total_lines == 0 {
                "[eva: empty file (0 lines)]\n".to_string()
            } else {
                format!(
                    "[eva: {total_lines} lines total; start_line {start} is past the end, ask for lines 1-{total_lines}]\n"
                )
            };
            return ToolOutput::ok(msg, format!("read 0 lines from {raw_path}"));
        }

        let width = line_number_width(end_idx);
        let mut out = String::new();
        let mut shown = 0usize;
        let mut last_shown_line = start_idx;
        let mut truncated = false;
        for (offset, line) in lines[start_idx..end_idx].iter().enumerate() {
            let line_no = start_idx + offset + 1;
            let entry = if numbered {
                format!("{}\n", format_numbered_line(line_no, width, line))
            } else {
                format!("{line}\n")
            };
            if out.len() + entry.len() > ctx.output_limit {
                if shown == 0 {
                    let remaining = ctx.output_limit.saturating_sub(out.len());
                    let mut cut = remaining.min(entry.len());
                    while cut > 0 && !entry.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    out.push_str(&entry[..cut]);
                    if !out.ends_with('\n') {
                        out.push('\n');
                    }
                    shown = 1;
                    last_shown_line = line_no;
                }
                truncated = true;
                break;
            }
            out.push_str(&entry);
            shown += 1;
            last_shown_line = line_no;
        }

        let footer = if truncated && last_shown_line < end_idx {
            let next_start = last_shown_line + 1;
            format!(
                "[eva: lines {start}-{last_shown_line} of {total_lines}; truncated, call read_file with start_line={next_start} and end_line={end_idx} next]\n"
            )
        } else if truncated {
            format!("[eva: lines {start}-{last_shown_line} of {total_lines}; truncated]\n")
        } else {
            format!("[eva: lines {start}-{last_shown_line} of {total_lines}]\n")
        };
        out.push_str(&footer);

        ToolOutput::ok(out, format!("read {shown} lines from {raw_path}"))
    }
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
        let raw_path = match args.get("path").and_then(Value::as_str) {
            Some(p) => p,
            None => return ToolOutput::err("missing 'path'"),
        };
        let content = match args.get("content").and_then(Value::as_str) {
            Some(c) => c,
            None => return ToolOutput::err("missing 'content'"),
        };

        let resolved = match ctx.workspace.resolve_for_write(raw_path) {
            Ok(p) => p,
            Err(e) => return ToolOutput::err(e.to_string()),
        };

        if let Some(parent) = resolved.parent() {
            if !parent.exists() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    return ToolOutput::err(format!(
                        "failed to create parent directory for '{raw_path}': {e}"
                    ));
                }
            }
        }

        let existing = if resolved.is_file() {
            std::fs::read_to_string(&resolved).ok()
        } else {
            None
        };

        let (cleaned_content, dropped_notes) =
            match crate::line_numbers::strip_reading_notes_and_headers(content) {
                Some(clean) => (clean, true),
                None => (content.to_string(), false),
            };
        let effective_content =
            preserve_file_line_endings(existing.as_deref(), &cleaned_content);

        let rel = ctx.workspace.display_path(&resolved);
        if existing.as_deref() == Some(effective_content.as_str()) {
            return ToolOutput::ok(
                format!("{rel} already has exactly this content; nothing was written."),
                format!("{NO_CHANGE_SUMMARY_PREFIX}{rel}"),
            );
        }

        if let Err(e) = std::fs::write(&resolved, &effective_content) {
            return ToolOutput::err(format!("failed to write '{raw_path}': {e}"));
        }

        let mut header = format!("Wrote {} bytes to {rel}.", effective_content.len());
        if dropped_notes {
            header.push(' ');
            header.push_str(HARNESS_NOTES_LEFT_OUT_NOTE);
        }
        let preview = write_file_preview(&effective_content);
        ToolOutput::ok(
            format!("{header}\n{preview}"),
            format!("wrote {rel} ({} bytes)", effective_content.len()),
        )
    }
}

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
        let path = args.get("path").and_then(Value::as_str).unwrap_or("?");
        format!("edit {path}")
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let raw_path = match args.get("path").and_then(Value::as_str) {
            Some(p) => p,
            None => return ToolOutput::err("missing 'path'"),
        };
        let old_text = match args.get("old_text").and_then(Value::as_str) {
            Some(s) => s,
            None => return ToolOutput::err("missing 'old_text'"),
        };
        let new_text = match args.get("new_text").and_then(Value::as_str) {
            Some(s) => s,
            None => return ToolOutput::err("missing 'new_text'"),
        };
        let replace_all = args
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let resolved = match ctx.workspace.resolve_existing(raw_path) {
            Ok(p) => p,
            Err(e) => {
                if ctx.workspace.resolve_for_write(raw_path).is_ok() {
                    return ToolOutput::err(format!(
                        "'{raw_path}' does not exist. To create a new file, use write_file."
                    ));
                }
                return ToolOutput::err(missing_path_error(
                    ctx.workspace,
                    raw_path,
                    &e.to_string(),
                ));
            }
        };
        if resolved.is_dir() {
            return ToolOutput::err(format!(
                "'{raw_path}' is a directory, not a file. Pass a file path relative to the workspace root."
            ));
        }

        if old_text.is_empty() {
            return ToolOutput::err(
                "old_text must not be empty. Read the file first and pass the exact text to replace.",
            );
        }

        let rel = ctx.workspace.display_path(&resolved);
        if old_text == new_text {
            return no_change_edit_output(&rel);
        }

        let current = match std::fs::read_to_string(&resolved) {
            Ok(c) => c,
            Err(e) => return ToolOutput::err(format!("failed to read '{raw_path}': {e}")),
        };

        let (effective_old_raw, old_dropped_notes) =
            match crate::line_numbers::strip_reading_notes_and_headers(old_text) {
                Some(clean) if !clean.is_empty() && current.contains(&clean) => (clean, true),
                _ => (old_text.to_string(), false),
            };
        let (mut effective_new, new_dropped_notes) =
            match crate::line_numbers::strip_reading_notes_and_headers(new_text) {
                Some(clean) => (clean, true),
                None => (new_text.to_string(), false),
            };
        let stripped_note: Option<&'static str> = if old_dropped_notes || new_dropped_notes {
            Some(HARNESS_NOTES_LEFT_OUT_NOTE)
        } else {
            None
        };

        let current_uses_crlf = current.contains("\r\n");
        let mut effective_old = effective_old_raw;
        let mut match_offsets: Vec<usize> =
            current.match_indices(&effective_old).map(|(i, _)| i).collect();
        if match_offsets.is_empty() && current_uses_crlf && !effective_old.contains("\r\n") {
            let crlf_old = normalize_to_crlf(&effective_old);
            let crlf_offsets: Vec<usize> =
                current.match_indices(&crlf_old).map(|(i, _)| i).collect();
            if !crlf_offsets.is_empty() {
                effective_old = crlf_old;
                match_offsets = crlf_offsets;
            }
        }
        let count = match_offsets.len();
        if count == 0 {
            if let Some(example) = first_line_number_prefix(old_text) {
                return ToolOutput::err(format!(
                    "refused to edit '{raw_path}': old_text includes line numbers such as '{example}'; they are only shown by read_file and are not in the file"
                ));
            }
            return ToolOutput::err(format!(
                "refused to edit '{raw_path}': old_text was not found. Call read_file on '{raw_path}' to copy the exact lines before retrying."
            ));
        }
        if count > 1 && !replace_all {
            let line_list = format_match_lines(&current, &match_offsets, 10);
            return ToolOutput::err(format!(
                "refused to edit '{raw_path}': old_text matched {count} times (lines {line_list}); pass replace_all: true to replace every occurrence, or provide more surrounding context so it matches once."
            ));
        }

        if current_uses_crlf {
            effective_new = normalize_to_crlf(&effective_new);
        }

        let offsets_to_apply = if replace_all {
            &match_offsets[..]
        } else {
            &match_offsets[..1]
        };
        let replaces_eof = offsets_to_apply
            .last()
            .is_some_and(|&off| off + effective_old.len() == current.len());
        if replaces_eof
            && current.ends_with('\n')
            && !effective_new.is_empty()
            && !effective_new.ends_with('\n')
        {
            let eol = if current_uses_crlf { "\r\n" } else { "\n" };
            effective_new.push_str(eol);
        }
        let (updated, changed_ranges) = apply_replacements(
            &current,
            effective_old.len(),
            &effective_new,
            offsets_to_apply,
        );
        if updated == current {
            return no_change_edit_output(&rel);
        }
        if let Err(e) = std::fs::write(&resolved, &updated) {
            return ToolOutput::err(format!("failed to write '{raw_path}': {e}"));
        }

        let mut header = if replace_all && count > 1 {
            format!("Edited {rel} (replaced {count} occurrences).")
        } else {
            format!("Edited {rel}.")
        };
        if let Some(note) = stripped_note {
            header.push(' ');
            header.push_str(note);
        }
        let preview = edit_file_preview(&updated, &changed_ranges);
        ToolOutput::ok(format!("{header}\n{preview}"), format!("edited {rel}"))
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

        let read_dir = match std::fs::read_dir(&resolved) {
            Ok(rd) => rd,
            Err(e) => return ToolOutput::err(format!("failed to list '{raw_path}': {e}")),
        };

        let mut entries = Vec::new();
        for item in read_dir.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                entries.push(format!("{name}/"));
            } else {
                entries.push(name);
            }
        }
        entries.sort();

        let count = entries.len();
        let body = if entries.is_empty() {
            "(empty directory)".to_string()
        } else {
            entries.join("\n")
        };

        ToolOutput::ok(body, format!("listed {count} entries in {raw_path}"))
    }
}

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
        let query = match args.get("query").and_then(Value::as_str) {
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

        let mut stats = SearchStats::default();
        search_path(
            ctx.workspace,
            &resolved,
            query,
            max_matches,
            &mut stats,
        );

        if stats.total_matches == 0 {
            return ToolOutput::ok("No matches found. (0 matches across 0 files.)", "0 matches");
        }

        let file_word = if stats.total_files == 1 { "file" } else { "files" };
        let match_word = if stats.total_matches == 1 {
            "match"
        } else {
            "matches"
        };

        // Assemble match lines within output_limit, reserving room for the final summary line.
        let mut shown = 0usize;
        let mut body = String::new();
        let mut byte_truncated = false;
        let reserve = 128usize;
        let line_budget = ctx.output_limit.saturating_sub(reserve);

        for (rel, line_no, line) in &stats.matches {
            let entry = format!("{rel}:{line_no}: {line}");
            let extra = if body.is_empty() {
                entry.len()
            } else {
                1 + entry.len()
            };
            if shown > 0 && body.len() + extra > line_budget {
                byte_truncated = true;
                break;
            }
            if !body.is_empty() {
                body.push('\n');
            }
            let first_budget = line_budget.saturating_sub(body.len()).max(40);
            if entry.len() > first_budget && shown == 0 {
                body.push_str(&truncate_chars(&entry, first_budget));
                shown += 1;
                byte_truncated = true;
                break;
            }
            body.push_str(&entry);
            shown += 1;
        }

        let summary_line = if !byte_truncated && shown == stats.total_matches {
            format!(
                "Found {} {} across {} {} (all shown).",
                stats.total_matches, match_word, stats.total_files, file_word
            )
        } else if byte_truncated {
            format!(
                "Showing {} of {} {} across {} {} (output truncated; more matches exist).",
                shown, stats.total_matches, match_word, stats.total_files, file_word
            )
        } else {
            format!(
                "Showing {} of {} {} across {} {} (more matches exist).",
                shown, stats.total_matches, match_word, stats.total_files, file_word
            )
        };

        if !body.is_empty() {
            body.push('\n');
        }
        body.push_str(&summary_line);

        ToolOutput::ok(body, format!("found {} match(es)", stats.total_matches))
    }
}

#[derive(Default)]
struct SearchStats {
    matches: Vec<(String, usize, String)>,
    total_matches: usize,
    total_files: usize,
}

fn search_path(
    workspace: &Workspace,
    path: &Path,
    query: &str,
    max_matches: usize,
    stats: &mut SearchStats,
) {
    if path.is_file() {
        let Ok(content) = std::fs::read_to_string(path) else {
            return;
        };
        let rel = workspace.display_path(path);
        let mut file_had_match = false;
        for (idx, line) in content.lines().enumerate() {
            if line.contains(query) {
                stats.total_matches += 1;
                file_had_match = true;
                if stats.matches.len() < max_matches {
                    stats.matches.push((rel.clone(), idx + 1, line.to_string()));
                }
            }
        }
        if file_had_match {
            stats.total_files += 1;
        }
        return;
    }

    let Ok(read_dir) = std::fs::read_dir(path) else {
        return;
    };
    let mut entries: Vec<_> = read_dir.flatten().collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        // Never follow symlinks outside the workspace.
        let child_path = entry.path();
        if ft.is_symlink() {
            let Ok(canon) = std::fs::canonicalize(&child_path) else {
                continue;
            };
            if !canon.starts_with(workspace.root()) {
                continue;
            }
            search_path(workspace, &canon, query, max_matches, stats);
        } else {
            search_path(workspace, &child_path, query, max_matches, stats);
        }
    }
}

const PREVIEW_MAX_LINES: usize = 8;
const PREVIEW_MAX_LINE_CHARS: usize = 160;

fn truncate_chars(s: &str, max_chars: usize) -> String {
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

fn byte_offset_to_line(text: &str, byte_offset: usize) -> usize {
    text[..byte_offset.min(text.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1
}

fn format_match_lines(text: &str, offsets: &[usize], cap: usize) -> String {
    let mut parts: Vec<String> = offsets
        .iter()
        .take(cap)
        .map(|&off| byte_offset_to_line(text, off).to_string())
        .collect();
    if offsets.len() > cap {
        parts.push(format!("... (+{} more)", offsets.len() - cap));
    }
    parts.join(", ")
}

fn apply_replacements(
    current: &str,
    old_len: usize,
    new_text: &str,
    offsets: &[usize],
) -> (String, Vec<(usize, usize)>) {
    let mut updated = String::with_capacity(current.len());
    let mut ranges = Vec::with_capacity(offsets.len());
    let mut last_end = 0usize;
    for &offset in offsets {
        updated.push_str(&current[last_end..offset]);
        let start_b = updated.len();
        updated.push_str(new_text);
        let end_b = updated.len();
        ranges.push((start_b, end_b));
        last_end = offset + old_len;
    }
    updated.push_str(&current[last_end..]);
    (updated, ranges)
}

fn edit_file_preview(updated: &str, changed_ranges: &[(usize, usize)]) -> String {
    let lines: Vec<&str> = updated.lines().collect();
    if lines.is_empty() {
        return "(file is now empty)".to_string();
    }
    let mut line_nums: Vec<usize> = Vec::new();
    for &(start_b, end_b) in changed_ranges {
        let start_line = byte_offset_to_line(updated, start_b).min(lines.len());
        let end_line = if end_b > start_b {
            let eff_end = if updated.as_bytes()[end_b - 1] == b'\n' {
                end_b - 1
            } else {
                end_b
            };
            byte_offset_to_line(updated, eff_end).min(lines.len())
        } else {
            start_line
        };
        for ln in start_line..=end_line {
            if line_nums.last() != Some(&ln) {
                line_nums.push(ln);
            }
        }
    }
    let mut out = String::new();
    for &ln in line_nums.iter().take(PREVIEW_MAX_LINES) {
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&truncate_chars(lines[ln - 1], PREVIEW_MAX_LINE_CHARS));
    }
    if line_nums.len() > PREVIEW_MAX_LINES {
        let remaining = line_nums.len() - PREVIEW_MAX_LINES;
        let word = if remaining == 1 { "line" } else { "lines" };
        out.push_str(&format!("\n[... {remaining} more changed {word}]"));
    }
    out
}

fn missing_path_error(workspace: &Workspace, raw_path: &str, fallback: &str) -> String {
    let Ok(candidate) = workspace.resolve_for_write(raw_path) else {
        return fallback.to_string();
    };
    let Some(parent) = candidate.parent() else {
        return fallback.to_string();
    };
    if !parent.starts_with(workspace.root()) || !parent.is_dir() {
        return fallback.to_string();
    }
    let target = candidate
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(raw_path);
    let suggestions = suggest_close_names(parent, target, 5);
    let parent_display = workspace.display_path(parent);
    if suggestions.is_empty() {
        format!("'{raw_path}' does not exist because '{parent_display}' is empty.")
    } else {
        format!(
            "'{raw_path}' does not exist; try one of these names in '{parent_display}': {}.",
            suggestions.join(", ")
        )
    }
}

fn suggest_close_names(parent: &Path, target: &str, limit: usize) -> Vec<String> {
    let Ok(read_dir) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let target_lower = target.to_ascii_lowercase();
    let mut ranked: Vec<(usize, String)> = Vec::new();

    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let display = if is_dir {
            format!("{name}/")
        } else {
            name.clone()
        };
        let cand_lower = name.to_ascii_lowercase();
        let score = if cand_lower == target_lower {
            0
        } else if cand_lower.starts_with(&target_lower) || target_lower.starts_with(&cand_lower) {
            1 + cand_lower.len().abs_diff(target_lower.len())
        } else if cand_lower.contains(&target_lower) || target_lower.contains(&cand_lower) {
            5 + cand_lower.len().abs_diff(target_lower.len())
        } else {
            10 + levenshtein(&target_lower, &cand_lower)
        };
        ranked.push((score, display));
    }

    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().take(limit).map(|(_, name)| name).collect()
}

fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    if a_chars.is_empty() {
        return b_chars.len();
    }
    if b_chars.is_empty() {
        return a_chars.len();
    }

    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];

    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            curr[j + 1] = (prev[j + 1] + 1)
                .min(curr[j] + 1)
                .min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

/// Header printed on the first line of every numbered file listing, search result, or preview.
pub const LINE_NUMBERS_HEADER: &str =
    "line numbers are on the left and are not part of the file";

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
fn parse_legacy_line_number_prefix(line: &str) -> Option<(usize, &str, &str)> {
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

/// Return `true` when `line` is a uniform `read_file` footer note (`[eva: ...]`).
pub(crate) fn is_reading_note_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("[eva:") && trimmed.ends_with(']')
}

/// Return `true` when `line` is either the legacy numbered-listing header or a `[eva: ...]`
/// reading note.
pub(crate) fn is_reading_note_or_header(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed == LINE_NUMBERS_HEADER || is_reading_note_line(trimmed)
}

/// Return `true` when `line` is a harness-inserted note line (`[note: ...]`, `[eva: ...]`,
/// a lone `...`, or the legacy numbered-listing header).
pub(crate) fn is_harness_note_line(line: &str) -> bool {
    let trimmed = line.trim();
    (trimmed.starts_with("[note:") && trimmed.ends_with(']'))
        || is_reading_note_line(trimmed)
        || trimmed == "..."
        || trimmed == LINE_NUMBERS_HEADER
}

pub(crate) fn normalize_to_crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Preserve an existing file's line-ending style (`\r\n` vs `\n`) and trailing newline.
///
/// - For a new or previously empty file, `new_content` is returned verbatim.
/// - When overwriting a file that used `\r\n`, bare `\n` line ends in `new_content` are
///   converted to `\r\n`.
/// - When overwriting a file that ended with a line end, a non-empty `new_content` that
///   omits a final line end gets the file's line end appended.
/// - When overwriting a file that had no final line end, no final line end is added.
fn preserve_file_line_endings(existing: Option<&str>, new_content: &str) -> String {
    let Some(prev) = existing else {
        return new_content.to_string();
    };
    if prev.is_empty() {
        return new_content.to_string();
    }
    let prev_uses_crlf = prev.contains("\r\n");
    let prev_ends_with_nl = prev.ends_with('\n');
    let prev_eol = if prev_uses_crlf { "\r\n" } else { "\n" };

    let mut out = if prev_uses_crlf {
        normalize_to_crlf(new_content)
    } else {
        new_content.to_string()
    };

    if prev_ends_with_nl && !out.is_empty() && !out.ends_with('\n') {
        out.push_str(prev_eol);
    }
    out
}

fn first_line_number_prefix(text: &str) -> Option<String> {
    for line in text.lines() {
        if let Some((_, _, prefix)) = parse_new_line_number_prefix(line)
            .or_else(|| parse_legacy_line_number_prefix(line))
        {
            return Some(prefix.to_string());
        }
    }
    None
}

//! Import earlier conversations from ChatGPT and Claude data exports (`eva import`).

use std::env;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use eva_sessions::{
    carry_over, carry_over_id, list_chatgpt_export, list_claude_export, CarryOverOptions,
    CarryOverSource, ExportConversation, ExportFormat,
};
use serde::de::{self, DeserializeSeed, SeqAccess, Visitor};
use serde::Serialize;
use serde_json::{Map, Value};
use zip::ZipArchive;

use crate::harness_cmd::sessions_dir;
use crate::{emit_error, out_line, plural, print_json, Style};

const EARLY_STOP: &str = "__eva_import_detect_stop__";
const MAX_DETECT_PROBE: usize = 10;

#[derive(Subcommand)]
pub(crate) enum ImportAction {
    /// List conversations in a ChatGPT or Claude data export (zip or conversations.json).
    List {
        /// Path to the exported .zip file or conversations.json.
        file: PathBuf,

        /// Maximum number of conversations to show.
        #[arg(long)]
        limit: Option<usize>,

        /// Filter conversations whose title contains these words.
        #[arg(long)]
        search: Option<String>,
    },

    /// Carry one conversation from a ChatGPT or Claude export into an Eva session.
    Chat {
        /// Path to the exported .zip file or conversations.json.
        file: PathBuf,

        /// Conversation ID (full ID or unique prefix from `eva import list`).
        id: String,

        /// Workspace folder to record on the carried-over session (defaults to current folder).
        #[arg(long)]
        workspace: Option<PathBuf>,
    },

    /// Carry all conversations from a ChatGPT or Claude export into Eva sessions.
    All {
        /// Path to the exported .zip file or conversations.json.
        file: PathBuf,

        /// Workspace folder to record on carried-over sessions (defaults to current folder).
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
}

#[derive(Serialize)]
struct ImportListOutput {
    file: String,
    format: String,
    total: usize,
    shown: usize,
    conversations: Vec<ExportConversation>,
}

#[derive(Serialize)]
struct ImportChatOutput {
    format: String,
    id: String,
    source_id: String,
    source_tool: String,
    title: String,
    messages: usize,
    already_existed: bool,
    continue_command: String,
}

#[derive(Serialize)]
struct ImportSkippedItem {
    id: String,
    title: String,
    reason: String,
}

#[derive(Serialize)]
struct ImportAllOutput {
    file: String,
    format: String,
    total: usize,
    carried_over: usize,
    already_there: usize,
    skipped_count: usize,
    skipped: Vec<ImportSkippedItem>,
    session_ids: Vec<String>,
}

pub(crate) fn run_import(action: ImportAction, json: bool, style: &Style) -> io::Result<ExitCode> {
    match action {
        ImportAction::List {
            file,
            limit,
            search,
        } => run_list(&file, limit, search.as_deref(), json, style),
        ImportAction::Chat {
            file,
            id,
            workspace,
        } => run_chat(&file, &id, workspace.as_deref(), json, style),
        ImportAction::All { file, workspace } => {
            run_all(&file, workspace.as_deref(), json, style)
        }
    }
}

fn is_zip_magic(bytes: &[u8; 4]) -> bool {
    matches!(bytes, b"PK\x03\x04" | b"PK\x05\x06" | b"PK\x07\x08")
}

fn find_conversations_json_index(archive: &mut ZipArchive<File>) -> Option<usize> {
    let mut nested_match: Option<usize> = None;
    for idx in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(idx) else {
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        // An entry whose name cannot be read is skipped, like any other unreadable entry.
        let Ok(name) = entry.name() else {
            continue;
        };
        if name.starts_with("__MACOSX/") {
            continue;
        }
        if name.eq_ignore_ascii_case("conversations.json") {
            return Some(idx);
        }
        if nested_match.is_none() {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with("/conversations.json") || lower.ends_with("\\conversations.json") {
                nested_match = Some(idx);
            }
        }
    }
    nested_match
}

fn classify_object(obj: &Map<String, Value>) -> Option<ExportFormat> {
    if obj.contains_key("mapping")
        || obj.contains_key("conversation_id")
        || obj.contains_key("create_time")
        || obj.contains_key("current_node")
    {
        return Some(ExportFormat::ChatGpt);
    }
    if obj.contains_key("chat_messages")
        || obj.contains_key("uuid")
        || obj.contains_key("created_at")
    {
        return Some(ExportFormat::Claude);
    }
    None
}

struct FormatDetectSeed<'a> {
    detected: &'a mut Option<ExportFormat>,
    saw_any: &'a mut bool,
}

impl<'de> DeserializeSeed<'de> for FormatDetectSeed<'_> {
    type Value = ();

    fn deserialize<D>(self, deserializer: D) -> Result<Self::Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for FormatDetectSeed<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a top-level JSON array of conversations")
    }

    fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
    where
        A: SeqAccess<'de>,
    {
        let mut probed = 0usize;
        while let Some(item) = seq.next_element::<Value>()? {
            *self.saw_any = true;
            if let Some(obj) = item.as_object() {
                if let Some(fmt) = classify_object(obj) {
                    *self.detected = Some(fmt);
                    return Err(de::Error::custom(EARLY_STOP));
                }
            }
            probed += 1;
            if probed >= MAX_DETECT_PROBE {
                return Err(de::Error::custom(EARLY_STOP));
            }
        }
        Ok(())
    }
}

fn detect_format_from_reader<R: Read>(reader: R) -> Result<ExportFormat, String> {
    let mut de = serde_json::Deserializer::from_reader(BufReader::new(reader));
    let mut detected = None;
    let mut saw_any = false;
    let seed = FormatDetectSeed {
        detected: &mut detected,
        saw_any: &mut saw_any,
    };
    match seed.deserialize(&mut de) {
        Ok(()) => {}
        Err(_) if detected.is_some() => {}
        Err(err) if err.to_string().contains(EARLY_STOP) => {}
        Err(err) => return Err(format!("Could not parse export JSON: {err}")),
    }

    if let Some(fmt) = detected {
        Ok(fmt)
    } else if !saw_any {
        Err(
            "This export file contains no conversations, so its format (ChatGPT or Claude) could not be determined."
                .to_string(),
        )
    } else {
        Err("Could not recognize this file as a ChatGPT or Claude data export.".to_string())
    }
}

/// Detect whether `path` (a `.zip` archive or plain `conversations.json`) is a ChatGPT or Claude export.
pub(crate) fn detect_export_format(path: &Path) -> Result<ExportFormat, String> {
    let meta = fs::metadata(path)
        .map_err(|err| format!("Could not read export file '{}': {err}", path.display()))?;
    if !meta.file_type().is_file() {
        return Err(format!("'{}' is not a regular file.", path.display()));
    }
    let mut file = File::open(path)
        .map_err(|err| format!("Could not open export file '{}': {err}", path.display()))?;

    let mut magic = [0u8; 4];
    let n = file
        .read(&mut magic)
        .map_err(|err| format!("Could not read export file '{}': {err}", path.display()))?;
    file.seek(SeekFrom::Start(0))
        .map_err(|err| format!("Could not rewind export file '{}': {err}", path.display()))?;

    if n == 4 && is_zip_magic(&magic) {
        let mut archive = ZipArchive::new(file)
            .map_err(|err| format!("Could not open zip archive '{}': {err}", path.display()))?;
        let idx = find_conversations_json_index(&mut archive).ok_or_else(|| {
            format!(
                "Zip archive '{}' does not contain conversations.json.",
                path.display()
            )
        })?;
        let entry = archive.by_index(idx).map_err(|err| {
            format!(
                "Could not read conversations.json from '{}': {err}",
                path.display()
            )
        })?;
        detect_format_from_reader(entry)
    } else {
        detect_format_from_reader(file)
    }
}

fn list_export(path: &Path) -> Result<(ExportFormat, Vec<ExportConversation>), String> {
    let format = detect_export_format(path)?;
    let mut rows = match format {
        ExportFormat::ChatGpt => list_chatgpt_export(path),
        ExportFormat::Claude => list_claude_export(path),
    }
    .map_err(|err| err.to_string())?;

    // Sort newest first by updated timestamp (falling back to created).
    rows.sort_by(|a, b| {
        let a_ts = if !a.updated.is_empty() {
            a.updated.as_str()
        } else {
            a.created.as_str()
        };
        let b_ts = if !b.updated.is_empty() {
            b.updated.as_str()
        } else {
            b.created.as_str()
        };
        b_ts.cmp(a_ts).then_with(|| a.id.cmp(&b.id))
    });

    Ok((format, rows))
}

fn short_id(id: &str) -> &str {
    &id[..id.len().min(12)]
}

fn matches_search(title: &str, query: &str) -> bool {
    let low_title = title.to_ascii_lowercase();
    query
        .split_whitespace()
        .all(|word| low_title.contains(&word.to_ascii_lowercase()))
}

fn resolve_workspace_string(workspace: Option<&Path>) -> Result<String, String> {
    let dir = match workspace {
        Some(p) => p.to_path_buf(),
        None => env::current_dir()
            .map_err(|err| format!("Could not determine current folder: {err}"))?,
    };
    Ok(dir.to_string_lossy().into_owned())
}

fn run_list(
    file: &Path,
    limit: Option<usize>,
    search: Option<&str>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let (format, mut rows) = match list_export(file) {
        Ok(res) => res,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let total = rows.len();

    if let Some(words) = search.map(str::trim).filter(|s| !s.is_empty()) {
        rows.retain(|row| matches_search(&row.title, words));
    }
    if let Some(cap) = limit {
        rows.truncate(cap);
    }

    if json {
        return print_json(&ImportListOutput {
            file: file.to_string_lossy().into_owned(),
            format: format.as_str().to_string(),
            total,
            shown: rows.len(),
            conversations: rows,
        });
    }

    out_line(&format!(
        "Detected {} export ({} total).",
        format.as_str(),
        plural(total, "conversation", "conversations")
    ))?;

    if rows.is_empty() {
        out_line("No matching conversations.")?;
        return Ok(ExitCode::SUCCESS);
    }

    for row in &rows {
        let when = if !row.updated.is_empty() {
            row.updated.as_str()
        } else {
            row.created.as_str()
        };
        let msgs = plural(row.message_count, "message", "messages");
        out_line(&format!(
            "{}  {:<20}  {:<12}  {}",
            style.dim(short_id(&row.id)),
            when,
            msgs,
            row.title
        ))?;
    }

    Ok(ExitCode::SUCCESS)
}

fn resolve_export_id(rows: &[ExportConversation], needle: &str) -> Result<ExportConversation, String> {
    let needle = needle.trim();
    if needle.is_empty() {
        return Err("Provide a conversation ID from `eva import list`.".to_string());
    }
    if let Some(exact) = rows.iter().find(|r| r.id == needle) {
        return Ok(exact.clone());
    }
    let matches: Vec<&ExportConversation> =
        rows.iter().filter(|r| r.id.starts_with(needle)).collect();
    match matches.len() {
        0 => Err(format!(
            "No conversation matching '{needle}' in this export. Run `eva import list` to see available IDs."
        )),
        1 => Ok(matches[0].clone()),
        _ => Err(format!(
            "More than one conversation starts with '{needle}'. Use a longer ID."
        )),
    }
}

fn run_chat(
    file: &Path,
    id: &str,
    workspace: Option<&Path>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let (format, rows) = match list_export(file) {
        Ok(res) => res,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let conv = match resolve_export_id(&rows, id) {
        Ok(c) => c,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let ws = match resolve_workspace_string(workspace) {
        Ok(w) => w,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let target_dir = sessions_dir();
    let expected_id = carry_over_id(format.as_str(), &conv.id);
    let already_existed = target_dir.join(format!("{expected_id}.jsonl")).is_file();

    let source = match format {
        ExportFormat::ChatGpt => CarryOverSource::ChatGptExport {
            path: file,
            conversation_id: &conv.id,
        },
        ExportFormat::Claude => CarryOverSource::ClaudeExport {
            path: file,
            conversation_id: &conv.id,
        },
    };
    let opts = CarryOverOptions {
        workspace: ws,
        model: String::new(),
    };
    let carried = match carry_over(source, &target_dir, &opts) {
        Ok(c) => c,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    let continue_command = format!("eva chat --session {}", carried.id);

    if json {
        return print_json(&ImportChatOutput {
            format: format.as_str().to_string(),
            id: carried.id,
            source_id: carried.source_id,
            source_tool: carried.source_tool,
            title: carried.source_title,
            messages: carried.message_count,
            already_existed,
            continue_command,
        });
    }

    let verb = if already_existed {
        "Already carried over"
    } else {
        "Carried over"
    };
    out_line(&format!(
        "{} from {}: \"{}\" -> {} ({})",
        style.green(verb),
        carried.source_tool,
        carried.source_title,
        carried.id,
        plural(carried.message_count, "message", "messages")
    ))?;
    out_line(&format!("Continue with: {continue_command}"))?;
    Ok(ExitCode::SUCCESS)
}

fn run_all(
    file: &Path,
    workspace: Option<&Path>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let (format, rows) = match list_export(file) {
        Ok(res) => res,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let ws = match resolve_workspace_string(workspace) {
        Ok(w) => w,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let target_dir = sessions_dir();
    let total = rows.len();
    let mut carried_over = 0usize;
    let mut already_there = 0usize;
    let mut skipped = Vec::new();
    let mut session_ids = Vec::new();

    if !json {
        out_line(&format!(
            "Detected {} export ({}).",
            format.as_str(),
            plural(total, "conversation", "conversations")
        ))?;
    }

    let opts = CarryOverOptions {
        workspace: ws,
        model: String::new(),
    };

    for (idx, conv) in rows.iter().enumerate() {
        let step = idx + 1;
        let expected_id = carry_over_id(format.as_str(), &conv.id);
        let expected_path = target_dir.join(format!("{expected_id}.jsonl"));

        if expected_path.is_file() {
            already_there += 1;
            session_ids.push(expected_id.clone());
            if !json {
                out_line(&format!(
                    "[{step}/{total}] Already there: {} ({})",
                    conv.title, expected_id
                ))?;
            }
            continue;
        }

        if conv.message_count == 0 {
            let reason = "no messages".to_string();
            if !json {
                out_line(&format!(
                    "[{step}/{total}] Skipped: {} ({reason})",
                    conv.title
                ))?;
            }
            skipped.push(ImportSkippedItem {
                id: conv.id.clone(),
                title: conv.title.clone(),
                reason,
            });
            continue;
        }

        let source = match format {
            ExportFormat::ChatGpt => CarryOverSource::ChatGptExport {
                path: file,
                conversation_id: &conv.id,
            },
            ExportFormat::Claude => CarryOverSource::ClaudeExport {
                path: file,
                conversation_id: &conv.id,
            },
        };

        match carry_over(source, &target_dir, &opts) {
            Ok(carried) => {
                carried_over += 1;
                if !json {
                    out_line(&format!(
                        "[{step}/{total}] Carried over: {} ({})",
                        carried.source_title, carried.id
                    ))?;
                }
                session_ids.push(carried.id);
            }
            Err(err) => {
                let reason = err.to_string();
                if !json {
                    out_line(&format!(
                        "[{step}/{total}] Skipped: {} ({reason})",
                        conv.title
                    ))?;
                }
                skipped.push(ImportSkippedItem {
                    id: conv.id.clone(),
                    title: conv.title.clone(),
                    reason,
                });
            }
        }
    }

    if json {
        return print_json(&ImportAllOutput {
            file: file.to_string_lossy().into_owned(),
            format: format.as_str().to_string(),
            total,
            carried_over,
            already_there,
            skipped_count: skipped.len(),
            skipped,
            session_ids,
        });
    }

    out_line(&format!(
        "{} {carried_over} carried over, {already_there} already there, {} skipped.",
        style.green("Summary:"),
        skipped.len()
    ))?;
    for item in &skipped {
        out_line(&format!("  skipped {}: {}", item.title, item.reason))?;
    }

    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::time::{SystemTime, UNIX_EPOCH};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "eva-cli-import-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_chatgpt_and_claude_from_json_and_zip() {
        let dir = temp_dir("detect");

        let chatgpt_json = dir.join("chatgpt.json");
        fs::write(
            &chatgpt_json,
            r#"[{"id":"cg-1","title":"Rust help","create_time":1700000000,"mapping":{}}]"#,
        )
        .unwrap();
        assert_eq!(
            detect_export_format(&chatgpt_json).unwrap(),
            ExportFormat::ChatGpt
        );

        let claude_json = dir.join("claude.json");
        fs::write(
            &claude_json,
            r#"[{"uuid":"cl-1","name":"SQL tuning","created_at":"2026-01-01T00:00:00Z","chat_messages":[]}]"#,
        )
        .unwrap();
        assert_eq!(
            detect_export_format(&claude_json).unwrap(),
            ExportFormat::Claude
        );

        let zip_path = dir.join("claude-export.zip");
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            zip.start_file("conversations.json", opts).unwrap();
            zip.write_all(
                br#"[{"uuid":"cl-zip","name":"Zip chat","chat_messages":[]}]"#,
            )
            .unwrap();
            zip.finish().unwrap();
        }
        assert_eq!(
            detect_export_format(&zip_path).unwrap(),
            ExportFormat::Claude
        );

        let empty_json = dir.join("empty.json");
        fs::write(&empty_json, "[]").unwrap();
        assert!(detect_export_format(&empty_json).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_matches_all_words_case_insensitively() {
        assert!(matches_search("Debugging Rust Lifetimes", "rust debug"));
        assert!(!matches_search("Debugging Rust Lifetimes", "python"));
    }
}

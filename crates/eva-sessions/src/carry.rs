use std::path::{Path, PathBuf};

use eva_harness::{Message, Session};
use serde::{Deserialize, Serialize};

use crate::exports::{load_chatgpt_export, load_claude_export, ExportFormat};
use crate::io::sha256_hex;
use crate::paths::{clean, TITLE_CAP};
use crate::turns::read_session_turns;
use crate::types::{SessionError, SessionSummary, Turn, TurnSpeaker};

/// Source session to carry over into a new Eva harness session file.
#[derive(Debug, Clone, Copy)]
pub enum CarryOverSource<'a> {
    /// An earlier session from one of the local coding tools (`OMP`, `Pi`, `Claude Code`, `Codex`, `opencode`).
    Tool {
        summary: &'a SessionSummary,
        allowed_root: &'a Path,
    },
    /// A single conversation inside a ChatGPT export (`.zip` or `conversations.json`).
    ChatGptExport {
        path: &'a Path,
        conversation_id: &'a str,
    },
    /// A single conversation inside a Claude export (`.zip` or `conversations.json`).
    ClaudeExport {
        path: &'a Path,
        conversation_id: &'a str,
    },
}

/// Metadata recorded in the new Eva session header when carrying a session over.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarryOverOptions {
    pub workspace: String,
    pub model: String,
}

/// Result of carrying a session over into an Eva harness session file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CarriedSession {
    pub id: String,
    pub path: PathBuf,
    pub source_tool: String,
    pub source_id: String,
    pub source_title: String,
    pub message_count: usize,
}

/// Derives a deterministic Eva session identifier (`carry-<32-hex>`) from the source tool and
/// original session identifier so carrying the same session over twice is idempotent.
pub fn carry_over_id(tool: &str, original_id: &str) -> String {
    let mut input = Vec::with_capacity(tool.len() + 1 + original_id.len());
    input.extend_from_slice(tool.as_bytes());
    input.push(0);
    input.extend_from_slice(original_id.as_bytes());
    let hex = sha256_hex(&input);
    format!("carry-{}", &hex[..32])
}

fn provenance_note(tool: &str, original_id: &str, title: &str) -> String {
    let tool = clean(tool, 80);
    let original_id = clean(original_id, 160);
    let title = clean(title, TITLE_CAP);
    if title.is_empty() {
        format!("Carried over from {tool} (id: {original_id}).")
    } else {
        format!("Carried over from {tool} (id: {original_id}, title: {title}).")
    }
}

fn resolve_source(
    source: CarryOverSource<'_>,
) -> Result<(String, String, String, Vec<Turn>), SessionError> {
    match source {
        CarryOverSource::Tool {
            summary,
            allowed_root,
        } => {
            let turns = read_session_turns(summary, allowed_root)?;
            let original_id = if !summary.session.is_empty() {
                summary.session.clone()
            } else {
                summary.id.clone()
            };
            let title = clean(&summary.title, TITLE_CAP);
            Ok((summary.harness.clone(), original_id, title, turns))
        }
        CarryOverSource::ChatGptExport {
            path,
            conversation_id,
        } => {
            let loaded = load_chatgpt_export(path, conversation_id)?;
            Ok((
                ExportFormat::ChatGpt.as_str().to_string(),
                loaded.summary.id,
                loaded.summary.title,
                loaded.turns,
            ))
        }
        CarryOverSource::ClaudeExport {
            path,
            conversation_id,
        } => {
            let loaded = load_claude_export(path, conversation_id)?;
            Ok((
                ExportFormat::Claude.as_str().to_string(),
                loaded.summary.id,
                loaded.summary.title,
                loaded.turns,
            ))
        }
    }
}

/// Carries an earlier session from a local tool or chat export over into a new Eva harness session
/// file inside `target_dir`.
///
/// The original file is never modified. Calling this function twice for the same source session
/// and `target_dir` returns the existing session without duplicating or rewriting it.
pub fn carry_over(
    source: CarryOverSource<'_>,
    target_dir: &Path,
    options: &CarryOverOptions,
) -> Result<CarriedSession, SessionError> {
    let (source_tool, source_id, source_title, turns) = resolve_source(source)?;
    let id = carry_over_id(&source_tool, &source_id);
    let expected_path = target_dir.join(format!("{id}.jsonl"));

    if expected_path.is_file() {
        let existing = Session::load(target_dir, &id)
            .map_err(|e| SessionError::Io(format!("could not load carried session: {e}")))?;
        return Ok(CarriedSession {
            id,
            path: existing.path().to_path_buf(),
            source_tool,
            source_id,
            source_title,
            message_count: existing.messages().len(),
        });
    }

    let mut session = match Session::create_with_metadata(
        target_dir,
        &id,
        &options.workspace,
        &options.model,
    ) {
        Ok(s) => s,
        Err(err) if expected_path.is_file() => {
            let existing = Session::load(target_dir, &id).map_err(|load_err| {
                SessionError::Io(format!(
                    "could not create ({err}) or load existing carried session: {load_err}"
                ))
            })?;
            return Ok(CarriedSession {
                id,
                path: existing.path().to_path_buf(),
                source_tool,
                source_id,
                source_title,
                message_count: existing.messages().len(),
            });
        }
        Err(err) => {
            return Err(SessionError::Io(format!(
                "could not create carried session: {err}"
            )));
        }
    };

    let note = provenance_note(&source_tool, &source_id, &source_title);
    session
        .append_message(Message::system(note))
        .map_err(|e| SessionError::Io(format!("could not write provenance record: {e}")))?;

    for turn in turns {
        let trimmed = turn.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let message = match turn.speaker {
            TurnSpeaker::User => Message::user(trimmed),
            TurnSpeaker::Assistant => Message::assistant(trimmed, None, Vec::new()),
            // Old tool system prompts and raw tool output records are not carried over.
            TurnSpeaker::System | TurnSpeaker::Tool => continue,
        };
        session
            .append_message(message)
            .map_err(|e| SessionError::Io(format!("could not write carried turn: {e}")))?;
    }

    Ok(CarriedSession {
        id,
        path: session.path().to_path_buf(),
        source_tool,
        source_id,
        source_title,
        message_count: session.messages().len(),
    })
}

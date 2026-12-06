//! History from other agent tools on this computer (`eva history`, `show`, `resume`, `carry`).

use std::env;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use eva_sessions::{
    carry_over, carry_over_id, CarryOverOptions, CarryOverSource, OsEnv, SessionSummary, Turn,
    TurnSpeaker,
};
use serde::Serialize;

use crate::harness_cmd::sessions_dir;
use crate::{emit_error, out_line, plural, print_json, Style};

#[derive(Subcommand)]
pub(crate) enum HistoryAction {
    /// List earlier sessions from other agent tools.
    List {
        /// Project folder to list sessions for (defaults to the current folder).
        folder: Option<PathBuf>,

        /// Filter by agent tool name (for example: OMP, Pi, "Claude Code", Codex, opencode).
        #[arg(long)]
        harness: Option<String>,

        /// Maximum number of sessions to show.
        #[arg(long)]
        limit: Option<usize>,
    },

    /// Print one earlier session as plain turns.
    Show {
        /// Session identifier (full ID or unique prefix from `eva history`).
        identifier: String,

        /// Project folder that owns the session (defaults to the current folder).
        #[arg(long)]
        folder: Option<PathBuf>,
    },

    /// Print the command that resumes an earlier session in its own tool, without running it.
    Resume {
        /// Session identifier (full ID or unique prefix from `eva history`).
        identifier: String,

        /// Project folder that owns the session (defaults to the current folder).
        #[arg(long)]
        folder: Option<PathBuf>,
    },

    /// Carry an earlier session from another tool over into an Eva session.
    Carry {
        /// Session identifier (full ID or unique prefix from `eva history`).
        identifier: String,

        /// Project folder that owns the session (defaults to the current folder).
        #[arg(long)]
        folder: Option<PathBuf>,
    },
}

#[derive(Serialize)]
struct HistoryListOutput {
    folder: String,
    sessions: Vec<SessionSummary>,
}

#[derive(Serialize)]
struct HistoryShowOutput {
    session: SessionSummary,
    turns: Vec<Turn>,
}

#[derive(Serialize)]
struct HistoryResumeOutput {
    id: String,
    harness: String,
    title: String,
    command: String,
}

#[derive(Serialize)]
struct HistoryCarryOutput {
    id: String,
    source_id: String,
    source_tool: String,
    title: String,
    messages: usize,
    already_existed: bool,
    continue_command: String,
}

pub(crate) fn run_history(
    folder: Option<&Path>,
    harness: Option<&str>,
    limit: Option<usize>,
    action: Option<HistoryAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    match action {
        None => run_list(folder, harness, limit, json, style),
        Some(HistoryAction::List {
            folder: sub_folder,
            harness: sub_harness,
            limit: sub_limit,
        }) => run_list(
            sub_folder.as_deref().or(folder),
            sub_harness.as_deref().or(harness),
            sub_limit.or(limit),
            json,
            style,
        ),
        Some(HistoryAction::Show {
            identifier,
            folder: sub_folder,
        }) => run_show(&identifier, sub_folder.as_deref().or(folder), json, style),
        Some(HistoryAction::Resume {
            identifier,
            folder: sub_folder,
        }) => run_resume(&identifier, sub_folder.as_deref().or(folder), json),
        Some(HistoryAction::Carry {
            identifier,
            folder: sub_folder,
        }) => run_carry(&identifier, sub_folder.as_deref().or(folder), json, style),
    }
}

fn resolve_folder(folder: Option<&Path>) -> Result<PathBuf, String> {
    match folder {
        Some(p) => Ok(p.to_path_buf()),
        None => env::current_dir().map_err(|err| format!("Could not read current folder: {err}")),
    }
}

fn short_id(id: &str) -> &str {
    &id[..id.len().min(12)]
}

fn run_list(
    folder: Option<&Path>,
    harness: Option<&str>,
    limit: Option<usize>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let dir = match resolve_folder(folder) {
        Ok(d) => d,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let folder_str = dir.to_string_lossy().into_owned();
    let sessions = eva_sessions::recent(&folder_str, harness, limit);

    if json {
        return print_json(&HistoryListOutput {
            folder: folder_str,
            sessions,
        });
    }

    if sessions.is_empty() {
        out_line(&format!(
            "No earlier sessions found for {}.",
            dir.display()
        ))?;
        return Ok(ExitCode::SUCCESS);
    }

    let tool_w = sessions
        .iter()
        .map(|s| s.harness.len())
        .max()
        .unwrap_or(0);
    for row in &sessions {
        let when = if !row.date.is_empty() {
            row.date.as_str()
        } else {
            row.updated.as_str()
        };
        out_line(&format!(
            "{}  {:<tool_w$}  {:<20}  {}",
            style.dim(short_id(&row.id)),
            row.harness,
            when,
            row.title
        ))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn resolve_session(folder: &Path, identifier: &str) -> Result<SessionSummary, String> {
    let folder_str = folder.to_string_lossy();
    let needle = identifier.trim();
    if needle.is_empty() {
        return Err("Provide a session identifier from `eva history`.".to_string());
    }
    if let Some(exact) = eva_sessions::find(&folder_str, needle) {
        return Ok(exact);
    }
    let all = eva_sessions::recent(&folder_str, None, None);
    let matches: Vec<SessionSummary> = all
        .into_iter()
        .filter(|row| row.id.starts_with(needle) || (!row.session.is_empty() && row.session == needle))
        .collect();
    match matches.len() {
        0 => Err(format!(
            "No earlier session matching '{needle}' in {}. Run `eva history` to list sessions.",
            folder.display()
        )),
        1 => Ok(matches.into_iter().next().unwrap()),
        _ => Err(format!(
            "More than one session starts with '{needle}'. Use a longer identifier."
        )),
    }
}

fn allowed_root_for(summary: &SessionSummary) -> Result<PathBuf, String> {
    let locs = eva_sessions::stores(&OsEnv, &summary.harness);
    locs.into_iter()
        .find(|loc| loc.home.to_string_lossy() == summary.home)
        .map(|loc| loc.root)
        .ok_or_else(|| {
            format!(
                "Could not find the history folder for {} session {}.",
                summary.harness,
                short_id(&summary.id)
            )
        })
}

fn speaker_label(speaker: TurnSpeaker) -> &'static str {
    match speaker {
        TurnSpeaker::User => "User",
        TurnSpeaker::Assistant => "Assistant",
        TurnSpeaker::System => "System",
        TurnSpeaker::Tool => "Tool",
    }
}

fn run_show(
    identifier: &str,
    folder: Option<&Path>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let dir = match resolve_folder(folder) {
        Ok(d) => d,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let summary = match resolve_session(&dir, identifier) {
        Ok(s) => s,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let allowed_root = match allowed_root_for(&summary) {
        Ok(r) => r,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let turns = match eva_sessions::read_session_turns(&summary, &allowed_root) {
        Ok(t) => t,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&HistoryShowOutput {
            session: summary,
            turns,
        });
    }

    let when = if !summary.date.is_empty() {
        summary.date.as_str()
    } else {
        summary.updated.as_str()
    };
    out_line(&format!("{} — {} ({})", summary.harness, summary.title, when))?;
    if turns.is_empty() {
        out_line("No text turns recorded in this session.")?;
        return Ok(ExitCode::SUCCESS);
    }

    for turn in &turns {
        out_line("")?;
        let header = if turn.timestamp.is_empty() {
            format!("{}:", speaker_label(turn.speaker))
        } else {
            format!("{} ({}):", speaker_label(turn.speaker), turn.timestamp)
        };
        let painted = match turn.speaker {
            TurnSpeaker::User => style.green(&header),
            TurnSpeaker::Assistant => header,
            TurnSpeaker::System | TurnSpeaker::Tool => style.dim(&header),
        };
        out_line(&painted)?;
        out_line(&turn.text)?;
    }

    Ok(ExitCode::SUCCESS)
}

fn run_resume(identifier: &str, folder: Option<&Path>, json: bool) -> io::Result<ExitCode> {
    let dir = match resolve_folder(folder) {
        Ok(d) => d,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let summary = match resolve_session(&dir, identifier) {
        Ok(s) => s,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let command = match eva_sessions::typed(&summary.harness, &summary, cfg!(windows)) {
        Ok(cmd) if !cmd.is_empty() => cmd,
        Ok(_) => {
            return emit_error(
                "Could not format a safe resume command for this session on this shell.",
                json,
                1,
            );
        }
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&HistoryResumeOutput {
            id: summary.id,
            harness: summary.harness,
            title: summary.title,
            command,
        });
    }

    out_line(&command)?;
    Ok(ExitCode::SUCCESS)
}

fn run_carry(
    identifier: &str,
    folder: Option<&Path>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let dir = match resolve_folder(folder) {
        Ok(d) => d,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let summary = match resolve_session(&dir, identifier) {
        Ok(s) => s,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let allowed_root = match allowed_root_for(&summary) {
        Ok(r) => r,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let original_id = if !summary.session.is_empty() {
        summary.session.as_str()
    } else {
        summary.id.as_str()
    };
    let target_dir = sessions_dir();
    let expected_id = carry_over_id(&summary.harness, original_id);
    let already_existed = target_dir.join(format!("{expected_id}.jsonl")).is_file();

    let opts = CarryOverOptions {
        workspace: dir.to_string_lossy().into_owned(),
        model: String::new(),
    };
    let carried = match carry_over(
        CarryOverSource::Tool {
            summary: &summary,
            allowed_root: &allowed_root,
        },
        &target_dir,
        &opts,
    ) {
        Ok(c) => c,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    let continue_command = format!("eva chat --session {}", carried.id);

    if json {
        return print_json(&HistoryCarryOutput {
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

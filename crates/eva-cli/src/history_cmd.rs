//! History from other agent tools on this computer (`eva history`, `show`, `resume`, `carry`).

use std::env;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Subcommand};
use eva_sessions::{
    carry_over, carry_over_id, clean, same_folder, still_open, CarryOverOptions, CarryOverSource, Find,
    Found, OsEnv, SessionSummary, Turn, TurnSpeaker, SCAN,
};
use serde::Serialize;

use crate::harness_cmd::sessions_dir;
use crate::{emit_error, out_line, plural, print_json, Style};

/// Which sessions to list.
#[derive(Args, Default)]
struct Which {
    /// Project folder to list sessions for (defaults to the current folder).
    folder: Option<PathBuf>,

    /// Show the sessions of every folder on this computer.
    #[arg(long, conflicts_with = "folder")]
    all: bool,

    /// Only sessions with these words in the title, the folder or the first message.
    #[arg(long, value_name = "TEXT")]
    words: Option<String>,

    /// Go on after an earlier page, with the ID that it ended with.
    #[arg(long, value_name = "ID")]
    before: Option<String>,

    /// Only sessions of this agent tool (for example: OMP, Pi, "Claude Code", Codex, opencode, Hermes).
    #[arg(long)]
    harness: Option<String>,

    /// Maximum number of sessions to show (with --all: 50 unless you say otherwise).
    #[arg(long)]
    limit: Option<usize>,
}

#[derive(Args)]
pub(crate) struct HistoryArgs {
    #[command(flatten)]
    which: Which,

    #[command(subcommand)]
    action: Option<HistoryAction>,
}

#[derive(Subcommand)]
enum HistoryAction {
    /// List earlier sessions from other agent tools.
    List {
        #[command(flatten)]
        which: Which,
    },

    /// Print one earlier session as plain turns.
    Show {
        /// Session identifier (full ID or unique prefix from `eva history`).
        identifier: String,

        /// Only look among the sessions of this folder.
        #[arg(long)]
        folder: Option<PathBuf>,
    },

    /// Print the command that resumes an earlier session in its own tool, without running it.
    Resume {
        /// Session identifier (full ID or unique prefix from `eva history`).
        identifier: String,

        /// Only look among the sessions of this folder.
        #[arg(long)]
        folder: Option<PathBuf>,
    },

    /// Carry an earlier session from another tool over into an Eva session.
    Carry {
        /// Session identifier (full ID or unique prefix from `eva history`).
        identifier: String,

        /// Only look among the sessions of this folder.
        #[arg(long)]
        folder: Option<PathBuf>,
    },
}

#[derive(Serialize)]
struct HistoryListOutput {
    folder: String,
    sessions: Vec<HistoryRow>,
    /// For --before, when there are more.
    next: Option<String>,
}

#[derive(Serialize)]
struct HistoryRow {
    #[serde(flatten)]
    session: SessionSummary,
    folder: String,
    running: bool,
}

impl From<Found> for HistoryRow {
    fn from(Found { session, folder, running }: Found) -> Self {
        Self { session, folder, running }
    }
}

#[derive(Serialize)]
struct HistoryShowOutput {
    session: HistoryRow,
    turns: Vec<Turn>,
}

#[derive(Serialize)]
struct HistoryResumeOutput {
    id: String,
    harness: String,
    title: String,
    folder: String,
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

pub(crate) fn run_history(args: HistoryArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let HistoryArgs { which: outer, action } = args;
    let within = |folder: Option<PathBuf>| folder.or_else(|| outer.folder.clone());
    match action {
        None => run_list(outer, json, style),
        Some(HistoryAction::List { which }) => {
            let folder = if which.all { None } else { which.folder.or(outer.folder) };
            let which = Which {
                all: which.all || outer.all && folder.is_none(),
                folder,
                words: which.words.or(outer.words),
                before: which.before.or(outer.before),
                harness: which.harness.or(outer.harness),
                limit: which.limit.or(outer.limit),
            };
            run_list(which, json, style)
        }
        Some(HistoryAction::Show { identifier, folder }) => {
            run_show(&identifier, within(folder).as_deref(), json, style)
        }
        Some(HistoryAction::Resume { identifier, folder }) => {
            run_resume(&identifier, within(folder).as_deref(), json)
        }
        Some(HistoryAction::Carry { identifier, folder }) => {
            run_carry(&identifier, within(folder).as_deref(), json, style)
        }
    }
}

fn short_id(id: &str) -> &str {
    &id[..id.len().min(12)]
}

fn run_list(which: Which, json: bool, style: &Style) -> io::Result<ExitCode> {
    let Which { folder, all, words, before, harness, limit } = which;
    let folder = match folder.map_or_else(env::current_dir, Ok) {
        Ok(folder) => (!all).then(|| folder.to_string_lossy().into_owned()),
        Err(err) => return emit_error(&format!("Could not read current folder: {err}"), json, 1),
    };
    let searched = words.is_some();
    let limit = limit.unwrap_or(if all { 50 } else { usize::MAX });
    let find = Find { folder: folder.clone(), project: None, words, harness, before, limit };
    let page = eva_sessions::list(&OsEnv, &find);
    let folder = folder.unwrap_or_default();

    if json {
        let sessions = page.sessions.into_iter().map(HistoryRow::from).collect();
        return print_json(&HistoryListOutput { folder, sessions, next: page.next });
    }
    if page.sessions.is_empty() {
        out_line(&if searched {
            format!("No session fits. Eva looked at the newest {SCAN} of each program.")
        } else if find.before.is_some() {
            "No earlier sessions after that one.".to_owned()
        } else if all {
            "No earlier sessions found on this computer.".to_owned()
        } else {
            format!("No earlier sessions found for {folder}.")
        })?;
        return Ok(ExitCode::SUCCESS);
    }

    let tool_w = page.sessions.iter().map(|found| found.session.harness.len()).max().unwrap_or(0);
    for Found { session, folder, running } in &page.sessions {
        // The newest first means the last one used, so that is the time to show.
        let when = chrono::DateTime::parse_from_rfc3339(&session.updated)
            .map_or_else(|_| session.date.clone(), |t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string());
        let mark = if *running { style.green("  Running") } else { String::new() };
        out_line(&format!(
            "{}  {:<tool_w$}  {when:<16}  {}{mark}",
            style.dim(short_id(&session.id)),
            session.harness,
            session.title
        ))?;
        if all && !folder.is_empty() {
            out_line(&format!("{:14}{}", "", style.dim(&clean(folder, 200))))?;
        }
    }
    if let Some(next) = page.next {
        out_line("")?;
        out_line(&format!("Show earlier ones: the same command with --before {next}"))?;
    }
    Ok(ExitCode::SUCCESS)
}

/// The session with this ID, in the folder that was asked for or in any.
fn resolve_session(folder: Option<&Path>, identifier: &str) -> Result<Found, String> {
    let needle = identifier.trim();
    if needle.is_empty() {
        return Err("Provide a session identifier from `eva history`.".to_string());
    }
    let mut found = eva_sessions::named(&OsEnv, needle);
    let mut place = String::new();
    if let Some(folder) = folder {
        let folder_text = folder.to_string_lossy();
        found.retain(|found| found.folder == folder_text || same_folder(&found.folder, &folder_text));
        place = format!(" in {}", folder.display());
    }
    match found.len() {
        0 => Err(format!(
            "No earlier session matching '{needle}'{place}. Run `eva history --all` to list them."
        )),
        1 => Ok(found.remove(0)),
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
    let found = match resolve_session(folder, identifier) {
        Ok(found) => found,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let turns = match eva_sessions::read(&OsEnv, &found.session.id, None, usize::MAX) {
        Ok(part) => part.turns,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&HistoryShowOutput {
            session: found.into(),
            turns,
        });
    }

    let summary = found.session;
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
    let Found { session: summary, folder, running } = match resolve_session(folder, identifier) {
        Ok(found) => found,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    if running {
        let carry = format!("eva history carry {}", short_id(&summary.id));
        return emit_error(&format!("{} For that: {carry}", still_open(&summary.harness)), json, 1);
    }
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
            folder,
            command,
        });
    }

    let here = env::current_dir().is_ok_and(|here| same_folder(&folder, &here.to_string_lossy()));
    if !here && !folder.is_empty() {
        // Not part of the command, so that a script can take the output as it is.
        eprintln!("Run this in {}", clean(&folder, 200));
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
    let Found { session: summary, folder, running } = match resolve_session(folder, identifier) {
        Ok(found) => found,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let workspace = if Path::new(&folder).is_dir() {
        folder
    } else {
        env::current_dir().unwrap_or_default().to_string_lossy().into_owned()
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
        workspace,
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
    if running {
        let tool = &summary.harness;
        out_line(&format!("{tool} still has it open. What is said there from now on does not come along."))?;
    }
    out_line(&format!("Continue with: {continue_command}"))?;
    Ok(ExitCode::SUCCESS)
}

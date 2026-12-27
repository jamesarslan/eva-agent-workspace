//! Manage custom scheduled routines on Eva's daemon (`eva routines ...`).

use std::fs;
use std::io::{self, BufRead, IsTerminal};
use std::path::Path;
use std::process::ExitCode;
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, Local};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::daemon_client::{DaemonClient, DaemonError};
use crate::settings_cmd;
use crate::{confirm_yes_no, emit_error, out_line, print_json, Style};

const OLDER_DAEMON_MESSAGE: &str = "Routines need a newer Eva daemon.";
const OLDER_AFTER_RUN_MESSAGE: &str = "This kind of routine needs a newer Eva daemon.";
const DEFAULT_RUNS_LIMIT: usize = 20;
const RUN_POLL_INTERVAL: Duration = Duration::from_millis(100);
const RUN_WAIT_TIMEOUT_SECS: u64 = 300;
const RUN_WAIT_MARGIN_SECS: u64 = 5;
const MAX_ROUTINE_NAME_CHARS: usize = 32;
const REFUSED_STEPS_HEADING: &str = "Not done because nobody was there to approve:";
const UNSURE_SCHEDULE_MESSAGE: &str = "I could not tell when to run this, so it will only run when you start it. Use --daily, --weekdays, --weekly, --monthly, --once or --every-hours to set a time.";

#[derive(Subcommand)]
pub(crate) enum RoutinesAction {
    /// List saved custom routines.
    List,

    /// Create a routine from a plain-English sentence.
    Add {
        /// Plain-English description of what the routine should do and when.
        sentence: String,

        /// Create the routine without asking for confirmation.
        #[arg(long)]
        yes: bool,

        /// Override the drafted routine name.
        #[arg(long)]
        name: Option<String>,

        /// Override the drafted agent id.
        #[arg(long)]
        agent: Option<String>,

        /// The only model that answers, by the ID or name of `eva models menu`.
        #[arg(long)]
        model: Option<String>,

        /// Run every day at TIME (for example 08:00, 6:15 pm, or 09:00,12:00,15:00).
        #[arg(long, value_name = "TIME")]
        daily: Option<String>,

        /// Run on weekdays at TIME (for example 08:00, 7:30, or 6:15 pm).
        #[arg(long, value_name = "TIME")]
        weekdays: Option<String>,

        /// Run on chosen days, for example "mon,thu 09:00" or "fri every 2 weeks 09:00".
        #[arg(long, value_name = "DAYS TIME")]
        weekly: Option<String>,

        /// Run on days of the month, for example "first mon 09:00", "1,15 09:00" or "last day 18:00".
        #[arg(long, value_name = "DAYS TIME")]
        monthly: Option<String>,

        /// Run one time, for example "2026-12-24 15:00".
        #[arg(long, value_name = "DATE TIME")]
        once: Option<String>,

        /// Run every N hours (1 to 168).
        #[arg(long, value_name = "N")]
        every_hours: Option<u32>,

        /// Only run when started by hand.
        #[arg(long)]
        manual: bool,

        /// Run after a Workbench run finishes (any, failed, or done).
        #[arg(long, value_name = "WHEN")]
        after_run: Option<String>,

        /// Allow a saved plugin account (may be repeated; replaces drafted plugins).
        #[arg(long = "plugin", value_name = "ACCOUNT")]
        plugins: Vec<String>,

        /// Let it open and read a website in the agent's browser (may be repeated).
        #[arg(long = "site", value_name = "HOST")]
        sites: Vec<String>,
    },

    /// Show full details for one routine.
    Show {
        /// Routine id or name.
        target: String,
    },

    /// Change one or more settings on an existing routine.
    Edit {
        /// Routine id or name.
        target: String,

        /// New routine name.
        #[arg(long)]
        name: Option<String>,

        /// New prompt text.
        #[arg(long)]
        prompt: Option<String>,

        /// New agent id.
        #[arg(long)]
        agent: Option<String>,

        /// The only model that answers, by the ID or name of `eva models menu`, or `default`.
        #[arg(long)]
        model: Option<String>,

        /// Run every day at TIME (for example 08:00, 6:15 pm, or 09:00,12:00,15:00).
        #[arg(long, value_name = "TIME")]
        daily: Option<String>,

        /// Run on weekdays at TIME (for example 08:00, 7:30, or 6:15 pm).
        #[arg(long, value_name = "TIME")]
        weekdays: Option<String>,

        /// Run on chosen days, for example "mon,thu 09:00" or "fri every 2 weeks 09:00".
        #[arg(long, value_name = "DAYS TIME")]
        weekly: Option<String>,

        /// Run on days of the month, for example "first mon 09:00", "1,15 09:00" or "last day 18:00".
        #[arg(long, value_name = "DAYS TIME")]
        monthly: Option<String>,

        /// Run one time, for example "2026-12-24 15:00".
        #[arg(long, value_name = "DATE TIME")]
        once: Option<String>,

        /// Run every N hours (1 to 168).
        #[arg(long, value_name = "N")]
        every_hours: Option<u32>,

        /// Only run when started by hand.
        #[arg(long)]
        manual: bool,

        /// Run after a Workbench run finishes (any, failed, or done).
        #[arg(long, value_name = "WHEN")]
        after_run: Option<String>,

        /// Allow a saved plugin account (may be repeated; replaces existing plugins).
        #[arg(long = "plugin", value_name = "ACCOUNT", conflicts_with = "no_plugins")]
        plugins: Vec<String>,

        /// Remove all allowed plugin accounts from the routine.
        #[arg(long, conflicts_with = "plugins")]
        no_plugins: bool,

        /// Let it read a website in the browser it uses (may be repeated; replaces existing sites).
        #[arg(long = "site", value_name = "HOST", conflicts_with = "no_sites")]
        sites: Vec<String>,

        /// Stop the routine from opening websites.
        #[arg(long)]
        no_sites: bool,
    },

    /// Start a routine now and wait for the answer (unless --no-wait is given).
    Run {
        /// Routine id or name.
        target: String,

        /// Return immediately after starting the run.
        #[arg(long)]
        no_wait: bool,

        /// Maximum seconds to wait for the run to finish before returning.
        #[arg(long, value_name = "N", conflicts_with = "no_wait")]
        wait_secs: Option<u64>,
    },

    /// Stop a currently running routine.
    Stop {
        /// Routine id or name.
        target: String,
    },

    /// List recent runs of a routine, newest first.
    Runs {
        /// Routine id or name.
        target: String,

        /// Maximum number of runs to show.
        #[arg(long, default_value_t = DEFAULT_RUNS_LIMIT)]
        limit: usize,
    },

    /// Enable a routine so its schedule is active.
    Enable {
        /// Routine id or name.
        target: String,
    },

    /// Disable a routine without removing it.
    Disable {
        /// Routine id or name.
        target: String,
    },

    /// Remove a routine permanently.
    Remove {
        /// Routine id or name.
        target: String,

        /// Remove without asking for confirmation.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RoutineSchedule {
    pub(crate) kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) hours: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) when: Option<String>,
    /// Days for `weekly` (`mon,thu`) and `monthly` (`first mon`), or the date for `once` (`2026-12-24`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) on: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RunTrigger {
    pub(crate) kind: String,
    pub(crate) run_id: String,
    pub(crate) outcome: String,
    /// The routine before it, or what was new at a page or in a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
}

/// The routine that one starts after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct After {
    pub(crate) name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ToolUsed {
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) summary: String,
    #[serde(default)]
    pub(crate) failed: bool,
    #[serde(default)]
    pub(crate) duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RoutineRun {
    pub(crate) id: String,
    pub(crate) routine_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) scheduled_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) trigger: Option<RunTrigger>,
    pub(crate) started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) finished_at: Option<String>,
    pub(crate) outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thread_id: Option<String>,
    #[serde(default)]
    pub(crate) tools_used: Vec<ToolUsed>,
    #[serde(default)]
    pub(crate) refused: Vec<String>,
    /// Whether its answer went to the phone chat, in Eva's words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) phone: String,
}

/// A schedule in Eva's own words, with the next three times it would start.
#[derive(Debug, Deserialize)]
pub(crate) struct When {
    schedule: RoutineSchedule,
    #[serde(default)]
    pub(crate) words: Option<String>,
    #[serde(default)]
    pub(crate) next: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RoutineCapabilities {
    pub(crate) note: String,
    #[serde(default)]
    pub(crate) warning: bool,
    #[serde(default)]
    pub(crate) has_folder: bool,
    #[serde(default)]
    pub(crate) can_run_commands: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Routine {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) prompt: String,
    #[serde(default = "default_agent")]
    pub(crate) agent: String,
    pub(crate) schedule: RoutineSchedule,
    /// Eva's own words for a schedule with a time. An older Eva leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) words: Option<String>,
    #[serde(default = "default_enabled")]
    pub(crate) enabled: bool,
    #[serde(default)]
    pub(crate) plugins: Vec<String>,
    #[serde(default)]
    pub(crate) sites: Vec<String>,
    /// The one model that answers, as `lane:<id>[:<level>]`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) model: String,
    /// `own`, `my_chrome` or `ended`. An older Eva leaves it out.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) browser: String,
    /// The whole answer also goes to the phone chat. Only the person turns this on, in Eva.
    #[serde(default)]
    pub(crate) send_result: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) created_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) updated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) next_run_at: Option<String>,
    /// What it waits for before it runs on its schedule, in words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) waits: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) after: Option<After>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) last_run: Option<RoutineRun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) capabilities: Option<RoutineCapabilities>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct DraftRoutine {
    name: String,
    prompt: String,
    #[serde(default = "default_agent")]
    agent: String,
    schedule: RoutineSchedule,
    #[serde(default = "default_enabled")]
    enabled: bool,
    #[serde(default)]
    plugins: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct RoutinesListResponse {
    #[serde(default)]
    checked_at: Option<String>,
    #[serde(default)]
    timezone: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    routines: Vec<Routine>,
}

#[derive(Debug, Serialize)]
struct DraftRequest<'a> {
    text: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    plugins: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sites: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    schedule: Option<&'a RoutineSchedule>,
}

#[derive(Debug, Deserialize)]
struct DraftResponse {
    routine: DraftRoutine,
    #[serde(default)]
    understood: String,
    #[serde(default)]
    unsure: bool,
    /// The rule in the sentence that no schedule of Eva can keep.
    #[serde(default)]
    cannot: Option<String>,
    #[serde(default)]
    next: Vec<String>,
    #[serde(default)]
    capabilities: Option<RoutineCapabilities>,
}

#[derive(Debug, Serialize)]
struct UpsertRoutineRequest {
    name: String,
    prompt: String,
    agent: String,
    schedule: RoutineSchedule,
    enabled: bool,
    plugins: Vec<String>,
    /// Left out unless it changes, so Eva keeps the saved list.
    #[serde(skip_serializing_if = "Option::is_none")]
    sites: Option<Vec<String>>,
    /// Left out unless it changes. Empty stands for the agent's usual models.
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct StartRunResponse {
    run: RoutineRun,
}

#[derive(Debug, Serialize, Deserialize)]
struct RunsListResponse {
    #[serde(default)]
    runs: Vec<RoutineRun>,
}

#[derive(Debug, Serialize, Deserialize)]
struct OkResponse {
    #[serde(default)]
    ok: bool,
}

#[derive(Debug, Serialize)]
struct CancelledAddOutput {
    created: bool,
    routine: DraftRoutine,
    #[serde(skip_serializing_if = "Option::is_none")]
    capabilities: Option<RoutineCapabilities>,
}

#[derive(Debug, Serialize)]
struct RemoveOutput {
    ok: bool,
    removed: bool,
    id: String,
    name: String,
}

fn default_agent() -> String {
    "eva".to_string()
}

fn default_enabled() -> bool {
    true
}

pub(crate) fn run_routines(
    action: Option<RoutinesAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let client = match DaemonClient::connect_local() {
        Ok(c) => c,
        Err(err) => return emit_error(&err.user_message(), json, 1),
    };
    let stdin = io::stdin();
    let is_tty = stdin.is_terminal();
    let mut reader = stdin.lock();
    run_routines_with(
        &client,
        action.unwrap_or(RoutinesAction::List),
        is_tty,
        &mut reader,
        json,
        style,
    )
}

fn run_routines_with<R: BufRead>(
    client: &DaemonClient,
    action: RoutinesAction,
    is_tty: bool,
    reader: &mut R,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    match action {
        RoutinesAction::List => cmd_list(client, json, style),
        RoutinesAction::Add {
            sentence,
            yes,
            name,
            agent,
            model,
            daily,
            weekdays,
            weekly,
            monthly,
            once,
            every_hours,
            manual,
            after_run,
            plugins,
            sites,
        } => cmd_add(
            client,
            AddArgs {
                sentence,
                yes,
                name,
                agent,
                model,
                daily,
                weekdays,
                weekly,
                monthly,
                once,
                every_hours,
                manual,
                after_run,
                plugins,
                sites,
            },
            is_tty,
            reader,
            json,
            style,
        ),
        RoutinesAction::Show { target } => cmd_show(client, &target, json, style),
        RoutinesAction::Edit {
            target,
            name,
            prompt,
            agent,
            model,
            daily,
            weekdays,
            weekly,
            monthly,
            once,
            every_hours,
            manual,
            after_run,
            plugins,
            no_plugins,
            sites,
            no_sites,
        } => cmd_edit(
            client,
            EditArgs {
                target,
                name,
                prompt,
                agent,
                model,
                daily,
                weekdays,
                weekly,
                monthly,
                once,
                every_hours,
                manual,
                after_run,
                plugins,
                no_plugins,
                sites,
                no_sites,
            },
            json,
            style,
        ),
        RoutinesAction::Run {
            target,
            no_wait,
            wait_secs,
        } => cmd_run(client, &target, no_wait, wait_secs, json, style),
        RoutinesAction::Stop { target } => cmd_stop(client, &target, json, style),
        RoutinesAction::Runs { target, limit } => cmd_runs(client, &target, limit, json, style),
        RoutinesAction::Enable { target } => cmd_set_enabled(client, &target, true, json, style),
        RoutinesAction::Disable { target } => cmd_set_enabled(client, &target, false, json, style),
        RoutinesAction::Remove { target, yes } => {
            cmd_remove(client, &target, yes, is_tty, reader, json, style)
        }
    }
}

struct AddArgs {
    sentence: String,
    yes: bool,
    name: Option<String>,
    agent: Option<String>,
    model: Option<String>,
    daily: Option<String>,
    weekdays: Option<String>,
    weekly: Option<String>,
    monthly: Option<String>,
    once: Option<String>,
    every_hours: Option<u32>,
    manual: bool,
    after_run: Option<String>,
    plugins: Vec<String>,
    sites: Vec<String>,
}

struct EditArgs {
    target: String,
    name: Option<String>,
    prompt: Option<String>,
    agent: Option<String>,
    model: Option<String>,
    daily: Option<String>,
    weekdays: Option<String>,
    weekly: Option<String>,
    monthly: Option<String>,
    once: Option<String>,
    every_hours: Option<u32>,
    manual: bool,
    after_run: Option<String>,
    plugins: Vec<String>,
    no_plugins: bool,
    sites: Vec<String>,
    no_sites: bool,
}

fn emit_daemon_err(err: DaemonError, route_404_means_older: bool, json: bool) -> io::Result<ExitCode> {
    match err {
        DaemonError::NotFound { message: None } => emit_error(OLDER_DAEMON_MESSAGE, json, 1),
        DaemonError::NotFound { message: Some(_) } if route_404_means_older => {
            emit_error(OLDER_DAEMON_MESSAGE, json, 1)
        }
        other => emit_error(&other.user_message(), json, 1),
    }
}

fn cmd_list(client: &DaemonClient, json: bool, style: &Style) -> io::Result<ExitCode> {
    let resp: RoutinesListResponse = match client.get_json("/api/routines/custom") {
        Ok(r) => r,
        Err(err) => return emit_daemon_err(err, true, json),
    };

    if json {
        return print_json(&resp);
    }

    if resp.routines.is_empty() {
        out_line("No routines yet. Add one with `eva routines add \"<sentence>\"`.")?;
        return Ok(ExitCode::SUCCESS);
    }

    for line in format_routines_table(&resp.routines, style) {
        out_line(&line)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn truncate_name(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        return name.to_string();
    }
    let prefix: String = name.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{prefix}…")
}

fn pad_cell(text: &str, width: usize) -> String {
    let char_len = text.chars().count();
    if char_len >= width {
        text.to_string()
    } else {
        format!("{text}{}", " ".repeat(width - char_len))
    }
}

fn format_routines_table(routines: &[Routine], style: &Style) -> Vec<String> {
    format_routines_table_at(routines, style, Local::now())
}

fn format_routines_table_at(
    routines: &[Routine],
    style: &Style,
    now_local: DateTime<Local>,
) -> Vec<String> {
    struct Row {
        name: String,
        when: String,
        next: String,
        last_styled: String,
    }

    let rows: Vec<Row> = routines
        .iter()
        .map(|routine| {
            let name = truncate_name(&routine.name, MAX_ROUTINE_NAME_CHARS);
            let when = when_words(routine);
            let next = if !routine.enabled {
                "off".to_string()
            } else if !routine.waits.is_empty() {
                routine.waits.clone()
            } else {
                routine
                    .next_run_at
                    .as_deref()
                    .map(|raw| format_timestamp_local(raw, now_local, true))
                    .unwrap_or_else(|| "-".to_string())
            };
            let last_styled = match &routine.last_run {
                Some(run) => style_outcome(&run.outcome, style),
                None => style.dim("never"),
            };
            Row {
                name,
                when,
                next,
                last_styled,
            }
        })
        .collect();

    let name_w = rows
        .iter()
        .map(|r| r.name.chars().count())
        .fold("Name".chars().count(), usize::max);
    let when_w = rows
        .iter()
        .map(|r| r.when.chars().count())
        .fold("When".chars().count(), usize::max);
    let next_w = rows
        .iter()
        .map(|r| r.next.chars().count())
        .fold("Next".chars().count(), usize::max);

    let mut lines = Vec::with_capacity(rows.len() + 1);
    lines.push(format!(
        "{}  {}  {}  Last",
        pad_cell("Name", name_w),
        pad_cell("When", when_w),
        pad_cell("Next", next_w),
    ));
    for row in rows {
        lines.push(format!(
            "{}  {}  {}  {}",
            pad_cell(&row.name, name_w),
            pad_cell(&row.when, when_w),
            pad_cell(&row.next, next_w),
            row.last_styled,
        ));
    }
    lines
}

fn cmd_add<R: BufRead>(
    client: &DaemonClient,
    args: AddArgs,
    is_tty: bool,
    reader: &mut R,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let schedule_override = match build_schedule_override(
        args.daily.as_deref(),
        args.weekdays.as_deref(),
        args.every_hours,
        args.manual,
        args.after_run.as_deref(),
    )
    .and_then(|other| with_days(args.weekly.as_deref(), args.monthly.as_deref(), args.once.as_deref(), other)) {
        Ok(ov) => ov,
        Err(msg) => return emit_error(&msg, json, 2),
    };

    let model = match args.model.as_deref().map(|m| model_choice(client, m)).transpose() {
        Ok(model) => model,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let draft_resp: DraftResponse = match client.post_json(
        "/api/routines/custom/draft",
        &DraftRequest {
            text: &args.sentence,
            agent: args.agent.as_deref(),
            plugins: (!args.plugins.is_empty()).then_some(args.plugins.as_slice()),
            sites: (!args.sites.is_empty()).then_some(args.sites.as_slice()),
            schedule: schedule_override.as_ref(),
        },
    ) {
        Ok(r) => r,
        Err(err) => return emit_daemon_err(err, true, json),
    };

    if let Some(rule) = draft_resp.cannot.as_deref().filter(|_| schedule_override.is_none()) {
        return emit_error(
            &format!("Eva has no schedule for \"{rule}\", so nothing was created. Choose the closest one with --daily, --weekdays, --weekly, --monthly, --once or --every-hours, or --manual to start it yourself."),
            json,
            2,
        );
    }

    let capabilities = draft_resp.capabilities;
    let mut draft = draft_resp.routine;
    if let Some(name) = args.name {
        draft.name = name;
    }
    if let Some(agent) = args.agent {
        draft.agent = agent;
    }
    let had_schedule_override = schedule_override.is_some();
    let (mut understood, mut next) = (draft_resp.understood.trim().to_string(), draft_resp.next);
    if let Some(sched) = schedule_override {
        understood = format_schedule_words(&sched);
        next.clear();
        draft.schedule = sched;
        // An older Eva cannot say it. Then saving is what checks the schedule.
        match client.post_json::<_, When>("/api/routines/custom/when", &draft.schedule) {
            Ok(when) => {
                understood = when.words.unwrap_or(understood);
                (draft.schedule, next) = (when.schedule, when.next);
            }
            Err(err @ DaemonError::BadRequest { .. }) => return emit_daemon_err(err, true, json),
            Err(_) => {}
        }
    }
    if !args.plugins.is_empty() {
        draft.plugins = args.plugins;
    }

    if understood.is_empty() {
        understood = format_schedule_words(&draft.schedule);
    }

    if !json {
        out_line("Understood:")?;
        out_line(&format!("  Name:     {} (change with --name)", draft.name))?;
        out_line(&format!("  Schedule: {understood}"))?;
        if let Some(next) = next_times(&next, Local::now()) {
            out_line(&format!("  Next:     {next}"))?;
        }
        out_line(&format!("  Agent:    {}", draft.agent))?;
        if let Some(model) = model.as_deref().filter(|m| !m.is_empty()) {
            out_line(&format!("  Model:    {}", model_words(model)))?;
        }
        if !draft.plugins.is_empty() {
            out_line(&format!("  Plugins:  {}", draft.plugins.join(", ")))?;
        }
        if !args.sites.is_empty() {
            out_line(&format!("  Reads:    {}", args.sites.join(", ")))?;
        }
        out_line(&format!("  Prompt:   {}", eva_tui::visible(&draft.prompt)))?;
        if let Some(caps) = &capabilities {
            if caps.warning {
                out_line(&style.yellow(&format!("  Warning:  {}", caps.note)))?;
            } else {
                out_line(&style.dim(&format!("  Note:     {}", caps.note)))?;
            }
        }
        if draft_resp.unsure && !had_schedule_override {
            out_line(UNSURE_SCHEDULE_MESSAGE)?;
        }
    }

    if !args.yes {
        match confirm_yes_no(
            "Create this routine? [y/N] ",
            "create it",
            is_tty,
            json,
            reader,
        ) {
            Ok(true) => {}
            Ok(false) => {
                if json {
                    return print_json(&CancelledAddOutput {
                        created: false,
                        routine: draft,
                        capabilities,
                    });
                }
                out_line("Cancelled. No routine was created.")?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(err) => return emit_error(err.message(), json, err.exit_code()),
        }
    }

    let req = UpsertRoutineRequest {
        name: draft.name,
        prompt: draft.prompt,
        agent: draft.agent,
        schedule: draft.schedule,
        enabled: draft.enabled,
        plugins: draft.plugins,
        sites: (!args.sites.is_empty()).then_some(args.sites),
        model,
    };

    let mut created: Routine = match client.post_json("/api/routines/custom", &req) {
        Ok(r) => r,
        Err(DaemonError::BadRequest { .. }) if req.schedule.kind == "after_run" => {
            return emit_error(OLDER_AFTER_RUN_MESSAGE, json, 1);
        }
        Err(err) => return emit_daemon_err(err, true, json),
    };
    if created.capabilities.is_none() {
        created.capabilities = capabilities;
    }

    if json {
        return print_json(&created);
    }

    out_line(&style.green(&format!(
        "Created routine '{}' ({}) — {}.",
        created.name,
        created.id,
        when_words(&created)
    )))?;
    Ok(ExitCode::SUCCESS)
}

/// What Eva saves for the model that a person named: `default` is the empty choice, and `lane:<id>`
/// or `lane:<id>:<level>` is one already.
fn model_choice(client: &DaemonClient, asked: &str) -> Result<String, String> {
    match asked.trim() {
        "default" => Ok(String::new()),
        ready if ready.starts_with("lane:") => Ok(ready.into()),
        name => crate::models_menu_cmd::own_model(client, name),
    }
}

fn model_words(saved: &str) -> String {
    format!("only {}", saved.strip_prefix("lane:").unwrap_or(saved))
}

fn cmd_show(
    client: &DaemonClient,
    target: &str,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let routine = match resolve_routine(client, target) {
        Ok(r) => r,
        Err(err) => return emit_resolve_err(err, json),
    };

    if json {
        return print_json(&routine);
    }

    print_routine_details(&routine, style)?;
    Ok(ExitCode::SUCCESS)
}

fn cmd_edit(
    client: &DaemonClient,
    args: EditArgs,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let has_changes = args.name.is_some()
        || args.prompt.is_some()
        || args.agent.is_some()
        || args.model.is_some()
        || args.daily.is_some()
        || args.weekdays.is_some()
        || args.weekly.is_some()
        || args.monthly.is_some()
        || args.once.is_some()
        || args.every_hours.is_some()
        || args.manual
        || args.after_run.is_some()
        || !args.plugins.is_empty()
        || args.no_plugins
        || !args.sites.is_empty()
        || args.no_sites;

    if !has_changes {
        return emit_error(
            "Nothing to change; pass at least one of --name, --prompt, --agent, --model, --daily, --weekdays, --weekly, --monthly, --once, --every-hours, --manual, --after-run, --plugin, --no-plugins, --site, or --no-sites.",
            json,
            2,
        );
    }

    let schedule_override = match build_schedule_override(
        args.daily.as_deref(),
        args.weekdays.as_deref(),
        args.every_hours,
        args.manual,
        args.after_run.as_deref(),
    )
    .and_then(|other| with_days(args.weekly.as_deref(), args.monthly.as_deref(), args.once.as_deref(), other)) {
        Ok(ov) => ov,
        Err(msg) => return emit_error(&msg, json, 2),
    };

    let routine = match resolve_routine(client, &args.target) {
        Ok(r) => r,
        Err(err) => return emit_resolve_err(err, json),
    };

    let model = match args.model.as_deref().map(|m| model_choice(client, m)).transpose() {
        Ok(model) => model,
        Err(msg) => return emit_error(&msg, json, 1),
    };

    let plugins = if args.no_plugins {
        Vec::new()
    } else if !args.plugins.is_empty() {
        args.plugins.clone()
    } else {
        routine.plugins
    };

    let req = UpsertRoutineRequest {
        name: args.name.clone().unwrap_or(routine.name),
        prompt: args.prompt.clone().unwrap_or(routine.prompt),
        agent: args.agent.clone().unwrap_or(routine.agent),
        schedule: schedule_override.unwrap_or(routine.schedule),
        enabled: routine.enabled,
        plugins,
        sites: (args.no_sites || !args.sites.is_empty()).then(|| args.sites.clone()),
        model,
    };

    let path = format!("/api/routines/custom/{}", routine.id);
    let updated: Routine = match client.put_json(&path, &req) {
        Ok(r) => r,
        Err(DaemonError::BadRequest { .. }) if req.schedule.kind == "after_run" => {
            return emit_error(OLDER_AFTER_RUN_MESSAGE, json, 1);
        }
        Err(DaemonError::BadRequest { message, field }) => {
            let formatted = format_edit_bad_request(&message, field.as_deref(), &args);
            return emit_error(&formatted, json, 1);
        }
        Err(err) => return emit_daemon_err(err, false, json),
    };

    if json {
        return print_json(&updated);
    }

    print_routine_details(&updated, style)?;
    Ok(ExitCode::SUCCESS)
}

fn format_edit_bad_request(message: &str, field: Option<&str>, args: &EditArgs) -> String {
    let option = match field {
        Some("name") => Some("--name"),
        Some("prompt") => Some("--prompt"),
        Some("agent") => Some("--agent"),
        Some("model") => Some("--model"),
        Some("sites") => Some("--site"),
        Some("plugins") => Some(if args.no_plugins {
            "--no-plugins"
        } else {
            "--plugin"
        }),
        Some(
            "schedule" | "schedule.kind" | "schedule.time" | "schedule.hours" | "schedule.when",
        ) => {
            if args.daily.is_some() {
                Some("--daily")
            } else if args.weekdays.is_some() {
                Some("--weekdays")
            } else if args.weekly.is_some() {
                Some("--weekly")
            } else if args.monthly.is_some() {
                Some("--monthly")
            } else if args.once.is_some() {
                Some("--once")
            } else if args.every_hours.is_some() {
                Some("--every-hours")
            } else if args.manual {
                Some("--manual")
            } else if args.after_run.is_some() {
                Some("--after-run")
            } else if field == Some("schedule.hours") {
                Some("--every-hours")
            } else if field == Some("schedule.when") {
                Some("--after-run")
            } else {
                Some("--daily/--weekdays/--weekly/--monthly/--once/--every-hours/--manual/--after-run")
            }
        }
        Some(other) => return format!("{message} ({other})"),
        None => None,
    };
    match option {
        Some(opt) => format!("{message} ({opt})"),
        None => message.to_string(),
    }
}

fn print_routine_details(routine: &Routine, style: &Style) -> io::Result<()> {
    let now = Local::now();
    let status = if routine.enabled {
        style.green("enabled")
    } else {
        style.yellow("disabled")
    };
    out_line(&format!("Name:      {}", routine.name))?;
    out_line(&format!("ID:        {}", routine.id))?;
    out_line(&format!("Status:    {status}"))?;
    out_line(&format!("Schedule:  {}", when_words(&routine)))?;
    out_line(&format!("Agent:     {}", routine.agent))?;
    if !routine.model.is_empty() {
        out_line(&format!("Model:     {}", model_words(&routine.model)))?;
    }
    if let Some(ref next) = routine.next_run_at {
        out_line(&format!(
            "Next run:  {}",
            format_timestamp_local(next, now, true)
        ))?;
    }
    if !routine.waits.is_empty() {
        out_line(&format!("Next run:  {}", routine.waits))?;
    }
    if !routine.plugins.is_empty() {
        out_line(&format!("Plugins:   {}", routine.plugins.join(", ")))?;
    }
    if !routine.sites.is_empty() {
        let place = if routine.browser == "my_chrome" { " (in your Chrome)" } else { "" };
        out_line(&format!("Reads:     {}{place}", routine.sites.join(", ")))?;
    }
    if routine.send_result {
        out_line("When done: Sends its answer to your phone chat")?;
    }
    out_line(&format!("Prompt:    {}", routine.prompt))?;
    if let Some(ref run) = routine.last_run {
        out_line("")?;
        out_line(&format!(
            "Last run:  {}, {}",
            style_outcome(&run.outcome, style),
            format_timestamp_local(&run.started_at, now, false)
        ))?;
        if let Some(ref trigger) = run.trigger {
            out_line(&format_trigger_line(trigger))?;
        }
        if let Some(ref summary) = run.summary {
            if !summary.is_empty() {
                out_line(&format!("Summary:   {summary}"))?;
            }
        }
        if !run.phone.is_empty() {
            out_line(&run.phone)?;
        }
        print_refused_steps(&run.refused, "")?;
    }
    Ok(())
}

fn print_refused_steps(refused: &[String], indent: &str) -> io::Result<()> {
    if refused.is_empty() {
        return Ok(());
    }
    // A website that gave no page is not a missing approval. Its line says what to do.
    let websites = refused.iter().any(|step| step.starts_with("Could not read ") || step.starts_with("Did not open "));
    out_line(&format!("{indent}{}", if websites { "Not done:" } else { REFUSED_STEPS_HEADING }))?;
    for item in refused {
        out_line(&format!("{indent}  {item}"))?;
    }
    Ok(())
}

fn read_run_timeout_secs(config_path: &Path) -> Result<Option<u64>, String> {
    if !config_path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(config_path)
        .map_err(|e| format!("Could not read config file '{}': {e}", config_path.display()))?;
    let parsed: toml::Value = toml::from_str(&raw)
        .map_err(|e| settings_cmd::format_toml_parse_error(config_path, &raw, &e))?;
    let val = parsed
        .get("routines")
        .and_then(toml::Value::as_table)
        .and_then(|t| t.get("run_timeout_secs"))
        .and_then(toml::Value::as_integer);
    Ok(val.and_then(|v| u64::try_from(v).ok()).filter(|&n| n > 0))
}

fn resolve_run_wait_timeout(config_path: &Path, wait_secs: Option<u64>) -> Result<Duration, String> {
    if let Some(secs) = wait_secs {
        return Ok(Duration::from_secs(secs));
    }
    match read_run_timeout_secs(config_path)? {
        Some(secs) => Ok(Duration::from_secs(secs.saturating_add(RUN_WAIT_MARGIN_SECS))),
        None => Ok(Duration::from_secs(RUN_WAIT_TIMEOUT_SECS)),
    }
}

fn cmd_run(
    client: &DaemonClient,
    target: &str,
    no_wait: bool,
    wait_secs: Option<u64>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let routine = match resolve_routine(client, target) {
        Ok(r) => r,
        Err(err) => return emit_resolve_err(err, json),
    };

    let path = format!("/api/routines/custom/{}/run", routine.id);
    let started: StartRunResponse = match client.post_empty(&path) {
        Ok(r) => r,
        Err(err) => return emit_daemon_err(err, false, json),
    };

    if no_wait || started.run.outcome != "running" {
        return print_run_result(&routine.name, &started.run, no_wait, json, style);
    }

    let mut latest_run = started.run;
    let run_id = latest_run.id.clone();
    let runs_path = format!("/api/routines/custom/{}/runs?limit=20", routine.id);
    let wait_timeout = match resolve_run_wait_timeout(&settings_cmd::daemon_config_path(), wait_secs)
    {
        Ok(d) => d,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let deadline = Instant::now() + wait_timeout;

    loop {
        let now = Instant::now();
        if now >= deadline {
            if json {
                return print_json(&latest_run);
            }
            out_line(&format!(
                "Routine '{}' is still running (run {}); check its result later with `eva routines runs \"{}\"`.",
                routine.name, latest_run.id, routine.name
            ))?;
            return Ok(ExitCode::SUCCESS);
        }
        thread::sleep(RUN_POLL_INTERVAL.min(deadline.saturating_duration_since(now)));
        let list: RunsListResponse = match client.get_json(&runs_path) {
            Ok(r) => r,
            Err(err) => return emit_daemon_err(err, false, json),
        };
        if let Some(current) = list.runs.into_iter().find(|r| r.id == run_id) {
            latest_run = current;
            if latest_run.outcome != "running" {
                return print_run_result(&routine.name, &latest_run, false, json, style);
            }
        }
    }
}

fn print_run_result(
    routine_name: &str,
    run: &RoutineRun,
    no_wait: bool,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    if json {
        let code = print_json(run)?;
        if code != ExitCode::SUCCESS {
            return Ok(code);
        }
        return Ok(if run.outcome == "failed" {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        });
    }

    if no_wait && run.outcome == "running" {
        out_line(&format!(
            "Started routine '{routine_name}' (run {}).",
            run.id
        ))?;
        return Ok(ExitCode::SUCCESS);
    }

    out_line(&format!(
        "Routine '{routine_name}': {}",
        style_outcome(&run.outcome, style)
    ))?;
    if let Some(ref summary) = run.summary {
        if !summary.is_empty() {
            out_line(summary)?;
        }
    }
    print_refused_steps(&run.refused, "")?;

    Ok(if run.outcome == "failed" {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    })
}

fn cmd_stop(
    client: &DaemonClient,
    target: &str,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let routine = match resolve_routine(client, target) {
        Ok(r) => r,
        Err(err) => return emit_resolve_err(err, json),
    };

    let path = format!("/api/routines/custom/{}/stop", routine.id);
    let resp: Value = match client.post_empty(&path) {
        Ok(v) => v,
        Err(err) => return emit_daemon_err(err, false, json),
    };

    if json {
        return print_json(&resp);
    }

    out_line(&style.green(&format!("Stopped routine '{}'.", routine.name)))?;
    Ok(ExitCode::SUCCESS)
}

fn cmd_runs(
    client: &DaemonClient,
    target: &str,
    limit: usize,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let routine = match resolve_routine(client, target) {
        Ok(r) => r,
        Err(err) => return emit_resolve_err(err, json),
    };

    let path = format!("/api/routines/custom/{}/runs?limit={limit}", routine.id);
    let resp: RunsListResponse = match client.get_json(&path) {
        Ok(r) => r,
        Err(err) => return emit_daemon_err(err, false, json),
    };

    if json {
        return print_json(&resp);
    }

    if resp.runs.is_empty() {
        out_line(&format!("No runs recorded for '{}' yet.", routine.name))?;
        return Ok(ExitCode::SUCCESS);
    }

    let now = Local::now();
    out_line(&format!("Runs for '{}':", routine.name))?;
    for run in &resp.runs {
        let started = format_timestamp_local(&run.started_at, now, true);
        let outcome = style_outcome(&run.outcome, style);
        let summary = run
            .summary
            .as_deref()
            .unwrap_or("")
            .replace('\n', " ");
        out_line(&format!("  {:<22} {:<22} {}", started, outcome, summary))?;
        if let Some(ref trigger) = run.trigger {
            out_line(&format!("    {}", format_trigger_line(trigger)))?;
        }
        if !run.phone.is_empty() {
            out_line(&format!("    {}", run.phone))?;
        }
        print_refused_steps(&run.refused, "    ")?;
    }
    Ok(ExitCode::SUCCESS)
}

fn cmd_set_enabled(
    client: &DaemonClient,
    target: &str,
    enabled: bool,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let routine = match resolve_routine(client, target) {
        Ok(r) => r,
        Err(err) => return emit_resolve_err(err, json),
    };

    let req = UpsertRoutineRequest {
        name: routine.name.clone(),
        prompt: routine.prompt,
        agent: routine.agent,
        schedule: routine.schedule,
        enabled,
        plugins: routine.plugins,
        sites: None,
        model: None,
    };
    let path = format!("/api/routines/custom/{}", routine.id);
    let updated: Routine = match client.put_json(&path, &req) {
        Ok(r) => r,
        Err(err) => return emit_daemon_err(err, false, json),
    };

    if json {
        return print_json(&updated);
    }

    let verb = if enabled { "Enabled" } else { "Disabled" };
    out_line(&style.green(&format!("{verb} routine '{}'.", updated.name)))?;
    Ok(ExitCode::SUCCESS)
}

fn cmd_remove<R: BufRead>(
    client: &DaemonClient,
    target: &str,
    yes: bool,
    is_tty: bool,
    reader: &mut R,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let routine = match resolve_routine(client, target) {
        Ok(r) => r,
        Err(err) => return emit_resolve_err(err, json),
    };

    if !yes {
        let prompt = format!("Remove routine '{}'? [y/N] ", routine.name);
        match confirm_yes_no(&prompt, "remove it", is_tty, json, reader) {
            Ok(true) => {}
            Ok(false) => {
                if json {
                    return print_json(&RemoveOutput {
                        ok: true,
                        removed: false,
                        id: routine.id,
                        name: routine.name,
                    });
                }
                out_line("Cancelled. Routine was not removed.")?;
                return Ok(ExitCode::SUCCESS);
            }
            Err(err) => return emit_error(err.message(), json, err.exit_code()),
        }
    }

    let path = format!("/api/routines/custom/{}", routine.id);
    let _resp: OkResponse = match client.delete_json(&path) {
        Ok(r) => r,
        Err(err) => return emit_daemon_err(err, false, json),
    };

    if json {
        return print_json(&RemoveOutput {
            ok: true,
            removed: true,
            id: routine.id,
            name: routine.name,
        });
    }

    out_line(&style.green(&format!("Removed routine '{}'.", routine.name)))?;
    Ok(ExitCode::SUCCESS)
}

enum ResolveError {
    Daemon(DaemonError),
    Message(String),
}

fn emit_resolve_err(err: ResolveError, json: bool) -> io::Result<ExitCode> {
    match err {
        ResolveError::Daemon(d) => emit_daemon_err(d, true, json),
        ResolveError::Message(m) => emit_error(&m, json, 1),
    }
}

fn resolve_routine(client: &DaemonClient, target: &str) -> Result<Routine, ResolveError> {
    let list: RoutinesListResponse = client
        .get_json("/api/routines/custom")
        .map_err(ResolveError::Daemon)?;
    match_routine_by_id_or_name(list.routines, target).map_err(ResolveError::Message)
}

fn match_routine_by_id_or_name(routines: Vec<Routine>, target: &str) -> Result<Routine, String> {
    let trimmed = target.trim();
    if let Some(found) = routines.iter().find(|r| r.id == trimmed) {
        return Ok(found.clone());
    }
    let matches: Vec<Routine> = routines
        .into_iter()
        .filter(|r| r.name.eq_ignore_ascii_case(trimmed))
        .collect();
    match matches.len() {
        0 => Err(format!("No routine matched '{trimmed}'.")),
        1 => Ok(matches.into_iter().next().unwrap()),
        _ => Err(format!(
            "More than one routine is named '{trimmed}'; use its id instead."
        )),
    }
}

fn build_schedule_override(
    daily: Option<&str>,
    weekdays: Option<&str>,
    every_hours: Option<u32>,
    manual: bool,
    after_run: Option<&str>,
) -> Result<Option<RoutineSchedule>, String> {
    let mut present: Vec<&'static str> = Vec::new();
    if after_run.is_some() {
        present.push("--after-run");
    }
    if daily.is_some() {
        present.push("--daily");
    }
    if weekdays.is_some() {
        present.push("--weekdays");
    }
    if every_hours.is_some() {
        present.push("--every-hours");
    }
    if manual {
        present.push("--manual");
    }
    if present.len() > 1 {
        return Err(format!(
            "Cannot combine {} with {}; choose one schedule option.",
            present[0], present[1]
        ));
    }

    if let Some(when) = after_run {
        let canonical = match when.trim().to_ascii_lowercase().as_str() {
            "any" => "any",
            "failed" => "failed",
            "done" => "done",
            other => {
                return Err(format!(
                    "Invalid value '{other}' for --after-run; use any, failed, or done."
                ));
            }
        };
        return Ok(Some(RoutineSchedule {
            kind: "after_run".to_string(),
            time: None,
            hours: None,
            when: Some(canonical.to_string()),
            on: None,
        }));
    }
    if let Some(time) = daily {
        let canonical = parse_schedule_times(time, "--daily")?;
        return Ok(Some(RoutineSchedule {
            kind: "daily".to_string(),
            time: Some(canonical),
            hours: None,
            when: None,
            on: None,
        }));
    }
    if let Some(time) = weekdays {
        let canonical = parse_schedule_times(time, "--weekdays")?;
        return Ok(Some(RoutineSchedule {
            kind: "weekdays".to_string(),
            time: Some(canonical),
            hours: None,
            when: None,
            on: None,
        }));
    }
    if let Some(hours) = every_hours {
        if !(1..=168).contains(&hours) {
            return Err("--every-hours must be between 1 and 168.".to_string());
        }
        return Ok(Some(RoutineSchedule {
            kind: "every_hours".to_string(),
            time: None,
            hours: Some(hours),
            when: None,
            on: None,
        }));
    }
    if manual {
        return Ok(Some(RoutineSchedule {
            kind: "manual".to_string(),
            time: None,
            hours: None,
            when: None,
            on: None,
        }));
    }
    Ok(None)
}

/// `--weekly "mon,thu 09:00"`, `--monthly "first mon 09:00"` and `--once "2026-12-24 15:00"`: the
/// days or date first, then the time. Eva checks the days and the date itself.
fn with_days(
    weekly: Option<&str>,
    monthly: Option<&str>,
    once: Option<&str>,
    other: Option<RoutineSchedule>,
) -> Result<Option<RoutineSchedule>, String> {
    let all = [
        ("--weekly", "weekly", weekly, "mon,thu 09:00"),
        ("--monthly", "monthly", monthly, "first mon 09:00"),
        ("--once", "once", once, "2026-12-24 15:00"),
    ];
    let mut given = all.into_iter().filter_map(|(option, kind, value, example)| Some((option, kind, value?, example)));
    let Some((option, kind, value, example)) = given.next() else { return Ok(other) };
    if let Some((second, ..)) = given.next() {
        return Err(format!("Cannot combine {option} with {second}; choose one schedule option."));
    }
    if other.is_some() {
        return Err(format!(
            "Cannot combine {option} with another schedule option; choose one."
        ));
    }
    // The time is the part from the first word with a colon, or the last word.
    let words: Vec<&str> = value.split_whitespace().collect();
    let at = words
        .iter()
        .position(|w| w.contains(':'))
        .unwrap_or(words.len().saturating_sub(1));
    if at == 0 {
        return Err(format!("Write {option} like \"{example}\"."));
    }
    Ok(Some(RoutineSchedule {
        kind: kind.into(),
        time: Some(parse_schedule_times(&words[at..].join(" "), option)?),
        hours: None,
        when: None,
        on: Some(words[..at].join(" ")),
    }))
}

/// One time of day, or several with a comma between them.
pub(crate) fn parse_schedule_times(value: &str, option: &str) -> Result<String, String> {
    let times: Result<Vec<String>, String> = value.split(',').map(|time| parse_schedule_time(time, option)).collect();
    times.map(|times| times.join(","))
}

fn parse_schedule_time(value: &str, option: &str) -> Result<String, String> {
    let invalid = || {
        format!(
            "Time '{value}' is not valid for {option}; try something like 08:00, 7:30, or 6:15 pm."
        )
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(invalid());
    }
    let lower = trimmed.to_ascii_lowercase();
    let (time_part, meridiem) = if let Some(rest) = lower
        .strip_suffix("a.m.")
        .or_else(|| lower.strip_suffix("a.m"))
        .or_else(|| lower.strip_suffix("am"))
    {
        (rest.trim(), Some("am"))
    } else if let Some(rest) = lower
        .strip_suffix("p.m.")
        .or_else(|| lower.strip_suffix("p.m"))
        .or_else(|| lower.strip_suffix("pm"))
    {
        (rest.trim(), Some("pm"))
    } else {
        (lower.as_str(), None)
    };

    if time_part.is_empty() {
        return Err(invalid());
    }

    let (mut hour, minute): (u32, u32) = if let Some(sep) = [':', '.']
        .into_iter()
        .find(|&c| time_part.contains(c))
    {
        let Some((h_str, m_str)) = time_part.split_once(sep) else {
            return Err(invalid());
        };
        if !(1..=2).contains(&h_str.len())
            || m_str.len() != 2
            || !h_str.bytes().all(|b| b.is_ascii_digit())
            || !m_str.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(invalid());
        }
        let h = h_str.parse().map_err(|_| invalid())?;
        let m = m_str.parse().map_err(|_| invalid())?;
        (h, m)
    } else {
        if !(1..=2).contains(&time_part.len()) || !time_part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(invalid());
        }
        let h = time_part.parse().map_err(|_| invalid())?;
        (h, 0)
    };

    if minute > 59 {
        return Err(invalid());
    }

    match meridiem {
        Some("am") => {
            if !(1..=12).contains(&hour) {
                return Err(invalid());
            }
            if hour == 12 {
                hour = 0;
            }
        }
        Some("pm") => {
            if !(1..=12).contains(&hour) {
                return Err(invalid());
            }
            if hour != 12 {
                hour += 12;
            }
        }
        _ => {
            if hour > 23 {
                return Err(invalid());
            }
        }
    }

    Ok(format!("{hour:02}:{minute:02}"))
}

fn format_trigger_line(trigger: &RunTrigger) -> String {
    let outcome_word = match trigger.outcome.as_str() {
        "done" => "succeeded",
        other => other,
    };
    let name = trigger.name.as_deref().unwrap_or("another routine");
    match trigger.kind.as_str() {
        "routine" => format!("Started with the result of {name}"),
        "page" => "Started because a page changed".into(),
        "files" => format!("Started by {}", trigger.name.as_deref().unwrap_or("a new file")),
        _ => format!("Started after run {} {outcome_word}", trigger.run_id),
    }
}

pub(crate) fn format_timestamp_local(
    raw: &str,
    now_local: DateTime<Local>,
    capitalize_day: bool,
) -> String {
    let Ok(parsed) = DateTime::parse_from_rfc3339(raw.trim()) else {
        return raw.to_string();
    };
    let local_dt = parsed.with_timezone(&Local);
    let today = now_local.date_naive();
    let target_date = local_dt.date_naive();
    let time_str = local_dt.format("%H:%M");
    if target_date == today {
        let label = if capitalize_day { "Today" } else { "today" };
        format!("{label} at {time_str}")
    } else if today.succ_opt() == Some(target_date) {
        let label = if capitalize_day {
            "Tomorrow"
        } else {
            "tomorrow"
        };
        format!("{label} at {time_str}")
    } else {
        format!(
            "{}, {} {} at {time_str}",
            local_dt.format("%a"),
            local_dt.format("%b"),
            local_dt.day()
        )
    }
}

/// The next times of a schedule on one line.
pub(crate) fn next_times(next: &[String], now_local: DateTime<Local>) -> Option<String> {
    // A single time is the schedule itself.
    let times = || next.iter().map(|at| format_timestamp_local(at, now_local, true));
    (next.len() > 1).then(|| times().collect::<Vec<_>>().join(" · "))
}

/// When a saved routine runs. It knows the name of the routine before it.
fn when_words(routine: &Routine) -> String {
    match routine.after.as_ref().filter(|_| routine.schedule.kind == "after_routine") {
        Some(after) if after.name.is_empty() => "After a routine that was deleted".into(),
        Some(after) => format!("After {}", after.name),
        None => routine.words.clone().unwrap_or_else(|| format_schedule_words(&routine.schedule)),
    }
}

pub(crate) fn format_schedule_words(schedule: &RoutineSchedule) -> String {
    let on = schedule.on.as_deref().unwrap_or_default();
    match schedule.kind.as_str() {
        "manual" => "Manual".to_string(),
        "daily" => match &schedule.time {
            Some(t) => format!("Every day at {t}"),
            None => "Every day".to_string(),
        },
        "weekdays" => match &schedule.time {
            Some(t) => format!("Weekdays at {t}"),
            None => "Weekdays".to_string(),
        },
        "weekly" | "monthly" | "once" => {
            let day = match schedule.kind.as_str() {
                "once" => format!("Once on {on}"),
                "monthly" => format!("Every month on {on}"),
                _ => {
                    let names: Vec<String> = on.split(',').map(capitalize).collect();
                    format!("Every {}", names.join(", "))
                }
            };
            match &schedule.time {
                Some(t) => format!("{day} at {t}"),
                None => day,
            }
        }
        "every_hours" => match schedule.hours {
            Some(1) => "Every hour".to_string(),
            Some(n) => format!("Every {n} hours"),
            None => "Periodically".to_string(),
        },
        "after_run" => match schedule.when.as_deref() {
            Some("failed") => "After a Work run fails".to_string(),
            Some("done") => "After a Work run succeeds".to_string(),
            _ => "After each Work run".to_string(),
        },
        "after_routine" => "After another routine".to_string(),
        "page_changes" => format!("When {} changes", on.trim_start_matches("https://").trim_end_matches('/')),
        "new_files" => format!("When a file arrives, changes or is deleted in {on}"),
        other => other.to_string(),
    }
}

/// `mon` as `Mon`.
fn capitalize(day: &str) -> String {
    let mut chars = day.trim().chars();
    chars.next().map_or_else(String::new, |c| {
        c.to_uppercase().collect::<String>() + chars.as_str()
    })
}

fn outcome_label(outcome: &str) -> &str {
    match outcome {
        "done" => "finished, not checked",
        other => other,
    }
}

fn style_outcome(outcome: &str, style: &Style) -> String {
    let label = outcome_label(outcome);
    match outcome {
        "done" => label.to_string(),
        "failed" => style.red(label),
        "running" | "skipped" | "missed" | "interrupted" | "stopped" => style.yellow(label),
        _ => label.to_string(),
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn formats_schedules_in_plain_words() {
        assert_eq!(
            format_schedule_words(&RoutineSchedule {
                kind: "manual".into(),
                time: None,
                hours: None,
                when: None,
                on: None,
            }),
            "Manual"
        );
        assert_eq!(
            format_schedule_words(&RoutineSchedule {
                kind: "daily".into(),
                time: Some("08:00".into()),
                hours: None,
                when: None,
                on: None,
            }),
            "Every day at 08:00"
        );
        assert_eq!(
            format_schedule_words(&RoutineSchedule {
                kind: "weekdays".into(),
                time: Some("07:30".into()),
                hours: None,
                when: None,
                on: None,
            }),
            "Weekdays at 07:30"
        );
        assert_eq!(
            format_schedule_words(&RoutineSchedule {
                kind: "every_hours".into(),
                time: None,
                hours: Some(1),
                when: None,
                on: None,
            }),
            "Every hour"
        );
        assert_eq!(
            format_schedule_words(&RoutineSchedule {
                kind: "every_hours".into(),
                time: None,
                hours: Some(6),
                when: None,
                on: None,
            }),
            "Every 6 hours"
        );
        assert_eq!(
            format_schedule_words(&RoutineSchedule {
                kind: "after_run".into(),
                time: None,
                hours: None,
                when: Some("any".into()),
                on: None,
            }),
            "After each Work run"
        );
        assert_eq!(
            format_schedule_words(&RoutineSchedule {
                kind: "after_run".into(),
                time: None,
                hours: None,
                when: Some("failed".into()),
                on: None,
            }),
            "After a Work run fails"
        );
        assert_eq!(
            format_schedule_words(&RoutineSchedule {
                kind: "after_run".into(),
                time: None,
                hours: None,
                when: Some("done".into()),
                on: None,
            }),
            "After a Work run succeeds"
        );
    }

    #[test]
    fn parses_flexible_schedule_times() {
        assert_eq!(parse_schedule_time("8", "--daily").unwrap(), "08:00");
        assert_eq!(parse_schedule_time("8:00", "--daily").unwrap(), "08:00");
        assert_eq!(parse_schedule_time("08:00", "--daily").unwrap(), "08:00");
        assert_eq!(parse_schedule_time("7.30", "--weekdays").unwrap(), "07:30");
        assert_eq!(
            parse_schedule_time("6:15 pm", "--daily").unwrap(),
            "18:15"
        );
        assert_eq!(
            parse_schedule_time("6:15pm", "--daily").unwrap(),
            "18:15"
        );
        assert_eq!(parse_schedule_time("12 am", "--daily").unwrap(), "00:00");
        assert_eq!(parse_schedule_time("12 pm", "--daily").unwrap(), "12:00");
        assert_eq!(
            parse_schedule_time("7.30 a.m.", "--weekdays").unwrap(),
            "07:30"
        );

        let err_hour = parse_schedule_time("25:00", "--daily").unwrap_err();
        assert!(err_hour.contains("--daily"), "{err_hour}");
        assert!(err_hour.contains("08:00"), "{err_hour}");

        let err_word = parse_schedule_time("soon", "--weekdays").unwrap_err();
        assert!(err_word.contains("--weekdays"), "{err_word}");
        assert!(err_word.contains("08:00"), "{err_word}");
    }

    #[test]
    fn validates_schedule_overrides_and_conflicts() {
        assert_eq!(
            build_schedule_override(Some("8:30"), None, None, false, None)
                .unwrap()
                .unwrap()
                .time
                .as_deref(),
            Some("08:30")
        );
        assert!(build_schedule_override(Some("25:00"), None, None, false, None).is_err());
        assert!(build_schedule_override(None, None, Some(0), false, None).is_err());
        assert!(build_schedule_override(None, None, Some(169), false, None).is_err());
        assert!(build_schedule_override(None, None, Some(6), false, None).is_ok());

        for when in ["any", "failed", "done"] {
            let sched = build_schedule_override(None, None, None, false, Some(when))
                .unwrap()
                .unwrap();
            assert_eq!(sched.kind, "after_run");
            assert_eq!(sched.when.as_deref(), Some(when));
        }
        assert!(build_schedule_override(None, None, None, false, Some("never")).is_err());

        let clash =
            build_schedule_override(Some("08:00"), None, None, false, Some("failed")).unwrap_err();
        assert!(clash.contains("--after-run"), "{clash}");
        assert!(clash.contains("--daily"), "{clash}");
        assert!(!clash.contains('\n'), "{clash}");
    }

    #[test]
    fn weekly_monthly_and_once_take_days_and_a_time() {
        let week = with_days(Some("mon, thu 9:00"), None, None, None).unwrap().unwrap();
        assert_eq!((week.kind.as_str(), week.on.as_deref()), ("weekly", Some("mon, thu")));
        assert_eq!(week.time.as_deref(), Some("09:00"));
        let shown = RoutineSchedule { on: Some("mon,thu".into()), ..week };
        assert_eq!(format_schedule_words(&shown), "Every Mon, Thu at 09:00");
        let once = with_days(None, None, Some("2026-12-24 3:15 pm"), None).unwrap().unwrap();
        assert_eq!(format_schedule_words(&once), "Once on 2026-12-24 at 15:15");
        assert!(with_days(Some("mon"), None, None, None).unwrap_err().contains("mon,thu 09:00"));
        assert!(with_days(Some("mon 9:00"), None, Some("2026-12-24 9:00"), None).unwrap_err().contains("--weekly with --once"));
        assert!(with_days(Some("mon 9:00"), None, None, Some(once)).unwrap_err().contains("--weekly"));
        assert!(with_days(None, None, None, None).unwrap().is_none());
        let on = |weekly, monthly| with_days(weekly, monthly, None, None).unwrap().map(|s| (s.kind, s.on.unwrap(), s.time.unwrap())).unwrap();
        assert_eq!(on(None, Some("first mon 9:00")), ("monthly".into(), "first mon".into(), "09:00".into()));
        assert_eq!(on(None, Some("1,15 9:00, 5 pm")), ("monthly".into(), "1,15".into(), "09:00,17:00".into()));
        assert_eq!(on(Some("fri every 2 weeks 9:00"), None), ("weekly".into(), "fri every 2 weeks".into(), "09:00".into()));
        let day = build_schedule_override(Some("9:00,12:00,3 pm"), None, None, false, None).unwrap().unwrap();
        assert_eq!(day.time.as_deref(), Some("09:00,12:00,15:00"));
    }

    #[test]
    fn resolves_run_wait_timeout_from_flag_or_config() {
        let dir = std::env::temp_dir().join(format!(
            "eva-cli-timeout-test-{}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let cfg = dir.join("eva.toml");
        let _ = fs::remove_file(&cfg);

        // Default when missing
        assert_eq!(
            resolve_run_wait_timeout(&cfg, None).unwrap(),
            Duration::from_secs(RUN_WAIT_TIMEOUT_SECS)
        );
        // Flag overrides default
        assert_eq!(
            resolve_run_wait_timeout(&cfg, Some(12)).unwrap(),
            Duration::from_secs(12)
        );

        // Config setting adds margin
        fs::write(&cfg, "[routines]\nrun_timeout_secs = 600\n").unwrap();
        assert_eq!(
            resolve_run_wait_timeout(&cfg, None).unwrap(),
            Duration::from_secs(600 + RUN_WAIT_MARGIN_SECS)
        );
        // Flag overrides config setting
        assert_eq!(
            resolve_run_wait_timeout(&cfg, Some(45)).unwrap(),
            Duration::from_secs(45)
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn formats_trigger_lines() {
        assert_eq!(
            format_trigger_line(&RunTrigger {
                kind: "run".into(),
                name: None,
                run_id: "run-1234".into(),
                outcome: "failed".into(),
            }),
            "Started after run run-1234 failed"
        );
        assert_eq!(
            format_trigger_line(&RunTrigger {
                kind: "run".into(),
                name: None,
                run_id: "run-5678".into(),
                outcome: "done".into(),
            }),
            "Started after run run-5678 succeeded"
        );
    }

    #[test]
    fn formats_rfc3339_timestamps_in_local_time() {
        let now = Local.with_ymd_and_hms(2026, 12, 4, 8, 30, 0).unwrap();

        // Today with offset
        let today_raw = Local
            .with_ymd_and_hms(2026, 12, 4, 18, 0, 0)
            .unwrap()
            .to_rfc3339();
        assert_eq!(format_timestamp_local(&today_raw, now, true), "Today at 18:00");
        assert_eq!(format_timestamp_local(&today_raw, now, false), "today at 18:00");

        // Tomorrow with fractional seconds
        let tomorrow_local = Local.with_ymd_and_hms(2026, 12, 5, 7, 30, 12).unwrap();
        let tomorrow_frac = tomorrow_local.to_rfc3339_opts(chrono::SecondsFormat::Millis, false);
        assert_eq!(
            format_timestamp_local(&tomorrow_frac, now, true),
            "Tomorrow at 07:30"
        );

        // Future date in UTC (Z)
        let future_local = Local.with_ymd_and_hms(2026, 12, 7, 7, 30, 0).unwrap();
        let future_z = future_local
            .with_timezone(&chrono::Utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        assert_eq!(
            format_timestamp_local(&future_z, now, true),
            "Mon, Dec 7 at 07:30"
        );

        // Non-RFC3339 passthrough
        assert_eq!(
            format_timestamp_local("Mon, Dec 7 at 07:30", now, true),
            "Mon, Dec 7 at 07:30"
        );
    }

    #[test]
    fn resolves_routine_by_id_or_case_insensitive_name() {
        let r1 = Routine {
            id: "rt_1".into(),
            name: "Morning Briefing".into(),
            prompt: "Summarize news".into(),
            agent: "eva".into(),
            schedule: RoutineSchedule {
                kind: "weekdays".into(),
                time: Some("07:30".into()),
                hours: None,
                when: None,
                on: None,
            },
            words: None,
            enabled: true,
            plugins: vec![],
            sites: vec![],
            model: String::new(),
            browser: String::new(),
            send_result: false,
            created_at: None,
            updated_at: None,
            next_run_at: None,
            waits: String::new(),
            after: None,
            last_run: None,
            capabilities: None,
        };
        let found_id = match_routine_by_id_or_name(vec![r1.clone()], "rt_1").unwrap();
        assert_eq!(found_id.id, "rt_1");
        let found_name = match_routine_by_id_or_name(vec![r1.clone()], "morning briefing").unwrap();
        assert_eq!(found_name.id, "rt_1");
        assert!(match_routine_by_id_or_name(vec![r1], "missing").is_err());
    }

    #[test]
    fn truncates_long_names_by_character_count() {
        let exact = "a".repeat(32);
        assert_eq!(truncate_name(&exact, 32), exact);

        let long = "Read https://example.com and tell me in detail";
        let truncated = truncate_name(long, 32);
        assert_eq!(truncated.chars().count(), 32);
        assert!(truncated.ends_with('…'));

        let non_english = "Morgonkoll för åäö-tjänster varje vardagsmorgon";
        let truncated_utf8 = truncate_name(non_english, 32);
        assert_eq!(truncated_utf8.chars().count(), 32);
        assert!(truncated_utf8.ends_with('…'));
    }

    #[test]
    fn formats_table_columns_aligned_by_character_count() {
        let routines = vec![
            Routine {
                id: "rt_1".into(),
                name: "Read https://example.com and tell me in detail".into(),
                prompt: "p".into(),
                agent: "eva".into(),
                schedule: RoutineSchedule {
                    kind: "weekdays".into(),
                    time: Some("07:30".into()),
                    hours: None,
                    when: None,
                    on: None,
                },
                words: None,
                enabled: true,
                plugins: vec![],
                sites: vec![],
                model: String::new(),
                browser: String::new(),
                send_result: false,
                created_at: None,
                updated_at: None,
                next_run_at: Some("Mon, Dec 7 at 07:30".into()),
                waits: String::new(),
                after: None,
                last_run: None,
                capabilities: None,
            },
            Routine {
                id: "rt_2".into(),
                name: "Morgonkoll för åäö-tjänster".into(),
                prompt: "p".into(),
                agent: "eva".into(),
                schedule: RoutineSchedule {
                    kind: "manual".into(),
                    time: None,
                    hours: None,
                    when: None,
                    on: None,
                },
                words: None,
                enabled: false,
                plugins: vec![],
                sites: vec![],
                model: String::new(),
                browser: String::new(),
                send_result: false,
                created_at: None,
                updated_at: None,
                next_run_at: None,
                waits: String::new(),
                after: None,
                last_run: None,
                capabilities: None,
            },
        ];
        let style = Style { color: false };
        let lines = format_routines_table(&routines, &style);
        assert_eq!(lines.len(), 3);
        let when_col = lines[0][..lines[0].find("When").unwrap()].chars().count();
        let next_col = lines[0][..lines[0].find("Next").unwrap()].chars().count();
        let last_col = lines[0][..lines[0].find("Last").unwrap()].chars().count();

        let r1_when = lines[1][..lines[1].find("Weekdays").unwrap()].chars().count();
        let r1_next = lines[1][..lines[1].find("Mon, Dec 7").unwrap()].chars().count();
        let r1_last = lines[1][..lines[1].find("never").unwrap()].chars().count();
        assert_eq!((r1_when, r1_next, r1_last), (when_col, next_col, last_col));

        let r2_when = lines[2][..lines[2].find("Manual").unwrap()].chars().count();
        let r2_next = lines[2][..lines[2].find("off").unwrap()].chars().count();
        let r2_last = lines[2][..lines[2].find("never").unwrap()].chars().count();
        assert_eq!((r2_when, r2_next, r2_last), (when_col, next_col, last_col));
    }

    #[test]
    fn a_finished_run_is_never_green() {
        let color = Style { color: true };
        assert_eq!(style_outcome("done", &color), "finished, not checked");
        let failed = style_outcome("failed", &color);
        assert!(failed.contains("failed") && failed.contains("\x1b["));
    }
}

//! User-defined scheduled routines (`/api/routines/custom`).
//!
//! People can give Eva plain-word requests to carry out on a schedule (see [`days`] for the ones
//! that follow the clock). Every run executes through Eva's own Rust harness (`eva-turns`)
//! regardless of `chat_engine`, with strict unattended safety rules:
//! - No step that needs approval ever runs or waits; it is refused immediately, the model is told
//!   to go on without it, and the refusal is recorded in `refused`.
//! - Only plugin tools the user allowed without asking, from the plugin accounts named on the
//!   routine, may run.
//! - Private/local web addresses stay refused and external text is treated as data.
//! - Completed answers (with `tools_used`) are stored in one dedicated thread under the routine's
//!   agent so they can be read in Chat like any answer.
//! - Overlaps never pile up (`skipped`), restart leftovers are closed as `interrupted`, late/missed
//!   daily/weekday slots follow the daemon's `late_run_window_mins`, and problem runs emit one
//!   plain notice per failure streak.
//! - The `/api/routines/custom/draft` sentence parser is rule-based (no model call) and currently
//!   supports English only.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::extract::{ConnectInfo, Extension, Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use chrono::{
    DateTime, Datelike, Duration as ChronoDuration, FixedOffset, Local, LocalResult, NaiveDate,
    SecondsFormat, TimeZone, Utc, Weekday,
};
#[cfg(test)]
use chrono::Timelike;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::agent_spaces::{same_desktop, steps};
use crate::config::{EvaConfig, MIN_KEEP_RUNS};
#[cfg(test)]
use crate::config::DEFAULT_KEEP_RUNS;
use crate::db::{now_iso, EvaDb, ToolUsageRecord};
use crate::harness_chat::{
    default_plugin_loader, run_routine_harness_turn_with_plugins, PluginLoader, Reading,
};
use crate::my_chrome::Need;
use crate::routines::{self, SlotAction};

pub(crate) mod abilities;
mod browser;
mod deliver;
pub(crate) mod chain;
pub(crate) mod days;
pub(crate) mod given;
pub(crate) mod spoken;
pub(crate) mod watch;
pub use abilities::{describe as describe_capabilities, RoutineCapabilities, RoutineScope};
pub use browser::Browser;
pub use given::Given;
use given::Start;

/// Maximum character length of a routine name.
pub const MAX_NAME_CHARS: usize = 80;
/// Maximum character length of a routine prompt.
pub const MAX_PROMPT_CHARS: usize = 4_000;
/// Maximum character length of a run summary.
pub const MAX_SUMMARY_CHARS: usize = 300;
/// Minimum character offset before preferring a sentence boundary in a truncated summary.
const MIN_SUMMARY_SENTENCE_CHARS: usize = 120;
/// Maximum words in an automatically generated routine name.
const MAX_AUTO_NAME_WORDS: usize = 5;
/// Maximum characters in an automatically generated routine name.
const MAX_AUTO_NAME_CHARS: usize = 40;
/// Maximum interval in hours for `every_hours` schedules (7 days).
pub const MAX_EVERY_HOURS: u32 = 168;
/// Maximum number of run-triggered starts allowed per routine within a rolling 1-hour window.
pub const MAX_AFTER_RUN_STARTS_PER_HOUR: usize = 6;

// ------------------------------------------------------------------------------------------------
// Clock abstraction (injectable in tests for deterministic scheduling and DST transitions)
// ------------------------------------------------------------------------------------------------

/// Clock and local timezone resolver for custom routine scheduling.
pub trait RoutineClock: Send + Sync {
    /// Current instant in UTC.
    fn now_utc(&self) -> DateTime<Utc>;
    /// Current local time with its fixed UTC offset.
    fn now_local(&self) -> DateTime<FixedOffset>;
    /// Resolve a local calendar date and `(hour, minute)` to a concrete instant with its offset.
    ///
    /// - Unique local time -> that instant.
    /// - Spring-forward gap (local time skipped) -> first valid instant after the gap (never skips
    ///   the day).
    /// - Fall-back overlap (local time occurs twice) -> the earliest occurrence (never runs twice
    ///   for the same day).
    fn resolve_local(&self, date: NaiveDate, hour: u32, minute: u32) -> DateTime<FixedOffset>;
    /// An instant with the UTC offset that this place has then, also after a clock change.
    fn local(&self, at: DateTime<Utc>) -> DateTime<FixedOffset>;
    /// Daemon timezone name (e.g. `"Europe/London"`) or offset (e.g. `"+01:00"`).
    fn timezone_name(&self) -> String;
}

/// Production clock backed by the daemon's local system timezone (`chrono::Local`).
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemLocalClock;

impl RoutineClock for SystemLocalClock {
    fn now_utc(&self) -> DateTime<Utc> {
        Utc::now()
    }

    fn now_local(&self) -> DateTime<FixedOffset> {
        Local::now().fixed_offset()
    }

    fn resolve_local(&self, date: NaiveDate, hour: u32, minute: u32) -> DateTime<FixedOffset> {
        let h = hour.min(23);
        let m = minute.min(59);
        let naive = date
            .and_hms_opt(h, m, 0)
            .unwrap_or_else(|| date.and_hms_opt(0, 0, 0).expect("valid midnight"));
        match Local.from_local_datetime(&naive) {
            LocalResult::Single(dt) => dt.fixed_offset(),
            LocalResult::Ambiguous(earliest, _latest) => earliest.fixed_offset(),
            LocalResult::None => {
                // Spring-forward gap: advance minute by minute until the first valid local instant.
                for step in 1..=180i64 {
                    let cand = naive + ChronoDuration::minutes(step);
                    match Local.from_local_datetime(&cand) {
                        LocalResult::Single(dt) => return dt.fixed_offset(),
                        LocalResult::Ambiguous(earliest, _) => return earliest.fixed_offset(),
                        LocalResult::None => continue,
                    }
                }
                Local::now().fixed_offset()
            }
        }
    }

    fn local(&self, at: DateTime<Utc>) -> DateTime<FixedOffset> {
        at.with_timezone(&Local).fixed_offset()
    }

    fn timezone_name(&self) -> String {
        detect_system_timezone_name()
            .unwrap_or_else(|| self.now_local().offset().to_string())
    }
}

fn detect_system_timezone_name() -> Option<String> {
    if let Ok(tz) = std::env::var("TZ") {
        let trimmed = tz.trim().trim_start_matches(':');
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Ok(text) = std::fs::read_to_string("/etc/timezone") {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Ok(target) = std::fs::read_link("/etc/localtime") {
        let s = target.to_string_lossy();
        if let Some((_, zone)) = s.rsplit_once("zoneinfo/") {
            let zone = zone.trim_matches('/');
            if !zone.is_empty() {
                return Some(zone.to_string());
            }
        }
    }
    None
}

// ------------------------------------------------------------------------------------------------
// Wire types
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleKind {
    Manual,
    Daily,
    Weekdays,
    EveryHours,
    AfterRun,
    /// Chosen days of the week.
    Weekly,
    /// Chosen days of the month.
    Monthly,
    /// One date, then never again.
    Once,
    /// When another routine has finished with a result. `on` is the ID of that routine.
    AfterRoutine,
    /// When a public web page shows something new. `on` is its address, `hours` how often to look.
    PageChanges,
    /// When files arrive or change in a project folder. `on` is the folder.
    NewFiles,
}

impl ScheduleKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ScheduleKind::Manual => "manual",
            ScheduleKind::Daily => "daily",
            ScheduleKind::Weekdays => "weekdays",
            ScheduleKind::EveryHours => "every_hours",
            ScheduleKind::AfterRun => "after_run",
            ScheduleKind::Weekly => "weekly",
            ScheduleKind::Monthly => "monthly",
            ScheduleKind::Once => "once",
            ScheduleKind::AfterRoutine => "after_routine",
            ScheduleKind::PageChanges => "page_changes",
            ScheduleKind::NewFiles => "new_files",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "manual" => Some(ScheduleKind::Manual),
            "daily" => Some(ScheduleKind::Daily),
            "weekdays" => Some(ScheduleKind::Weekdays),
            "every_hours" => Some(ScheduleKind::EveryHours),
            "after_run" => Some(ScheduleKind::AfterRun),
            "weekly" => Some(ScheduleKind::Weekly),
            "monthly" => Some(ScheduleKind::Monthly),
            "once" => Some(ScheduleKind::Once),
            "after_routine" => Some(ScheduleKind::AfterRoutine),
            "page_changes" => Some(ScheduleKind::PageChanges),
            "new_files" => Some(ScheduleKind::NewFiles),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AfterRunWhen {
    Any,
    Failed,
    Done,
}

impl AfterRunWhen {
    pub fn as_str(self) -> &'static str {
        match self {
            AfterRunWhen::Any => "any",
            AfterRunWhen::Failed => "failed",
            AfterRunWhen::Done => "done",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "any" => Some(AfterRunWhen::Any),
            "failed" => Some(AfterRunWhen::Failed),
            "done" => Some(AfterRunWhen::Done),
            _ => None,
        }
    }

    pub fn understood_label(self) -> &'static str {
        match self {
            AfterRunWhen::Any => "After each Work run",
            AfterRunWhen::Failed => "After a Work run fails",
            AfterRunWhen::Done => "After a Work run succeeds",
        }
    }

    pub fn matches_outcome(self, outcome: &str) -> bool {
        match self {
            AfterRunWhen::Any => matches!(outcome, "done" | "failed"),
            AfterRunWhen::Failed => outcome == "failed",
            AfterRunWhen::Done => outcome == "done",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineSchedule {
    pub kind: ScheduleKind,
    /// One time of day or several, see [`days`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub when: Option<AfterRunWhen>,
    /// The days of a weekly, monthly or one-time schedule, see [`days`], or what the other kinds
    /// watch: the ID of a routine, a page or a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
}

/// What started a run that has no time of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineRunTrigger {
    /// `run` for a Workbench run, `routine` for the routine before it, `page` or `files`.
    pub kind: String,
    pub run_id: String,
    /// `"failed"` | `"done"`
    pub outcome: String,
    /// The routine before it, the new line of a page or the new file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl RoutineRunTrigger {
    pub fn run(run_id: impl Into<String>, outcome: impl Into<String>) -> Self {
        Self {
            kind: "run".to_string(),
            run_id: run_id.into(),
            outcome: outcome.into(),
            name: None,
        }
    }
}

/// Wire shape of a custom routine run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomRoutineRun {
    pub id: String,
    pub routine_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_for: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<RoutineRunTrigger>,
    pub started_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// running | done | failed | skipped | missed | interrupted | stopped
    pub outcome: String,
    pub summary: String,
    pub thread_id: String,
    pub tools_used: Vec<ToolUsageRecord>,
    pub refused: Vec<String>,
    /// Whether its answer went to the phone chat, such as `Sent to your phone chat`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub phone: String,
}

/// Wire shape of a run in the cross-routine feed (`GET /api/routines/custom/runs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomRoutineFeedRun {
    #[serde(flatten)]
    pub run: CustomRoutineRun,
    pub routine_name: String,
}

/// Wire shape of a custom routine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomRoutineView {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub agent: String,
    pub schedule: RoutineSchedule,
    pub enabled: bool,
    pub plugins: Vec<String>,
    /// Sites this routine may open and read.
    #[serde(default)]
    pub sites: Vec<String>,
    /// The one model that answers, as `lane:<id>[:<level>]`. Empty follows the order in Models.
    #[serde(default)]
    pub model: String,
    /// Whose browser it reads them in.
    #[serde(default)]
    pub browser: Browser,
    /// The whole answer of a run that started by itself also goes to the phone chat.
    #[serde(default)]
    pub send_result: bool,
    /// Allow only keyless public searches and direct page reads.
    #[serde(default)]
    pub free_search: bool,
    #[serde(default)]
    pub apps_only: bool,
    pub created_at: String,
    pub updated_at: String,
    /// What its schedule waits for, such as `Waits for the sign-in to slack.com`. Empty when it runs.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub waits: String,
    /// A schedule that follows the clock, in the words that Eva uses for it everywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<CustomRoutineRun>,
    /// The routine it starts after.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<chain::After>,
    /// The last result it handed on or was handed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed: Option<chain::Handed>,
    /// What Eva saw last on the page or in the folder it watches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen: Option<watch::Seen>,
    /// Honest note on what this routine can and cannot do (populated by HTTP handlers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<RoutineCapabilities>,
}

/// Draft routine shape returned by `POST /api/routines/custom/draft` (without id and dates).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutineDraftBody {
    pub name: String,
    pub prompt: String,
    pub agent: String,
    pub schedule: RoutineSchedule,
    pub enabled: bool,
    pub plugins: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftResponse {
    pub routine: RoutineDraftBody,
    pub understood: String,
    pub unsure: bool,
    /// The rule in the sentence that no schedule can keep, in the words of the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cannot: Option<String>,
    /// The next three times it would start.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub next: Vec<String>,
    /// Honest note on what this routine can and cannot do, plus warning flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<RoutineCapabilities>,
}

/// Internal DB row for a custom routine.
#[derive(Clone, Debug)]
pub struct CustomRoutineRecord {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub agent: String,
    pub schedule: RoutineSchedule,
    pub enabled: bool,
    pub plugins: Vec<String>,
    pub sites: Vec<String>,
    pub model: String,
    pub browser: Browser,
    pub send_result: bool,
    pub free_search: bool,
    pub apps_only: bool,
    pub thread_id: String,
    pub created_at: String,
    pub updated_at: String,
}

// ------------------------------------------------------------------------------------------------
// SQLite schema & storage
// ------------------------------------------------------------------------------------------------

pub fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS custom_routines (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            prompt TEXT NOT NULL,
            agent TEXT NOT NULL,
            schedule_kind TEXT NOT NULL,
            schedule_time TEXT,
            schedule_hours INTEGER,
            schedule_when TEXT,
            schedule_on TEXT,
            enabled INTEGER NOT NULL DEFAULT 1,
            plugins_json TEXT NOT NULL DEFAULT '[]',
            sites_json TEXT NOT NULL DEFAULT '[]',
            browser TEXT NOT NULL DEFAULT '',
            send_result INTEGER NOT NULL DEFAULT 0,
            free_search INTEGER NOT NULL DEFAULT 0,
            apps_only INTEGER NOT NULL DEFAULT 0,
            thread_id TEXT NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS custom_routine_runs (
            id TEXT PRIMARY KEY,
            routine_id TEXT NOT NULL,
            routine_name TEXT NOT NULL DEFAULT '',
            scheduled_for TEXT,
            slot_key TEXT,
            started_at TEXT NOT NULL,
            finished_at TEXT,
            outcome TEXT NOT NULL,
            summary TEXT NOT NULL DEFAULT '',
            thread_id TEXT NOT NULL DEFAULT '',
            tools_used_json TEXT NOT NULL DEFAULT '[]',
            refused_json TEXT NOT NULL DEFAULT '[]',
            trigger_json TEXT,
            notified_at TEXT,
            phone TEXT NOT NULL DEFAULT '',
            seq INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_custom_runs_routine ON custom_routine_runs(routine_id, seq);
        CREATE INDEX IF NOT EXISTS idx_custom_runs_slot ON custom_routine_runs(routine_id, slot_key);
        CREATE INDEX IF NOT EXISTS idx_custom_runs_seq ON custom_routine_runs(seq DESC);",
    )
    .map_err(|e| format!("custom_routines schema init failed: {e}"))?;
    chain::init_schema(conn)?;
    watch::init_schema(conn)?;
    let _ = conn.execute("ALTER TABLE custom_routines ADD COLUMN schedule_when TEXT", []);
    let _ = conn.execute("ALTER TABLE custom_routines ADD COLUMN schedule_on TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE custom_routines ADD COLUMN sites_json TEXT NOT NULL DEFAULT '[]'",
        [],
    );
    let _ = conn.execute("ALTER TABLE custom_routines ADD COLUMN model TEXT NOT NULL DEFAULT ''", []);
    let _ = conn.execute("ALTER TABLE custom_routines ADD COLUMN browser TEXT NOT NULL DEFAULT ''", []);
    let _ = conn.execute("ALTER TABLE custom_routines ADD COLUMN send_result INTEGER NOT NULL DEFAULT 0", []);
    let _ = conn.execute("ALTER TABLE custom_routines ADD COLUMN apps_only INTEGER NOT NULL DEFAULT 0", []);
    let _ = conn.execute("ALTER TABLE custom_routines ADD COLUMN free_search INTEGER NOT NULL DEFAULT 0", []);
    let _ = conn.execute("ALTER TABLE custom_routine_runs ADD COLUMN trigger_json TEXT", []);
    let _ = conn.execute("ALTER TABLE custom_routine_runs ADD COLUMN phone TEXT NOT NULL DEFAULT ''", []);
    let _ = conn.execute(
        "ALTER TABLE custom_routine_runs ADD COLUMN routine_name TEXT NOT NULL DEFAULT ''",
        [],
    );
    let _ = conn.execute(
        "UPDATE custom_routine_runs
         SET routine_name = COALESCE((SELECT name FROM custom_routines WHERE id = custom_routine_runs.routine_id), '')
         WHERE routine_name = ''",
        [],
    );
    Ok(())
}

fn routine_from_row(r: &rusqlite::Row) -> rusqlite::Result<CustomRoutineRecord> {
    let kind_s: String = r.get(4)?;
    let kind = ScheduleKind::parse(&kind_s).unwrap_or(ScheduleKind::Manual);
    let time: Option<String> = r.get(5)?;
    let hours: Option<i64> = r.get(6)?;
    let when_s: Option<String> = r.get(7)?;
    let plugins_raw: String = r.get(9)?;
    let plugins: Vec<String> = serde_json::from_str(&plugins_raw).unwrap_or_default();
    Ok(CustomRoutineRecord {
        id: r.get(0)?,
        name: r.get(1)?,
        prompt: r.get(2)?,
        agent: r.get(3)?,
        schedule: RoutineSchedule {
            kind,
            time,
            hours: hours.and_then(|h| u32::try_from(h).ok()),
            when: when_s.as_deref().and_then(AfterRunWhen::parse),
            on: r.get(14)?,
        },
        enabled: r.get::<_, i64>(8)? != 0,
        plugins,
        thread_id: r.get(10)?,
        created_at: r.get(11)?,
        updated_at: r.get(12)?,
        sites: serde_json::from_str(&r.get::<_, String>(13)?).unwrap_or_default(),
        model: r.get(15)?,
        browser: Browser::parse(&r.get::<_, String>(16)?),
        send_result: r.get(17)?,
        free_search: r.get(18)?,
        apps_only: r.get(19)?,
    })
}

fn run_from_row(r: &rusqlite::Row) -> rusqlite::Result<CustomRoutineRun> {
    let tools_raw: String = r.get(8)?;
    let refused_raw: String = r.get(9)?;
    let trigger_raw: Option<String> = r.get(10)?;
    Ok(CustomRoutineRun {
        id: r.get(0)?,
        routine_id: r.get(1)?,
        scheduled_for: r.get(2)?,
        trigger: trigger_raw
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok()),
        started_at: r.get(3)?,
        finished_at: r.get(4)?,
        outcome: r.get(5)?,
        summary: r.get(6)?,
        thread_id: r.get(7)?,
        tools_used: serde_json::from_str(&tools_raw).unwrap_or_default(),
        refused: serde_json::from_str(&refused_raw).unwrap_or_default(),
        phone: r.get(11)?,
    })
}

const ROUTINE_COLS: &str = "id, name, prompt, agent, schedule_kind, schedule_time, schedule_hours, schedule_when, enabled, plugins_json, thread_id, created_at, updated_at, sites_json, schedule_on, model, browser, send_result, free_search, apps_only";
const RUN_COLS: &str = "id, routine_id, scheduled_for, started_at, finished_at, outcome, summary, thread_id, tools_used_json, refused_json, trigger_json, phone";

pub fn list_records(db: &EvaDb) -> Result<Vec<CustomRoutineRecord>, String> {
    let conn = db.open_conn()?;
    let sql = format!("SELECT {ROUTINE_COLS} FROM custom_routines ORDER BY created_at ASC, id ASC");
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], routine_from_row)
        .map_err(|e| e.to_string())?
        .flatten()
        .collect();
    Ok(rows)
}

pub fn get_record(db: &EvaDb, id: &str) -> Result<Option<CustomRoutineRecord>, String> {
    let conn = db.open_conn()?;
    let sql = format!("SELECT {ROUTINE_COLS} FROM custom_routines WHERE id = ?1");
    conn.query_row(&sql, params![id], routine_from_row)
        .optional()
        .map_err(|e| e.to_string())
}

pub fn count_records(db: &EvaDb) -> Result<usize, String> {
    let conn = db.open_conn()?;
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM custom_routines", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    Ok(n.max(0) as usize)
}

fn next_run_seq(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT COALESCE(MAX(seq), 0) + 1 FROM custom_routine_runs",
        [],
        |r| r.get(0),
    )
    .unwrap_or(1)
}

fn prune_finished_runs(conn: &Connection, routine_id: &str, keep_runs: usize) {
    let keep = keep_runs.max(MIN_KEEP_RUNS) as i64;
    let _ = conn.execute(
        "DELETE FROM custom_routine_runs
         WHERE routine_id = ?1
           AND outcome != 'running'
           AND seq NOT IN (
               SELECT seq FROM custom_routine_runs
               WHERE routine_id = ?1 AND outcome != 'running'
               ORDER BY seq DESC
               LIMIT ?2
           )",
        params![routine_id, keep],
    );
}

fn insert_run(
    db: &EvaDb,
    run: &CustomRoutineRun,
    routine_name: &str,
    slot_key: Option<&str>,
    keep_runs: usize,
) -> Result<(), String> {
    let conn = db.open_conn()?;
    let tools_json = serde_json::to_string(&run.tools_used).unwrap_or_else(|_| "[]".into());
    let refused_json = serde_json::to_string(&run.refused).unwrap_or_else(|_| "[]".into());
    let trigger_json = run
        .trigger
        .as_ref()
        .and_then(|t| serde_json::to_string(t).ok());
    conn.execute(
        "INSERT INTO custom_routine_runs (id, routine_id, routine_name, scheduled_for, slot_key, started_at, finished_at, outcome, summary, thread_id, tools_used_json, refused_json, trigger_json, notified_at, seq)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,NULL,?14)",
        params![
            run.id,
            run.routine_id,
            routine_name,
            run.scheduled_for,
            slot_key,
            run.started_at,
            run.finished_at,
            run.outcome,
            run.summary,
            run.thread_id,
            tools_json,
            refused_json,
            trigger_json,
            next_run_seq(&conn),
        ],
    )
    .map_err(|e| e.to_string())?;
    prune_finished_runs(&conn, &run.routine_id, keep_runs);
    Ok(())
}

pub fn get_run(db: &EvaDb, id: &str) -> Option<CustomRoutineRun> {
    let conn = db.open_conn().ok()?;
    let sql = format!("SELECT {RUN_COLS} FROM custom_routine_runs WHERE id = ?1");
    conn.query_row(&sql, params![id], run_from_row)
        .optional()
        .ok()
        .flatten()
}

pub fn list_runs(db: &EvaDb, routine_id: &str, limit: usize) -> Vec<CustomRoutineRun> {
    let Ok(conn) = db.open_conn() else {
        return Vec::new();
    };
    let sql = format!(
        "SELECT {RUN_COLS} FROM custom_routine_runs WHERE routine_id = ?1 ORDER BY seq DESC LIMIT ?2"
    );
    let Ok(mut stmt) = conn.prepare(&sql) else {
        return Vec::new();
    };
    stmt.query_map(params![routine_id, limit as i64], run_from_row)
        .map(|it| it.flatten().collect())
        .unwrap_or_default()
}

pub fn list_all_runs(
    db: &EvaDb,
    limit: usize,
    before: Option<&str>,
) -> (Vec<CustomRoutineFeedRun>, bool) {
    let Ok(conn) = db.open_conn() else {
        return (Vec::new(), false);
    };
    let limit = limit.clamp(1, 200);
    let fetch_limit = (limit + 1) as i64;
    let before = before.map(str::trim).filter(|s| !s.is_empty());

    let before_seq: Option<i64> = if let Some(before_id) = before {
        match conn
            .query_row(
                "SELECT seq FROM custom_routine_runs WHERE id = ?1",
                params![before_id],
                |r| r.get(0),
            )
            .optional()
        {
            Ok(Some(seq)) => Some(seq),
            _ => return (Vec::new(), false),
        }
    } else {
        None
    };

    let feed_from_row = |r: &rusqlite::Row| -> rusqlite::Result<CustomRoutineFeedRun> {
        let run = run_from_row(r)?;
        let routine_name: String = r.get(12)?;
        Ok(CustomRoutineFeedRun { run, routine_name })
    };

    let mut rows: Vec<CustomRoutineFeedRun> = if let Some(seq) = before_seq {
        let sql = "SELECT r.id, r.routine_id, r.scheduled_for, r.started_at, r.finished_at, r.outcome,
                          r.summary, r.thread_id, r.tools_used_json, r.refused_json, r.trigger_json, r.phone,
                          COALESCE(NULLIF(r.routine_name, ''), c.name, '')
                   FROM custom_routine_runs r
                   LEFT JOIN custom_routines c ON c.id = r.routine_id
                   WHERE r.seq < ?1
                   ORDER BY r.seq DESC
                   LIMIT ?2";
        let Ok(mut stmt) = conn.prepare(sql) else {
            return (Vec::new(), false);
        };
        stmt.query_map(params![seq, fetch_limit], feed_from_row)
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    } else {
        let sql = "SELECT r.id, r.routine_id, r.scheduled_for, r.started_at, r.finished_at, r.outcome,
                          r.summary, r.thread_id, r.tools_used_json, r.refused_json, r.trigger_json, r.phone,
                          COALESCE(NULLIF(r.routine_name, ''), c.name, '')
                   FROM custom_routine_runs r
                   LEFT JOIN custom_routines c ON c.id = r.routine_id
                   ORDER BY r.seq DESC
                   LIMIT ?1";
        let Ok(mut stmt) = conn.prepare(sql) else {
            return (Vec::new(), false);
        };
        stmt.query_map(params![fetch_limit], feed_from_row)
            .map(|it| it.flatten().collect())
            .unwrap_or_default()
    };

    let more = rows.len() > limit;
    if more {
        rows.truncate(limit);
    }
    (rows, more)
}

pub fn last_run(db: &EvaDb, routine_id: &str, exclude_skips: bool) -> Option<CustomRoutineRun> {
    let conn = db.open_conn().ok()?;
    let sql = format!(
        "SELECT {RUN_COLS} FROM custom_routine_runs WHERE routine_id = ?1 AND (?2 = 0 OR outcome != 'skipped') ORDER BY seq DESC LIMIT 1"
    );
    conn.query_row(&sql, params![routine_id, exclude_skips as i64], run_from_row)
        .optional()
        .ok()
        .flatten()
}

fn slot_has_run(db: &EvaDb, routine_id: &str, slot_key: &str) -> bool {
    db.open_conn()
        .ok()
        .and_then(|c| {
            c.query_row(
                "SELECT 1 FROM custom_routine_runs WHERE routine_id = ?1 AND slot_key = ?2 LIMIT 1",
                params![routine_id, slot_key],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
        })
        .is_some()
}

fn count_recent_starts(db: &EvaDb, routine_id: &str, cutoff_iso: &str) -> usize {
    db.open_conn()
        .ok()
        .and_then(|c| {
            c.query_row(
                "SELECT COUNT(*) FROM custom_routine_runs
                 WHERE routine_id = ?1
                   AND started_at >= ?2
                   AND outcome NOT IN ('skipped', 'missed')",
                params![routine_id, cutoff_iso],
                |r| r.get::<_, i64>(0),
            )
            .ok()
        })
        .map(|n| n.max(0) as usize)
        .unwrap_or(0)
}

fn mark_run_notified_cas(db: &EvaDb, run_id: &str) -> bool {
    let Ok(conn) = db.open_conn() else {
        return false;
    };
    conn.execute(
        "UPDATE custom_routine_runs SET notified_at = ?2 WHERE id = ?1 AND notified_at IS NULL",
        params![run_id, now_iso()],
    )
    .unwrap_or(0)
        > 0
}

/// Boot recovery: any custom routine run left `running` by a restart is closed as `interrupted`
/// and is never restarted on its own. Returns the recovered runs paired with their routine names.
pub fn recover(db: &EvaDb) -> Result<Vec<(CustomRoutineRun, String)>, String> {
    let conn = db.open_conn()?;
    init_schema(&conn)?;
    deliver::recover(&conn);
    let ids: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT id FROM custom_routine_runs WHERE outcome = 'running'")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        rows
    };
    let now = now_iso();
    for id in &ids {
        let _ = conn.execute(
            "UPDATE custom_routine_runs SET outcome = 'interrupted', finished_at = ?2, summary = 'Stopped because Eva restarted while it was running.' WHERE id = ?1 AND outcome = 'running'",
            params![id, now],
        );
    }
    let mut out = Vec::new();
    for id in ids {
        if let Some(run) = get_run(db, &id) {
            let name = get_record(db, &run.routine_id)
                .ok()
                .flatten()
                .map(|r| r.name)
                .unwrap_or_else(|| "Custom routine".to_string());
            out.push((run, name));
        }
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------
// Validation & CRUD
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
pub struct RoutineInput {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub agent: Option<String>,
    pub schedule: Option<RawScheduleInput>,
    /// Omit when editing to keep the routine on or off as it is.
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub plugins: Option<Vec<String>>,
    /// Omit when editing to keep the saved sites.
    #[serde(default)]
    pub sites: Option<Vec<String>>,
    /// Omit when editing to keep the saved model. Empty follows the order in Models.
    #[serde(default)]
    pub model: Option<String>,
    /// Omit when editing to keep the saved choice.
    #[serde(default)]
    pub browser: Option<Browser>,
    /// Omit when editing to keep the saved choice.
    #[serde(default)]
    pub send_result: Option<bool>,
    /// Omit when editing to keep the saved search restriction.
    #[serde(default)]
    pub free_search: Option<bool>,
    pub apps_only: Option<bool>,
    /// A person chose the browser or the phone chat on the computer that runs Eva. Never read from
    /// a request.
    #[serde(skip)]
    pub chosen_here: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RawScheduleInput {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub hours: Option<u32>,
    #[serde(default)]
    pub when: Option<String>,
    #[serde(default)]
    pub on: Option<String>,
}

impl RoutineInput {
    /// A routine without accounts and sites, to check like one from the form.
    pub(crate) fn of(name: &str, prompt: &str, agent: &str, schedule: &RoutineSchedule) -> Self {
        Self {
            name: name.into(),
            prompt: prompt.into(),
            agent: Some(agent.into()),
            schedule: Some(RawScheduleInput {
                kind: schedule.kind.as_str().into(),
                time: schedule.time.clone(),
                hours: schedule.hours,
                when: schedule.when.map(|w| w.as_str().into()),
                on: schedule.on.clone(),
            }),
            enabled: None,
            plugins: None,
            sites: None,
            model: None,
            browser: None,
            send_result: None,
            free_search: None,
            apps_only: None,
            chosen_here: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ValidationError {
    pub field: &'static str,
    pub message: String,
}

impl ValidationError {
    fn new(field: &'static str, msg: impl Into<String>) -> Self {
        Self {
            field,
            message: msg.into(),
        }
    }
}

pub struct ValidatedRoutine {
    pub name: String,
    pub prompt: String,
    pub agent: String,
    pub schedule: RoutineSchedule,
    pub enabled: bool,
    pub plugins: Vec<String>,
    pub sites: Vec<String>,
    /// `None` keeps the model of a saved routine.
    pub model: Option<String>,
    pub browser: Browser,
    /// `None` keeps the choice of a saved routine.
    pub send_result: Option<bool>,
    pub free_search: Option<bool>,
    pub apps_only: Option<bool>,
}

/// Most sites one routine may read.
pub const MAX_SITES: usize = 8;

/// Reduce an address to the public host a routine may read, or `None`.
///
/// Computer names, IP addresses and home network names stay out, so a scheduled run cannot be
/// pointed at a router or a private service.
pub fn site_host(raw: &str) -> Option<String> {
    let text = raw.trim();
    let url = if text.contains("://") {
        url::Url::parse(text).ok()?
    } else {
        url::Url::parse(&format!("https://{text}")).ok()?
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let Some(url::Host::Domain(name)) = url.host() else {
        return None;
    };
    let name = name.trim_end_matches('.').to_ascii_lowercase();
    let last = name.rsplit('.').next()?;
    let private = ["local", "localhost", "internal", "lan", "home", "arpa", "test", "invalid"];
    (name.contains('.') && name.len() <= 253 && !private.contains(&last)).then_some(name)
}

/// Whether a page belongs to one of the allowed hosts. `www` counts as the same site.
pub fn site_allowed(sites: &[String], address: &str) -> bool {
    let bare = |s: &str| s.strip_prefix("www.").unwrap_or(s).to_string();
    site_host(address).is_some_and(|host| sites.iter().any(|s| bare(s) == bare(&host)))
}

/// Parse `"HH:MM"` into `(hour, minute)` and normalized `"HH:MM"`.
pub fn parse_hhmm(raw: &str) -> Option<(u32, u32, String)> {
    let trimmed = raw.trim();
    let (h_s, m_s) = trimmed.split_once(':')?;
    if h_s.is_empty() || h_s.len() > 2 || m_s.len() != 2 {
        return None;
    }
    let h: u32 = h_s.parse().ok()?;
    let m: u32 = m_s.parse().ok()?;
    if h > 23 || m > 59 {
        return None;
    }
    Some((h, m, format!("{h:02}:{m:02}")))
}

pub(crate) const FREE_SEARCH_ONLY: &str =
    "Free search cannot use connected apps, a browser or a page or folder watch. Remove them first.";

pub(crate) const APPS_ONLY: &str =
    "An app briefing reads only selected accounts. Choose a clock schedule or manual start, without browser, search or phone delivery.";

fn check_apps_only(enabled: bool, public: bool, kind: ScheduleKind, sites: &[String], browser: Browser, phone: bool) -> Result<(), &'static str> {
    if enabled && (public || phone || !sites.is_empty() || browser != Browser::Own
        || !matches!(kind, ScheduleKind::Manual | ScheduleKind::Daily | ScheduleKind::Weekdays
            | ScheduleKind::Weekly | ScheduleKind::Monthly | ScheduleKind::EveryHours | ScheduleKind::Once))
    {
        return Err(APPS_ONLY);
    }
    Ok(())
}

fn check_free_search(
    enabled: bool,
    kind: ScheduleKind,
    plugins: &[String],
    sites: &[String],
    browser: Browser,
) -> Result<(), &'static str> {
    if enabled && (!plugins.is_empty() || sites.iter().any(|s| !s.trim().is_empty())
        || browser != Browser::Own || matches!(kind, ScheduleKind::PageChanges | ScheduleKind::NewFiles))
    {
        return Err(FREE_SEARCH_ONLY);
    }
    Ok(())
}

pub fn validate_input(
    db: &EvaDb,
    input: &RoutineInput,
    plugin_loader: Option<&dyn PluginLoader>,
) -> Result<ValidatedRoutine, ValidationError> {
    let name = input.name.trim().to_string();
    let name_len = name.chars().count();
    if name_len == 0 || name_len > MAX_NAME_CHARS {
        return Err(ValidationError::new(
            "name",
            format!("Name must be between 1 and {MAX_NAME_CHARS} characters."),
        ));
    }

    let prompt = input.prompt.trim().to_string();
    let prompt_len = prompt.chars().count();
    if prompt_len == 0 || prompt_len > MAX_PROMPT_CHARS {
        return Err(ValidationError::new(
            "prompt",
            format!("Request must be between 1 and {MAX_PROMPT_CHARS} characters."),
        ));
    }

    let agent = input
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("eva")
        .to_string();
    match db.get_dot(&agent) {
        Ok(Some(dot)) if dot.enabled => {}
        Ok(Some(_)) => return Err(ValidationError::new("agent","Choose an active agent.")),
        _ => {
            return Err(ValidationError::new(
                "agent",
                format!("No agent named '{agent}' exists."),
            ));
        }
    }

    let Some(raw_sched) = input.schedule.as_ref() else {
        return Err(ValidationError::new("schedule", "Choose a schedule."));
    };
    let schedule = validate_schedule(db, raw_sched)?;
    check_apps_only(input.apps_only.unwrap_or_default(), input.free_search.unwrap_or_default(), schedule.kind,
        input.sites.as_deref().unwrap_or_default(), input.browser.unwrap_or_default(), input.send_result.unwrap_or(false))
        .map_err(|why| ValidationError::new("apps_only", why))?;
    check_free_search(
        input.free_search.unwrap_or_default(),
        schedule.kind,
        input.plugins.as_deref().unwrap_or_default(),
        input.sites.as_deref().unwrap_or_default(),
        input.browser.unwrap_or_default(),
    ).map_err(|why| ValidationError::new("free_search", why))?;

    let mut plugins = Vec::new();
    if let Some(raw_plugins) = input.plugins.as_ref() {
        for raw in raw_plugins {
            let id = raw.trim();
            if id.is_empty() {
                return Err(ValidationError::new(
                    "plugins",
                    "Plugin account IDs cannot be blank.",
                ));
            }
            let exists = plugin_loader
                .map(|loader| loader.account_exists(id))
                .unwrap_or(false);
            if !exists {
                return Err(ValidationError::new(
                    "plugins",
                    format!("No plugin account named '{id}' exists."),
                ));
            }
            let account = crate::config::PluginSelection::CatalogOnly(vec![id.to_string()]);
            if plugin_loader.is_some_and(|l| l.list_candidates(&account).iter().any(|c| c.my_chrome)) {
                return Err(ValidationError::new("plugins", eva_plugins::my_chrome::NOT_AN_ACCOUNT));
            }
            if !plugins.iter().any(|p| p == id) {
                plugins.push(id.to_string());
            }
        }
    }

    let prefs = crate::agent_spaces::routine_profile(db,&agent,&plugins)
        .map_err(|e| ValidationError::new("plugins",e))?;
    let mut sites = Vec::new();
    for raw in input.sites.iter().flatten().filter(|s| !s.trim().is_empty()) {
        let Some(host) = site_host(raw) else {
            return Err(ValidationError::new(
                "sites",
                "Use public site names such as news.example.com.",
            ));
        };
        if !sites.contains(&host) {
            sites.push(host);
        }
    }
    if sites.len() > MAX_SITES {
        return Err(ValidationError::new("sites", format!("Choose up to {MAX_SITES} sites.")));
    }
    let browser = browser::check(input, &sites)?;
    if browser == Browser::Own
        && !sites.is_empty()
        && !prefs.is_some_and(|p| p.options.screen != crate::agent_spaces::Screen::Off)
    {
        return Err(ValidationError::new(
            "sites",
            "This agent has no browser yet. Turn on its screen in Agents, then add sites.",
        ));
    }
    Ok(ValidatedRoutine {
        name,
        prompt,
        agent,
        schedule,
        enabled: input.enabled.unwrap_or(true),
        plugins,
        sites,
        model: input.model.as_deref().map(|m| m.trim().to_owned()),
        browser,
        send_result: input.send_result,
        free_search: input.free_search,
        apps_only: input.apps_only,
    })
}

fn validate_schedule(db: &EvaDb, raw_sched: &RawScheduleInput) -> Result<RoutineSchedule, ValidationError> {
    let Some(kind) = ScheduleKind::parse(&raw_sched.kind) else {
        return Err(ValidationError::new(
            "schedule",
            "Schedule kind must be manual, daily, weekdays, weekly, monthly, once, every_hours, after_run, after_routine, page_changes, or new_files.",
        ));
    };

    let has_when = raw_sched
        .when
        .as_deref()
        .is_some_and(|w| !w.trim().is_empty());

    let on = raw_sched.on.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let on = match kind {
        ScheduleKind::Weekly => Some(on.and_then(days::weekly).ok_or_else(|| {
            ValidationError::new("schedule", "Choose at least one day, such as mon or mon,thu. For every second week write mon every 2 weeks.")
        })?),
        ScheduleKind::Monthly => Some(on.and_then(days::monthly).ok_or_else(|| {
            ValidationError::new("schedule", "Choose days of the month, such as 1,15 or first mon or last day.")
        })?),
        ScheduleKind::Once => Some(on.and_then(days::date).map(|d| d.to_string()).ok_or_else(
            || ValidationError::new("schedule", "Choose a date such as 2026-12-24."),
        )?),
        ScheduleKind::AfterRoutine | ScheduleKind::PageChanges | ScheduleKind::NewFiles => {
            Some(watched(db, kind, on.unwrap_or(""))?)
        }
        _ if on.is_some() => {
            return Err(ValidationError::new(
                "schedule",
                "Only weekly, monthly and one-time schedules can set days or a date.",
            ))
        }
        _ => None,
    };
    Ok(match kind {
        ScheduleKind::Manual => {
            if has_when {
                return Err(ValidationError::new(
                    "schedule.when",
                    "Only an after-run schedule can set when.",
                ));
            }
            if raw_sched.time.as_deref().is_some_and(|t| !t.trim().is_empty())
                || raw_sched.hours.is_some()
            {
                return Err(ValidationError::new(
                    "schedule",
                    "A manual schedule cannot also set a time or hours.",
                ));
            }
            RoutineSchedule {
                kind,
                time: None,
                hours: None,
                when: None,
                on: None,
            }
        }
        ScheduleKind::Daily | ScheduleKind::Weekdays | ScheduleKind::Weekly | ScheduleKind::Monthly | ScheduleKind::Once => {
            if has_when {
                return Err(ValidationError::new(
                    "schedule.when",
                    "Only an after-run schedule can set when.",
                ));
            }
            if raw_sched.hours.is_some() {
                return Err(ValidationError::new(
                    "schedule",
                    "This schedule uses a time, not hours.",
                ));
            }
            let Some(raw_time) = raw_sched.time.as_deref() else {
                return Err(ValidationError::new(
                    "schedule",
                    "This schedule needs a time such as 08:00.",
                ));
            };
            let Some(times) = days::times(raw_time) else {
                return Err(ValidationError::new(
                    "schedule",
                    "Time must be in 24-hour HH:MM form, from 00:00 to 23:59. Put a comma between several times.",
                ));
            };
            if times.split(',').count() > 24 {
                return Err(ValidationError::new("schedule", "Choose up to 24 times a day."));
            }
            RoutineSchedule {
                kind,
                time: Some(times),
                hours: None,
                when: None,
                on,
            }
        }
        ScheduleKind::EveryHours => {
            if has_when {
                return Err(ValidationError::new(
                    "schedule.when",
                    "Only an after-run schedule can set when.",
                ));
            }
            if raw_sched.time.as_deref().is_some_and(|t| !t.trim().is_empty()) {
                return Err(ValidationError::new(
                    "schedule",
                    "An every-hours schedule uses hours, not a time of day.",
                ));
            }
            let Some(hours) = raw_sched.hours else {
                return Err(ValidationError::new(
                    "schedule",
                    format!("Set hours between 1 and {MAX_EVERY_HOURS}."),
                ));
            };
            if hours == 0 || hours > MAX_EVERY_HOURS {
                return Err(ValidationError::new(
                    "schedule",
                    format!("Hours must be between 1 and {MAX_EVERY_HOURS}."),
                ));
            }
            RoutineSchedule {
                kind,
                time: None,
                hours: Some(hours),
                when: None,
                on: None,
            }
        }
        ScheduleKind::AfterRun => {
            if raw_sched.time.as_deref().is_some_and(|t| !t.trim().is_empty())
                || raw_sched.hours.is_some()
            {
                return Err(ValidationError::new(
                    "schedule",
                    "An after-run schedule cannot also set a time or hours.",
                ));
            }
            let Some(raw_when) = raw_sched
                .when
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Err(ValidationError::new(
                    "schedule.when",
                    "Choose when to run: any, failed, or done.",
                ));
            };
            let Some(when) = AfterRunWhen::parse(raw_when) else {
                return Err(ValidationError::new(
                    "schedule.when",
                    "When must be any, failed, or done.",
                ));
            };
            RoutineSchedule {
                kind,
                time: None,
                hours: None,
                when: Some(when),
                on: None,
            }
        }
        ScheduleKind::AfterRoutine | ScheduleKind::PageChanges | ScheduleKind::NewFiles => {
            if has_when {
                return Err(ValidationError::new("schedule.when", "Only an after-run schedule can set when."));
            }
            let timed = raw_sched.time.as_deref().is_some_and(|t| !t.trim().is_empty());
            let looks = kind == ScheduleKind::PageChanges;
            if timed || !looks && raw_sched.hours.is_some() {
                return Err(ValidationError::new("schedule", "This schedule cannot also set a time or hours."));
            }
            let hours = looks.then(|| raw_sched.hours.unwrap_or(watch::PAGE_HOURS));
            if hours.is_some_and(|h| h == 0 || h > MAX_EVERY_HOURS) {
                return Err(ValidationError::new(
                    "schedule",
                    format!("Eva can look at a page every 1 to {MAX_EVERY_HOURS} hours."),
                ));
            }
            RoutineSchedule { kind, time: None, hours, when: None, on }
        }
    })
}

/// What a routine watches, in the form that is saved. Whether it is there now is checked by
/// [`can_start`] when the choice is new, so that a routine can still be paused afterwards.
fn watched(db: &EvaDb, kind: ScheduleKind, on: &str) -> Result<String, ValidationError> {
    let bad = |text: &str| Err(ValidationError::new("schedule", text));
    match kind {
        ScheduleKind::PageChanges => watch::address(db, on).map_err(|e| ValidationError::new("schedule", e)),
        ScheduleKind::AfterRoutine if on.is_empty() || on.len() > 64 => bad("Choose the routine that comes before this one."),
        ScheduleKind::NewFiles if on.is_empty() || on.len() > 1_000 => bad("Choose the project folder to watch."),
        _ => Ok(on.to_owned()),
    }
}

/// Check a schedule that was just chosen: a date still ahead, a routine without a circle, or a
/// folder that Eva may look into. The folder gets its real path, and a schedule of every few weeks
/// the day it counts from.
pub(crate) fn can_start(
    db: &EvaDb,
    own: Option<&str>,
    schedule: &mut RoutineSchedule,
    clock: &dyn RoutineClock,
) -> Result<(), String> {
    let before = own.and_then(|id| get_record(db, id).ok().flatten()).map(|saved| saved.schedule);
    days::settle(schedule, before.as_ref(), clock);
    days::still_ahead(schedule, clock)?;
    let on = schedule.on.clone().unwrap_or_default();
    match schedule.kind {
        ScheduleKind::AfterRoutine => chain::check(db, own, &on)?,
        ScheduleKind::NewFiles => schedule.on = Some(watch::folder(db, &on)?.to_string_lossy().into_owned()),
        _ => {}
    }
    Ok(())
}

/// Chats of routines of `agent` in which nothing was written yet.
pub(crate) fn unused_chats(db: &EvaDb, agent: &str) -> HashSet<String> {
    let read = || -> rusqlite::Result<HashSet<String>> {
        let conn = db.open_conn().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut all = conn.prepare(
            "SELECT thread_id FROM custom_routines WHERE agent = ?1 AND thread_id NOT IN (SELECT thread_id FROM messages WHERE dot_id = ?1)",
        )?;
        let chats = all.query_map([agent], |row| row.get(0))?.collect();
        chats
    };
    read().unwrap_or_default()
}

pub fn create_routine(
    db: &EvaDb,
    v: ValidatedRoutine,
    clock: &dyn RoutineClock,
) -> Result<CustomRoutineView, String> {
    let thread = db.create_thread(&v.agent, &v.name)?;
    let _ = db.update_thread_title(&thread.id, &v.name);
    let rec = insert_routine(&db.open_conn()?, thread.id, v, clock)?;
    steps::browser_chosen(db, &rec)?;
    Ok(build_view(db, &rec, clock))
}

/// Accept the same transaction that creates an agent and its routine thread.
pub(crate) fn insert_routine(
    conn: &Connection,
    thread_id: String,
    v: ValidatedRoutine,
    clock: &dyn RoutineClock,
) -> Result<CustomRoutineRecord, String> {
    let apps_only = v.apps_only.unwrap_or_default();
    let free_search = v.free_search.unwrap_or_default();
    check_apps_only(apps_only, free_search, v.schedule.kind, &v.sites, v.browser, v.send_result.unwrap_or(false))?;
    check_free_search(free_search, v.schedule.kind, &v.plugins, &v.sites, v.browser)?;
    let now = clock.now_utc().to_rfc3339_opts(SecondsFormat::Secs, true);
    let rec = CustomRoutineRecord {
        id: Uuid::new_v4().to_string(),
        name: v.name,
        prompt: v.prompt,
        agent: v.agent,
        schedule: v.schedule,
        enabled: v.enabled,
        plugins: v.plugins,
        sites: v.sites,
        model: v.model.unwrap_or_default(),
        browser: v.browser,
        send_result: v.send_result.unwrap_or_default(),
        free_search,
        apps_only,
        thread_id,
        created_at: now.clone(),
        updated_at: now,
    };
    let plugins_json = serde_json::to_string(&rec.plugins).unwrap_or_else(|_| "[]".into());
    let sites_json = serde_json::to_string(&rec.sites).unwrap_or_else(|_| "[]".into());
    conn.execute(
        "INSERT INTO custom_routines (id, name, prompt, agent, schedule_kind, schedule_time, schedule_hours, schedule_when, enabled, plugins_json, thread_id, created_at, updated_at, sites_json, schedule_on, model, browser, send_result, free_search, apps_only)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20)",
        params![
            rec.id,
            rec.name,
            rec.prompt,
            rec.agent,
            rec.schedule.kind.as_str(),
            rec.schedule.time,
            rec.schedule.hours.map(i64::from),
            rec.schedule.when.map(AfterRunWhen::as_str),
            if rec.enabled { 1 } else { 0 },
            plugins_json,
            rec.thread_id,
            rec.created_at,
            rec.updated_at,
            sites_json,
            rec.schedule.on,
            rec.model,
            rec.browser.as_str(),
            rec.send_result,
            rec.free_search,
            rec.apps_only,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(rec)
}

pub fn update_routine(
    db: &EvaDb,
    existing: &CustomRoutineRecord,
    v: ValidatedRoutine,
    clock: &dyn RoutineClock,
) -> Result<CustomRoutineView, String> {
    // Chat edits and copies can keep the saved restriction without a new form field.
    let apps_only = existing.apps_only || v.apps_only.unwrap_or(false);
    let free_search = v.free_search.unwrap_or(existing.free_search);
    check_apps_only(apps_only, free_search, v.schedule.kind, &v.sites, v.browser, v.send_result.unwrap_or(existing.send_result))?;
    check_free_search(free_search, v.schedule.kind, &v.plugins, &v.sites, v.browser)?;
    let thread_id = if existing.agent != v.agent {
        let t = db.create_thread(&v.agent, &v.name)?;
        let _ = db.update_thread_title(&t.id, &v.name);
        t.id
    } else {
        if existing.name != v.name {
            let _ = db.update_thread_title(&existing.thread_id, &v.name);
        }
        existing.thread_id.clone()
    };
    let updated_at = clock.now_utc().to_rfc3339_opts(SecondsFormat::Secs, true);
    let rec = CustomRoutineRecord {
        id: existing.id.clone(),
        name: v.name,
        prompt: v.prompt,
        agent: v.agent,
        schedule: v.schedule,
        enabled: v.enabled,
        plugins: v.plugins,
        sites: v.sites,
        model: v.model.unwrap_or_else(|| existing.model.clone()),
        browser: v.browser,
        send_result: v.send_result.unwrap_or(existing.send_result),
        free_search,
        apps_only,
        thread_id,
        created_at: existing.created_at.clone(),
        updated_at,
    };
    let plugins_json = serde_json::to_string(&rec.plugins).unwrap_or_else(|_| "[]".into());
    let sites_json = serde_json::to_string(&rec.sites).unwrap_or_else(|_| "[]".into());
    let conn = db.open_conn()?;
    conn.execute(
        "UPDATE custom_routines SET name=?2, prompt=?3, agent=?4, schedule_kind=?5, schedule_time=?6, schedule_hours=?7, schedule_when=?8, enabled=?9, plugins_json=?10, thread_id=?11, updated_at=?12, sites_json=?13, schedule_on=?14, model=?15, browser=?16, send_result=?17, free_search=?18, apps_only=?19 WHERE id=?1",
        params![
            rec.id,
            rec.name,
            rec.prompt,
            rec.agent,
            rec.schedule.kind.as_str(),
            rec.schedule.time,
            rec.schedule.hours.map(i64::from),
            rec.schedule.when.map(AfterRunWhen::as_str),
            if rec.enabled { 1 } else { 0 },
            plugins_json,
            rec.thread_id,
            rec.updated_at,
            sites_json,
            rec.schedule.on,
            rec.model,
            rec.browser.as_str(),
            rec.send_result,
            rec.free_search,
            rec.apps_only,
        ],
    )
    .map_err(|e| e.to_string())?;
    if rec.enabled && !existing.enabled {
        // What changed while it was off was never meant to start it.
        watch::forget(&conn, &rec.id);
    }
    steps::browser_chosen(db, &rec)?;
    if existing.agent != rec.agent || existing.sites != rec.sites || existing.browser != rec.browser {
        steps::release(db, &existing.agent, &existing.sites);
    }
    Ok(build_view(db, &rec, clock))
}

/// Let a routine read an account that was connected after it was made. It keeps its place in the
/// schedule.
pub(crate) fn add_account(db: &EvaDb, rec: &CustomRoutineRecord, id: &str, loader: &dyn PluginLoader) -> Result<(), String> {
    let mut plugins = rec.plugins.clone();
    if !plugins.iter().any(|p| p == id) {
        plugins.push(id.to_owned());
    }
    let mut input = RoutineInput::of(&rec.name, &rec.prompt, &rec.agent, &rec.schedule);
    input.plugins = Some(plugins);
    input.free_search = Some(rec.free_search);
    input.apps_only = Some(rec.apps_only);
    let checked = validate_input(db, &input, Some(loader)).map_err(|e| e.message)?;
    set_list(db, "plugins_json", &rec.id, &checked.plugins)
}

pub(crate) fn set_sites(db: &EvaDb, id: &str, sites: &[String]) -> Result<(), String> {
    set_list(db, "sites_json", id, sites)
}

/// End reading in the person's Chrome for one routine. It waits until they choose again.
pub(crate) fn end_chrome(db: &EvaDb, id: &str) -> Result<(), String> {
    let sql = "UPDATE custom_routines SET browser=?2 WHERE id=?1 AND browser='my_chrome'";
    db.open_conn()?.execute(sql, params![id, Browser::Ended.as_str()]).map_err(|e| e.to_string())?;
    let rec = get_record(db, id)?.ok_or("This routine was deleted.")?;
    steps::browser_chosen(db, &rec)
}

fn set_list(db: &EvaDb, column: &'static str, id: &str, list: &[String]) -> Result<(), String> {
    if column == "sites_json" && !list.is_empty() && get_record(db, id)?.is_some_and(|r| r.apps_only) {
        return Err(APPS_ONLY.into());
    }
    let sql = format!("UPDATE custom_routines SET {column}=?2 WHERE id=?1 AND (free_search=0 OR ?2='[]')");
    let list = serde_json::to_string(list).map_err(|e| e.to_string())?;
    match db.open_conn()?.execute(&sql, params![id, list]).map_err(|e| e.to_string())? {
        0 => Err(FREE_SEARCH_ONLY.into()),
        _ => Ok(()),
    }
}

pub fn delete_routine(db: &EvaDb, id: &str) -> Result<bool, String> {
    let _ = stop_custom(id);
    let known = get_record(db, id)?;
    let conn = db.open_conn()?;
    let affected = conn
        .execute("DELETE FROM custom_routines WHERE id = ?1", params![id])
        .map_err(|e| e.to_string())?;
    if affected > 0 {
        let _ = conn.execute(
            "DELETE FROM routine_state WHERE routine = ?1",
            params![routine_state_key(id)],
        );
        chain::forget(&conn, id);
        watch::forget(&conn, id);
        steps::forget_routine(db, id);
        if let Some(rec) = known {
            steps::release(db, &rec.agent, &rec.sites);
        }
    }
    Ok(affected > 0)
}

// ------------------------------------------------------------------------------------------------
// Scheduling math (local time + DST-safe)
// ------------------------------------------------------------------------------------------------

fn is_weekday(date: NaiveDate) -> bool {
    !matches!(date.weekday(), Weekday::Sat | Weekday::Sun)
}

fn make_slot_key(date: NaiveDate, hour: u32, minute: u32) -> String {
    format!("{}-{hour:02}:{minute:02}", date.format("%Y-%m-%d"))
}

fn format_local_rfc3339(dt: DateTime<FixedOffset>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, false)
}

/// What the schedule of this routine waits for, in words. Empty when it runs.
fn waits_for(db: &EvaDb, rec: &CustomRoutineRecord) -> String {
    if !rec.enabled || rec.schedule.kind == ScheduleKind::Manual {
        return String::new();
    }
    steps::waits(&steps::of_routine(db, rec))
}

/// Next scheduled run time (with local offset) for a routine, or `None` for one that is manual,
/// switched off or waiting for the person.
pub fn compute_next_run_at(
    db: &EvaDb,
    rec: &CustomRoutineRecord,
    clock: &dyn RoutineClock,
) -> Option<String> {
    if !rec.enabled || !waits_for(db, rec).is_empty() {
        return None;
    }
    if rec.schedule.kind == ScheduleKind::EveryHours {
        return Some(format_local_rfc3339(clock.local(hours_due(db, rec)?.max(clock.now_utc()))));
    }
    let slots = days::next(clock, &rec.schedule, 2).into_iter();
    slots.filter(|(_, key)| !slot_has_run(db, &rec.id, key)).map(|(at, _)| format_local_rfc3339(at)).next()
}

/// When a routine that runs every few hours started last. A new one counts from when it was made.
pub(crate) fn last_start(db: &EvaDb, rec: &CustomRoutineRecord) -> Option<DateTime<Utc>> {
    let read = |raw: &str| DateTime::parse_from_rfc3339(raw).ok().map(|at| at.with_timezone(&Utc));
    last_run(db, &rec.id, true).and_then(|run| read(&run.started_at)).or_else(|| read(&rec.created_at))
}

fn hours_due(db: &EvaDb, rec: &CustomRoutineRecord) -> Option<DateTime<Utc>> {
    let hours = ChronoDuration::hours(i64::from(rec.schedule.hours?));
    Some(last_start(db, rec)? + hours)
}

pub fn build_view(
    db: &EvaDb,
    rec: &CustomRoutineRecord,
    clock: &dyn RoutineClock,
) -> CustomRoutineView {
    CustomRoutineView {
        id: rec.id.clone(),
        name: rec.name.clone(),
        prompt: rec.prompt.clone(),
        agent: rec.agent.clone(),
        schedule: rec.schedule.clone(),
        enabled: rec.enabled,
        plugins: rec.plugins.clone(),
        sites: rec.sites.clone(),
        model: rec.model.clone(),
        browser: rec.browser,
        send_result: rec.send_result,
        free_search: rec.free_search,
        apps_only: rec.apps_only,
        created_at: rec.created_at.clone(),
        updated_at: rec.updated_at.clone(),
        waits: waits_for(db, rec),
        words: days::words(&rec.schedule),
        next_run_at: compute_next_run_at(db, rec, clock),
        last_run: last_run(db, &rec.id, false),
        after: chain::after(db, rec),
        handed: chain::last(db, rec),
        seen: watch::seen(db, rec),
        capabilities: None,
    }
}

// ------------------------------------------------------------------------------------------------
// Rule-based sentence parser for POST /api/routines/custom/draft (English only)
// ------------------------------------------------------------------------------------------------

/// Parse an English plain-word routine request into a draft routine without calling any model.
///
/// Supported schedule phrases (English only for now):
/// - After a Workbench run: `"after every run"`, `"after each run"`, `"when a run fails"`, `"whenever a run succeeds"`
/// - Daily times: `"every day at 8"`, `"daily at 6:15 pm"`, `"every day at 12am"`, `"at 08:30 every day"`, `"every day at 9 and 17"`
/// - Weekday times: `"each weekday at 7:30"`, `"every weekday at 7:30"`, `"at 18:00 on weekdays"`, `"weekdays at 9am"`
/// - Hourly intervals: `"every 6 hours"`, `"every six hours"`, `"every hour"`, `"twice a day"` (every 12 hours)
/// - Hours of the day: `"every three hours between 9 and 18"`, also on chosen days
/// - Chosen days: `"every Monday at 9"`, `"on Mondays and Thursdays at 17:00"`, `"weekly"` (Monday)
/// - Every few weeks: `"every second week on Friday"`, `"every other Monday"`
/// - Days of a month: `"the first Monday of each month"`, `"on the 1st and the 15th"`, `"at the end of each month"`
/// - One date: `"tomorrow at 3 pm"`, `"on Friday at 15:00"`, `"on 2026-12-24 at 9:00"`
/// - No time: mornings and days start at 08:00, evenings at 18:00 and nights at 21:00
/// - Anything else defaults to `"manual"` with `unsure: true`. A rule that no schedule can keep,
///   such as `"every 90 minutes"`, is named in `cannot`.
pub fn parse_draft(raw_text: &str, clock: &dyn RoutineClock) -> DraftResponse {
    let mut draft = parse_draft_on(raw_text, clock.now_local().date_naive());
    days::settle(&mut draft.routine.schedule, None, clock);
    draft.next = days::upcoming(&draft.routine.schedule, None, clock);
    draft
}

fn parse_draft_on(raw_text: &str, today: NaiveDate) -> DraftResponse {
    let prompt = raw_text.trim().to_string();

    let (found, cannot) = match spoken::read(&prompt, today) {
        spoken::When::Known(schedule, used) => (Some((schedule, used)), None),
        spoken::When::Cannot(rule) => (None, Some(rule)),
        spoken::When::Unsaid => (None, None),
    };
    let unsure = found.is_none();
    let (schedule, understood, stripped_for_name) = match found {
        Some((schedule, used)) => {
            let tokens = tokenize_spans(&prompt);
            let remove: Vec<bool> = (0..tokens.len()).map(|at| used.contains(&at)).collect();
            let words = days::words(&schedule).or_else(|| schedule.when.map(|when| when.understood_label().to_owned()));
            (schedule, words.unwrap_or_default(), remove_token_indices(&prompt, &tokens, &remove))
        }
        None => (
            RoutineSchedule { kind: ScheduleKind::Manual, time: None, hours: None, when: None, on: None },
            "Run only when you start it".to_string(),
            prompt.clone(),
        ),
    };
    let name = extract_routine_name(&stripped_for_name, &prompt);
    let draft_prompt = if unsure {
        prompt.clone()
    } else {
        clean_stripped_prompt(&stripped_for_name, &prompt)
    };

    DraftResponse {
        routine: RoutineDraftBody {
            name,
            prompt: draft_prompt.chars().take(MAX_PROMPT_CHARS).collect(),
            agent: "eva".to_string(),
            schedule,
            enabled: true,
            plugins: Vec::new(),
        },
        understood,
        unsure,
        cannot,
        next: Vec::new(),
        capabilities: None,
    }
}

fn parse_word_number(word: &str) -> Option<u32> {
    match word {
        "one" | "an" | "a" => Some(1),
        "two" => Some(2),
        "three" => Some(3),
        "four" => Some(4),
        "five" => Some(5),
        "six" => Some(6),
        "seven" => Some(7),
        "eight" => Some(8),
        "nine" => Some(9),
        "ten" => Some(10),
        "eleven" => Some(11),
        "twelve" => Some(12),
        "thirteen" => Some(13),
        "fourteen" => Some(14),
        "fifteen" => Some(15),
        "sixteen" => Some(16),
        "seventeen" => Some(17),
        "eighteen" => Some(18),
        "nineteen" => Some(19),
        "twenty" => Some(20),
        "twenty-four" => Some(24),
        "thirty-six" => Some(36),
        "forty-eight" => Some(48),
        _ => word.parse::<u32>().ok(),
    }
}

/// Token with byte span in original string.
#[derive(Clone, Debug)]
struct SpanToken {
    clean: String,
    start: usize,
    end: usize,
}

fn tokenize_spans(text: &str) -> Vec<SpanToken> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let end = i;
        let raw = &text[start..end];
        let lower = raw.to_ascii_lowercase();
        let clean = lower
            .trim_matches(|c: char| matches!(c, ',' | '.' | ';' | '!' | '?' | '(' | ')' | '"'))
            .to_string();
        out.push(SpanToken {
            clean,
            start,
            end,
        });
    }
    out
}

fn remove_token_indices(text: &str, tokens: &[SpanToken], remove: &[bool]) -> String {
    let mut parts = Vec::new();
    for (idx, tok) in tokens.iter().enumerate() {
        if !remove.get(idx).copied().unwrap_or(false) {
            parts.push(&text[tok.start..tok.end]);
        }
    }
    parts.join(" ")
}

/// Try to parse a time starting at `tokens[idx]`. Returns `(hour, minute, tokens_consumed)`.
fn parse_time_at(tokens: &[SpanToken], idx: usize, allow_bare_hour: bool) -> Option<(u32, u32, usize)> {
    let tok = tokens.get(idx)?;
    let s = tok.clean.as_str();
    if s.is_empty() {
        return None;
    }

    // Check attached am/pm suffix (e.g., "12am", "6:15pm", "8am").
    let (core, attached_ampm) = if let Some(rest) = s.strip_suffix("am") {
        (rest, Some(false))
    } else if let Some(rest) = s.strip_suffix("pm") {
        (rest, Some(true))
    } else if let Some(rest) = s.strip_suffix("a.m.") {
        (rest, Some(false))
    } else if let Some(rest) = s.strip_suffix("p.m.") {
        (rest, Some(true))
    } else {
        (s, None)
    };

    let (raw_h, raw_m, has_colon) = if let Some((h_s, m_s)) = core.split_once(':') {
        if h_s.is_empty() || h_s.len() > 2 || m_s.len() != 2 {
            return None;
        }
        let h: u32 = h_s.parse().ok()?;
        let m: u32 = m_s.parse().ok()?;
        if m > 59 {
            return None;
        }
        (h, m, true)
    } else {
        if !allow_bare_hour && attached_ampm.is_none() {
            // Check if next token is am/pm.
            let next_is_ampm = tokens
                .get(idx + 1)
                .is_some_and(|n| matches!(n.clean.as_str(), "am" | "pm" | "a.m." | "p.m."));
            if !next_is_ampm {
                return None;
            }
        }
        let h: u32 = core.parse().ok()?;
        (h, 0, false)
    };

    let (ampm, consumed) = if let Some(is_pm) = attached_ampm {
        (Some(is_pm), 1)
    } else if let Some(next) = tokens.get(idx + 1) {
        match next.clean.as_str() {
            "am" | "a.m." => (Some(false), 2),
            "pm" | "p.m." => (Some(true), 2),
            _ => (None, 1),
        }
    } else {
        (None, 1)
    };

    let hour = match ampm {
        Some(false) => {
            // AM: 1..=12
            if raw_h == 0 || raw_h > 12 {
                return None;
            }
            if raw_h == 12 { 0 } else { raw_h }
        }
        Some(true) => {
            // PM: 1..=12
            if raw_h == 0 || raw_h > 12 {
                return None;
            }
            if raw_h == 12 { 12 } else { raw_h + 12 }
        }
        None => {
            if raw_h > 23 {
                return None;
            }
            if !has_colon && !allow_bare_hour {
                return None;
            }
            raw_h
        }
    };

    Some((hour, raw_m, consumed))
}

fn parse_after_run_from_tokens(tokens: &[SpanToken]) -> Option<(AfterRunWhen, Vec<usize>)> {
    for i in 0..tokens.len() {
        let opener = tokens[i].clean.as_str();
        if !matches!(opener, "when" | "whenever" | "after" | "if" | "on") {
            continue;
        }
        let mut cur = i + 1;
        let mut idxs = vec![i];

        // Optional determiner: "a", "an", "any", "each", "every", "the"
        let det = tokens.get(cur).map(|t| t.clean.as_str());
        if matches!(det, Some("a" | "an" | "any" | "each" | "every" | "the")) {
            idxs.push(cur);
            cur += 1;
        }

        // Optional qualifier: "workbench", "wb"
        if matches!(
            tokens.get(cur).map(|t| t.clean.as_str()),
            Some("workbench" | "wb")
        ) {
            idxs.push(cur);
            cur += 1;
        }

        // Optional outcome adjective before "run": "failed", "blocked", "completed", "successful", "finished"
        let pre_adj = match tokens.get(cur).map(|t| t.clean.as_str()) {
            Some("failed" | "failing" | "blocked") => {
                idxs.push(cur);
                cur += 1;
                Some(AfterRunWhen::Failed)
            }
            Some("successful" | "succeeded" | "completed" | "passing" | "passed") => {
                idxs.push(cur);
                cur += 1;
                Some(AfterRunWhen::Done)
            }
            Some("finished") => {
                idxs.push(cur);
                cur += 1;
                Some(AfterRunWhen::Any)
            }
            _ => None,
        };

        // Optional qualifier after adjective: "workbench", "wb"
        if matches!(
            tokens.get(cur).map(|t| t.clean.as_str()),
            Some("workbench" | "wb")
        ) {
            idxs.push(cur);
            cur += 1;
        }

        if tokens.get(cur).map(|t| t.clean.as_str()) != Some("run") {
            continue;
        }
        idxs.push(cur);
        cur += 1;

        // Check for an outcome verb/phrase after "run".
        let next1 = tokens.get(cur).map(|t| t.clean.as_str());
        let next2 = tokens.get(cur + 1).map(|t| t.clean.as_str());
        let post_when = match (next1, next2) {
            (Some("fails" | "failed" | "fail" | "errors" | "errored" | "blocked"), _) => {
                idxs.push(cur);
                Some(AfterRunWhen::Failed)
            }
            (Some("is" | "gets" | "was"), Some("blocked" | "failed")) => {
                idxs.push(cur);
                idxs.push(cur + 1);
                Some(AfterRunWhen::Failed)
            }
            (
                Some(
                    "succeeds" | "succeeded" | "succeed" | "passes" | "passed" | "pass"
                    | "completes" | "completed" | "complete",
                ),
                _,
            ) => {
                idxs.push(cur);
                Some(AfterRunWhen::Done)
            }
            (Some("finishes" | "finished" | "finish" | "ends" | "ended" | "end"), _) => {
                idxs.push(cur);
                Some(AfterRunWhen::Any)
            }
            _ => None,
        };

        if let Some(w) = post_when.or(pre_adj) {
            return Some((w, idxs));
        }

        // Bare "after every run", "after each run", "after a run", "after any run", "on each run".
        if matches!(opener, "after" | "on")
            && matches!(det, Some("a" | "an" | "any" | "each" | "every"))
        {
            return Some((AfterRunWhen::Any, idxs));
        }
    }
    None
}

fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn clean_stripped_prompt(stripped: &str, original: &str) -> String {
    let mut rest = stripped.trim();
    loop {
        let trimmed = rest.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, ',' | ':' | ';' | '-' | '–' | '—')
        });
        let lower = trimmed.to_ascii_lowercase();
        let after_connector = if let Some(after) = lower.strip_prefix("then") {
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                Some(&trimmed[4..])
            } else {
                None
            }
        } else if let Some(after) = lower.strip_prefix("and") {
            if after.is_empty() || after.starts_with(char::is_whitespace) {
                Some(&trimmed[3..])
            } else {
                None
            }
        } else {
            None
        };
        if let Some(next) = after_connector {
            rest = next.trim();
        } else {
            rest = trimmed;
            break;
        }
    }
    if rest.is_empty() {
        original.to_string()
    } else {
        capitalize_first(rest)
    }
}

fn normalize_url_host(token: &str) -> Option<String> {
    let lower = token.to_ascii_lowercase();
    let after_scheme = if lower.starts_with("https://") {
        &token[8..]
    } else if lower.starts_with("http://") {
        &token[7..]
    } else if lower.starts_with("www.") {
        token
    } else {
        return None;
    };
    let host_part = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | ')' | ']' | '"' | '\''));
    let host_no_www = if host_part.to_ascii_lowercase().starts_with("www.") {
        let stripped = &host_part[4..];
        if stripped.contains('.') {
            stripped
        } else {
            host_part
        }
    } else {
        host_part
    };
    if host_no_www.is_empty() {
        None
    } else {
        Some(host_no_www.to_string())
    }
}

fn is_joining_word(word: &str) -> bool {
    matches!(word, "and" | "or" | "but" | "then" | "so" | "plus" | "also")
}

fn is_trailing_filler_word(word: &str) -> bool {
    matches!(
        word,
        "and"
            | "or"
            | "but"
            | "in"
            | "the"
            | "me"
            | "for"
            | "of"
            | "to"
            | "a"
            | "an"
            | "on"
            | "at"
            | "by"
            | "with"
            | "from"
            | "into"
            | "about"
            | "as"
            | "that"
            | "which"
            | "then"
            | "so"
            | "my"
            | "our"
            | "your"
            | "their"
            | "its"
            | "this"
            | "these"
            | "those"
    )
}

fn is_meaningful_word(word: &str) -> bool {
    !matches!(
        word,
        "a" | "an"
            | "the"
            | "this"
            | "that"
            | "these"
            | "those"
            | "i"
            | "me"
            | "my"
            | "we"
            | "us"
            | "our"
            | "you"
            | "your"
            | "he"
            | "him"
            | "his"
            | "she"
            | "her"
            | "it"
            | "its"
            | "they"
            | "them"
            | "their"
            | "in"
            | "on"
            | "at"
            | "to"
            | "for"
            | "of"
            | "by"
            | "with"
            | "from"
            | "into"
            | "about"
            | "as"
            | "and"
            | "or"
            | "but"
            | "then"
            | "so"
            | "plus"
            | "also"
            | "if"
            | "is"
            | "are"
            | "was"
            | "were"
            | "be"
            | "been"
            | "being"
            | "do"
            | "does"
            | "did"
            | "just"
            | "please"
            | "very"
            | "really"
    )
}

fn is_dangling_describing_word(word: &str) -> bool {
    matches!(
        word,
        "new"
            | "comprehensive"
            | "open"
            | "recent"
            | "latest"
            | "old"
            | "pending"
            | "current"
            | "active"
            | "unread"
            | "incoming"
            | "outgoing"
            | "missing"
            | "important"
            | "urgent"
            | "critical"
            | "detailed"
            | "complete"
            | "full"
            | "short"
            | "brief"
            | "long"
            | "main"
            | "extra"
            | "other"
            | "next"
            | "last"
            | "first"
            | "daily"
            | "weekly"
            | "monthly"
            | "hourly"
            | "nightly"
            | "all"
            | "some"
            | "every"
            | "each"
            | "any"
    )
}

fn is_adverb_modifier(word: &str) -> bool {
    matches!(
        word,
        "very" | "really" | "quite" | "most" | "more" | "too" | "so" | "super"
    ) || (word.len() > 4
        && word.ends_with("ly")
        && !matches!(
            word,
            "daily" | "weekly" | "monthly" | "hourly" | "nightly" | "reply" | "apply" | "supply"
        ))
}

fn answer_format_clause_len(lower_words: &[String], idx: usize) -> usize {
    let cur = lower_words[idx].as_str();
    let next1 = lower_words.get(idx + 1).map(String::as_str);
    let next2 = lower_words.get(idx + 2).map(String::as_str);

    match (cur, next1, next2) {
        (
            "in",
            Some("one" | "a" | "two" | "three" | "1" | "2" | "3"),
            Some(
                "sentence" | "sentences" | "line" | "lines" | "word" | "words" | "paragraph"
                | "paragraphs" | "bullet" | "bullets",
            ),
        ) => 3,
        ("in", Some("plain"), Some("english")) => 3,
        ("in", Some("bullet"), Some("points" | "form")) => 3,
        (
            "in",
            Some(
                "brief" | "short" | "bullets" | "bullet" | "plain" | "english" | "detail"
                | "summary" | "markdown" | "json" | "table",
            ),
            _,
        ) => 2,
        (
            "as",
            Some("a"),
            Some("list" | "summary" | "table" | "bullet" | "brief" | "short"),
        ) => 3,
        ("as", Some("bullet"), Some("points")) => 3,
        ("as", Some("bullet" | "bullets" | "json" | "markdown" | "plain"), _) => 2,
        ("with", Some("a"), Some("summary" | "list" | "brief" | "short")) => 3,
        ("with", Some("bullet"), Some("points")) => 3,
        ("with", Some("bullet" | "bullets"), _) => 2,
        ("for" | "to" | "tell" | "give" | "send", Some("me" | "us"), _) => 2,
        ("let", Some("me" | "us"), Some("know")) => 3,
        ("let", Some("me" | "us"), _) => 2,
        ("keep", Some("it"), Some("short" | "brief" | "concise")) => 3,
        ("keep", Some("it"), _) => 2,
        ("using", Some("plain"), Some("english")) => 3,
        ("using", Some("bullet"), Some("points")) => 3,
        ("using", Some("bullet" | "bullets" | "plain"), _) => 2,
        ("reply" | "answer" | "respond" | "format", _, _) => 1,
        _ => 0,
    }
}

fn meaningful_word_count(words: &[String]) -> usize {
    words
        .iter()
        .filter(|w| is_meaningful_word(&w.to_ascii_lowercase()))
        .count()
}

fn joined_char_len(words: &[String]) -> usize {
    if words.is_empty() {
        0
    } else {
        words.iter().map(|w| w.chars().count()).sum::<usize>() + words.len() - 1
    }
}

fn extract_routine_name(stripped: &str, original: &str) -> String {
    let pick_words = |src: &str| -> String {
        let raw_tokens: Vec<&str> = src.split_whitespace().collect();
        let cleaned_tokens: Vec<(String, String, bool)> = raw_tokens
            .iter()
            .filter_map(|&raw| {
                let ends_clause = raw
                    .chars()
                    .last()
                    .is_some_and(|c| matches!(c, ',' | ';' | ':' | '—' | '–' | '.' | '!' | '?'));
                let outer_trimmed = raw.trim_matches(|c: char| {
                    matches!(
                        c,
                        ',' | ':' | ';' | '-' | '–' | '—' | '(' | ')' | '"' | '\'' | '.' | '!' | '?'
                    )
                });
                if outer_trimmed.is_empty() {
                    return None;
                }
                let display = normalize_url_host(outer_trimmed)
                    .unwrap_or_else(|| outer_trimmed.to_string());
                let lower = display.to_ascii_lowercase();
                Some((display, lower, ends_clause))
            })
            .collect();

        let lower_words: Vec<String> = cleaned_tokens.iter().map(|(_, l, _)| l.clone()).collect();
        let mut idx: usize = 0;

        while idx < lower_words.len()
            && matches!(
                lower_words[idx].as_str(),
                "then" | "and" | "please" | "to" | "just"
            )
        {
            idx += 1;
        }

        // Trim leading conversational boilerplate ("tell me ...", "let me know ...") when it
        // introduces a format modifier ("in one sentence") or a wh-clause ("what the run was about").
        let lead_prefix_len = match (
            lower_words.get(idx).map(String::as_str),
            lower_words.get(idx + 1).map(String::as_str),
            lower_words.get(idx + 2).map(String::as_str),
        ) {
            (Some("let"), Some("me" | "us"), Some("know")) => 3,
            (Some("tell" | "give" | "send"), Some("me" | "us"), _) => 2,
            _ => 0,
        };
        if lead_prefix_len > 0 {
            let mut after = idx + lead_prefix_len;
            let mut skipped_format = false;
            while after < lower_words.len() {
                let af = answer_format_clause_len(&lower_words, after);
                if af > 0 {
                    after += af;
                    skipped_format = true;
                } else {
                    break;
                }
            }
            let next_is_clause = lower_words.get(after).is_some_and(|w| {
                matches!(
                    w.as_str(),
                    "what" | "why" | "how" | "which" | "where" | "when" | "whether" | "if"
                )
            });
            if after < lower_words.len() && (skipped_format || next_is_clause) {
                idx = after;
            }
        }

        let mut words: Vec<String> = Vec::new();
        let mut char_len: usize = 0;

        while idx < cleaned_tokens.len() {
            let (display, lower, ends_clause) = &cleaned_tokens[idx];

            if !words.is_empty() {
                if is_joining_word(lower) {
                    if meaningful_word_count(&words) >= 2 {
                        break;
                    }
                } else {
                    let af_len = answer_format_clause_len(&lower_words, idx);
                    if af_len > 0 {
                        if meaningful_word_count(&words) >= 2 {
                            break;
                        }
                        idx += af_len;
                        continue;
                    }
                }
            }

            let word_chars = display.chars().count();
            let added = if words.is_empty() {
                word_chars
            } else {
                1 + word_chars
            };

            if !words.is_empty() && char_len + added > MAX_AUTO_NAME_CHARS {
                // If we currently end on a describing word that needs its noun and the noun
                // won't fit with it, drop the describing word (and any preceding adverb modifier)
                // so the noun itself can fit cleanly within the character limit.
                let ends_with_describing = words
                    .last()
                    .is_some_and(|w| is_dangling_describing_word(&w.to_ascii_lowercase()));
                if ends_with_describing {
                    while words
                        .last()
                        .is_some_and(|w| is_dangling_describing_word(&w.to_ascii_lowercase()))
                    {
                        words.pop();
                        while words
                            .last()
                            .is_some_and(|w| is_adverb_modifier(&w.to_ascii_lowercase()))
                        {
                            words.pop();
                        }
                    }
                    char_len = joined_char_len(&words);
                    let retry_added = if words.is_empty() {
                        word_chars
                    } else {
                        1 + word_chars
                    };
                    if char_len + retry_added <= MAX_AUTO_NAME_CHARS {
                        words.push(display.clone());
                        char_len += retry_added;
                        idx += 1;
                        if *ends_clause && meaningful_word_count(&words) >= 2 {
                            break;
                        }
                        continue;
                    }
                }
                break;
            }

            if words.is_empty() && word_chars > MAX_AUTO_NAME_CHARS {
                // Single token exceeds the limit with no word boundary; fall back to next tokens
                // if available, otherwise keep the token whole only if it fits, else empty.
                idx += 1;
                continue;
            }

            words.push(display.clone());
            char_len += added;
            idx += 1;

            let last_lower = lower.as_str();
            let last_needs_noun = is_dangling_describing_word(last_lower);
            let last_is_filler = is_trailing_filler_word(last_lower);

            if *ends_clause && meaningful_word_count(&words) >= 2 && !last_needs_noun {
                break;
            }

            if words.len() >= MAX_AUTO_NAME_WORDS
                && meaningful_word_count(&words) >= 2
                && !last_needs_noun
                && !last_is_filler
            {
                break;
            }
        }

        while words.len() > 1 {
            let last_lower = words
                .last()
                .map(|w| w.to_ascii_lowercase())
                .unwrap_or_default();
            if is_dangling_describing_word(&last_lower) {
                words.pop();
                while words.len() > 1
                    && words
                        .last()
                        .is_some_and(|w| is_adverb_modifier(&w.to_ascii_lowercase()))
                {
                    words.pop();
                }
            } else if is_trailing_filler_word(&last_lower) {
                let keep_predicate_about = last_lower == "about"
                    && words.len() >= 2
                    && matches!(
                        words[words.len() - 2].to_ascii_lowercase().as_str(),
                        "is" | "was" | "are" | "were" | "be" | "been"
                    );
                if keep_predicate_about {
                    break;
                }
                words.pop();
            } else {
                break;
            }
        }

        words.join(" ")
    };

    let candidate = pick_words(stripped);
    let chosen = if candidate.is_empty() {
        pick_words(original)
    } else {
        candidate
    };
    if chosen.is_empty() {
        "New routine".to_string()
    } else {
        capitalize_first(&chosen)
    }
}

// ------------------------------------------------------------------------------------------------
// Runner, concurrency control, timeout, stop & failure-streak notices
// ------------------------------------------------------------------------------------------------

struct ActiveRun {
    run_id: String,
    cancel: Arc<AtomicBool>,
    stop_requested: Arc<AtomicBool>,
}

fn active_registry() -> &'static Mutex<HashMap<String, ActiveRun>> {
    static REG: OnceLock<Mutex<HashMap<String, ActiveRun>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(HashMap::new()))
}

#[allow(dead_code)]
pub fn is_running(routine_id: &str) -> bool {
    active_registry()
        .lock()
        .ok()
        .is_some_and(|r| r.contains_key(routine_id))
}

/// Request cancellation of an active custom routine run. Returns `true` if a run was active.
pub fn stop_custom(routine_id: &str) -> bool {
    let Ok(reg) = active_registry().lock() else {
        return false;
    };
    if let Some(entry) = reg.get(routine_id) {
        entry.stop_requested.store(true, Ordering::SeqCst);
        entry.cancel.store(true, Ordering::SeqCst);
        true
    } else {
        false
    }
}

pub enum StartCustomResult {
    Started {
        run: CustomRoutineRun,
        done: mpsc::Receiver<CustomRoutineRun>,
    },
    AlreadyRunning,
    #[allow(dead_code)]
    Skipped(CustomRoutineRun),
}

pub fn routine_state_key(routine_id: &str) -> String {
    format!("custom:{routine_id}")
}

fn summarize_answer(text: &str) -> String {
    let clean = text.trim();
    if clean.chars().count() <= MAX_SUMMARY_CHARS {
        return clean.to_string();
    }

    let limit = MAX_SUMMARY_CHARS - 1;
    let chars: Vec<(usize, char)> = clean.char_indices().take(limit + 1).collect();
    let limit_byte = chars[limit].0;
    let window = &clean[..limit_byte];

    let mut best_sentence_end: Option<usize> = None;
    for idx in 0..limit {
        let (_, ch) = chars[idx];
        if !matches!(ch, '.' | '!' | '?') {
            continue;
        }
        let mut end_idx = idx + 1;
        while end_idx < limit && matches!(chars[end_idx].1, '"' | '\'' | ')' | ']' | '”' | '’') {
            end_idx += 1;
        }
        if end_idx > MIN_SUMMARY_SENTENCE_CHARS && chars[end_idx].1.is_whitespace() {
            best_sentence_end = Some(chars[end_idx].0);
        }
    }

    if let Some(byte_end) = best_sentence_end {
        return format!("{}…", clean[..byte_end].trim_end());
    }

    let word_cut_byte = if chars[limit].1.is_whitespace() {
        Some(limit_byte)
    } else {
        window
            .char_indices()
            .rev()
            .find(|&(_, c)| c.is_whitespace())
            .map(|(byte_idx, _)| byte_idx)
    };

    if let Some(byte_end) = word_cut_byte {
        let trimmed = clean[..byte_end].trim_end();
        if !trimmed.is_empty() {
            return format!("{trimmed}…");
        }
    }

    format!("{}…", window.trim_end())
}

/// How a refusal starts when a listed website gave no page. It says what the owner can do.
pub(crate) const UNREAD_SITE: &str = "Could not read ";

fn unattended_refusal_prefix(refused_entry: &str) -> String {
    let s = refused_entry.trim();
    // Only a refused step waits for an approval. Every other sentence already gives its reason.
    if !s.starts_with("Refused") && !s.is_empty() {
        return s.to_string();
    }
    if let Some(rest) = s.strip_prefix("Refused to run command `") {
        if let Some((cmd, _)) = rest.split_once('`') {
            let cmd = cmd.trim();
            if !cmd.is_empty() {
                return format!("Could not do this unattended: it needs to run a command ({cmd}).");
            }
        }
        return "Could not do this unattended: it needs to run a command.".to_string();
    }
    if s.starts_with("Refused to run a command") {
        return "Could not do this unattended: it needs to run a command.".to_string();
    }
    if let Some(rest) = s.strip_prefix("Refused to write file `") {
        if let Some((rel, _)) = rest.split_once('`') {
            let rel = rel.trim();
            if !rel.is_empty() {
                return format!("Could not do this unattended: it needs to write a file ({rel}).");
            }
        }
        return "Could not do this unattended: it needs to write a file.".to_string();
    }
    if s.starts_with("Refused to write a file") {
        return "Could not do this unattended: it needs to write a file.".to_string();
    }
    if let Some(rest) = s.strip_prefix("Refused to edit file `") {
        if let Some((rel, _)) = rest.split_once('`') {
            let rel = rel.trim();
            if !rel.is_empty() {
                return format!("Could not do this unattended: it needs to edit a file ({rel}).");
            }
        }
        return "Could not do this unattended: it needs to edit a file.".to_string();
    }
    if s.starts_with("Refused to edit a file") {
        return "Could not do this unattended: it needs to edit a file.".to_string();
    }
    if let Some(rest) = s.strip_prefix("Refused `") {
        if let Some((label, _)) = rest.split_once('`') {
            let label = label.trim();
            if !label.is_empty() {
                return format!("Could not do this unattended: it needs approval for {label}.");
            }
        }
    }
    if let Some(rest) = s.strip_prefix("Refused ") {
        let action = rest
            .split(" because ")
            .next()
            .unwrap_or(rest)
            .trim()
            .trim_end_matches('.');
        if !action.is_empty() {
            return format!("Could not do this unattended: it needs approval for {action}.");
        }
    }
    "Could not do this unattended: it needs approval for a step.".to_string()
}

pub(crate) fn is_bookkeeping_tool(name: &str) -> bool {
    // A worker can report back even when the requested step was refused.
    matches!(name, "load_tools" | "update_todo" | "ask_user" | "task")
}

/// Whether a step gave the run something to report. Planning and asking do not.
fn any_step_succeeded(tools_used: &[ToolUsageRecord]) -> bool {
    tools_used
        .iter()
        .any(|t| !t.failed && !is_bookkeeping_tool(&t.name))
}

/// True when the turn ran tool steps and every one of them failed (from the recorded tool ledger).
fn all_tool_steps_failed(tools_used: &[ToolUsageRecord]) -> bool {
    let has_substantive = tools_used.iter().any(|t| !is_bookkeeping_tool(&t.name));
    if has_substantive {
        !any_step_succeeded(tools_used)
    } else {
        !tools_used.is_empty() && tools_used.iter().all(|t| t.failed)
    }
}

fn failed_tool_reason(tools_used: &[ToolUsageRecord]) -> String {
    let pick = tools_used
        .iter()
        .find(|t| t.failed && !is_bookkeeping_tool(&t.name) && !t.summary.trim().is_empty())
        .or_else(|| tools_used.iter().find(|t| t.failed && !t.summary.trim().is_empty()));
    let Some(step) = pick else {
        return "Every tool step failed.".to_string();
    };
    let clean = step.summary.trim();
    if clean.ends_with(['.', '!', '?']) {
        clean.to_string()
    } else {
        format!("{clean}.")
    }
}

/// A run in which every step failed did not do its job, whatever the model says about it. The same
/// holds when a listed website gave no page and nothing else worked. Nobody checks the other runs,
/// so `done` is shown as "Finished, not checked".
#[cfg(test)]
fn finished_outcome(tools_used: &[ToolUsageRecord], refused: &[String]) -> &'static str {
    finished_outcome_with_extra(tools_used, refused, false)
}

fn finished_outcome_with_extra(
    tools_used: &[ToolUsageRecord],
    refused: &[String],
    extra_succeeded: bool,
) -> &'static str {
    let any_ok = extra_succeeded || any_step_succeeded(tools_used);
    let unread = refused.iter().any(|r| r.starts_with(UNREAD_SITE));
    if (!any_ok && all_tool_steps_failed(tools_used)) || (unread && !any_ok) {
        "failed"
    } else {
        "done"
    }
}

#[cfg(test)]
fn summarize_done_run(answer: &str, tools_used: &[ToolUsageRecord], refused: &[String]) -> String {
    summarize_done_run_with_extra(answer, tools_used, refused, false)
}

fn summarize_done_run_with_extra(
    answer: &str,
    tools_used: &[ToolUsageRecord],
    refused: &[String],
    extra_succeeded: bool,
) -> String {
    let any_ok = extra_succeeded || any_step_succeeded(tools_used);
    if !refused.is_empty() && !any_ok {
        let unread = refused.iter().find(|r| r.starts_with(UNREAD_SITE));
        let prefix = unattended_refusal_prefix(unread.unwrap_or(&refused[0]));
        let clean_answer = answer.trim();
        if clean_answer.is_empty() {
            summarize_answer(&prefix)
        } else {
            summarize_answer(&format!("{prefix} {clean_answer}"))
        }
    } else if !any_ok && all_tool_steps_failed(tools_used) {
        let prefix = failed_tool_reason(tools_used);
        let clean_answer = answer.trim();
        if clean_answer.is_empty() || clean_answer.starts_with(&prefix) {
            summarize_answer(&prefix)
        } else {
            summarize_answer(&format!("{prefix} {clean_answer}"))
        }
    } else {
        summarize_answer(answer)
    }
}

fn format_timeout_limit(secs: u64) -> String {
    if secs < 120 {
        format!("{} seconds", secs.max(1))
    } else {
        format!("{} minutes", (secs + 59) / 60)
    }
}

#[allow(clippy::too_many_arguments)]
fn finalize_run(
    db: &EvaDb,
    run_id: &str,
    outcome: &str,
    summary: &str,
    tools_used: &[ToolUsageRecord],
    refused: &[String],
    finished_at: &str,
    keep_runs: usize,
) -> Option<CustomRoutineRun> {
    let conn = db.open_conn().ok()?;
    let tools_json = serde_json::to_string(tools_used).unwrap_or_else(|_| "[]".into());
    let refused_json = serde_json::to_string(refused).unwrap_or_else(|_| "[]".into());
    let _ = conn.execute(
        "UPDATE custom_routine_runs
         SET outcome = ?2, finished_at = ?3, summary = ?4, tools_used_json = ?5, refused_json = ?6
         WHERE id = ?1 AND outcome = 'running'",
        params![run_id, outcome, finished_at, summary, tools_json, refused_json],
    );
    let finalized = get_run(db, run_id)?;
    prune_finished_runs(&conn, &finalized.routine_id, keep_runs);
    Some(finalized)
}

/// Emit one plain notice per failure streak (reusing `routines::notify_custom_problem`).
pub fn notify_problem_if_needed(
    cfg: &EvaConfig,
    db: &EvaDb,
    routine_name: &str,
    run: &CustomRoutineRun,
) {
    let key = routine_state_key(&run.routine_id);
    if run.outcome == "done" {
        routines::clear_custom_failure_streak(db, &key);
        return;
    }
    if !matches!(run.outcome.as_str(), "failed" | "interrupted" | "missed") {
        return;
    }
    if !routines::begin_custom_failure_streak(db, &key, &run.started_at) {
        return;
    }
    if !mark_run_notified_cas(db, &run.id) {
        return;
    }
    routines::emit_custom_problem_notice(
        cfg,
        db,
        &key,
        routine_name,
        &run.id,
        &run.outcome,
        &run.summary,
    );
}

/// Start one run of a custom routine through Eva's harness.
///
/// - If `scheduled_for` is `None` (manual start) and a run is already active: returns `AlreadyRunning`.
/// - If `scheduled_for` is `Some` (scheduled start) and a run is already active: records a `skipped`
///   run and returns `Skipped`.
#[allow(clippy::too_many_arguments)]
pub fn start_custom(
    cfg: &Arc<EvaConfig>,
    db: &EvaDb,
    rec: &CustomRoutineRecord,
    scheduled_for: Option<String>,
    slot_key: Option<String>,
    clock: &dyn RoutineClock,
    plugin_loader: Option<Arc<dyn PluginLoader>>,
) -> Result<StartCustomResult, String> {
    start_custom_inner(
        cfg,
        db,
        rec,
        scheduled_for,
        slot_key,
        None,
        None,
        clock,
        plugin_loader,
    )
}

/// Whether a routine that starts by itself has started as often as it may within the last hour.
fn often(db: &EvaDb, rec: &CustomRoutineRecord, now: DateTime<Utc>) -> bool {
    let cutoff = (now - ChronoDuration::hours(1)).to_rfc3339_opts(SecondsFormat::Millis, true);
    count_recent_starts(db, &rec.id, &cutoff) >= MAX_AFTER_RUN_STARTS_PER_HOUR
}

/// A routine writes into its own chat. When the person deleted that chat, it gets a new one.
fn with_chat(db: &EvaDb, rec: &CustomRoutineRecord) -> Result<CustomRoutineRecord, String> {
    let mut rec = rec.clone();
    if db.get_thread(&rec.thread_id)?.is_none() {
        rec.thread_id = db.create_thread(&rec.agent, &rec.name)?.id;
        db.open_conn()?
            .execute("UPDATE custom_routines SET thread_id=?2 WHERE id=?1", params![rec.id, rec.thread_id])
            .map_err(|e| e.to_string())?;
    }
    Ok(rec)
}

#[allow(clippy::too_many_arguments)]
fn start_custom_inner(
    cfg: &Arc<EvaConfig>,
    db: &EvaDb,
    rec: &CustomRoutineRecord,
    scheduled_for: Option<String>,
    slot_key: Option<String>,
    trigger: Option<RoutineRunTrigger>,
    start: Option<Start>,
    clock: &dyn RoutineClock,
    plugin_loader: Option<Arc<dyn PluginLoader>>,
) -> Result<StartCustomResult, String> {
    let rec = &with_chat(db, rec)?;
    let now_utc = clock.now_utc();
    let started_at = now_utc.to_rfc3339_opts(SecondsFormat::Millis, true);
    let is_auto = scheduled_for.is_some() || trigger.is_some();

    let mut reg = active_registry()
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    if reg.contains_key(&rec.id) {
        drop(reg);
        if !is_auto {
            return Ok(StartCustomResult::AlreadyRunning);
        }
        let skipped = CustomRoutineRun {
            id: Uuid::new_v4().to_string(),
            routine_id: rec.id.clone(),
            scheduled_for,
            trigger,
            started_at: started_at.clone(),
            finished_at: Some(started_at),
            outcome: "skipped".to_string(),
            summary: "Skipped because the previous run was still running.".to_string(),
            thread_id: rec.thread_id.clone(),
            tools_used: Vec::new(),
            refused: Vec::new(),
            phone: String::new(),
        };
        insert_run(
            db,
            &skipped,
            &rec.name,
            slot_key.as_deref(),
            cfg.routines.effective_keep_runs(),
        )?;
        return Ok(StartCustomResult::Skipped(skipped));
    }

    if trigger.is_some() {
        if often(db, rec, now_utc) {
            drop(reg);
            let skipped = CustomRoutineRun {
                id: Uuid::new_v4().to_string(),
                routine_id: rec.id.clone(),
                scheduled_for: None,
                trigger,
                started_at: started_at.clone(),
                finished_at: Some(started_at),
                outcome: "skipped".to_string(),
                summary: format!(
                    "Skipped because this routine already started {MAX_AFTER_RUN_STARTS_PER_HOUR} times in the last hour."
                ),
                thread_id: rec.thread_id.clone(),
                tools_used: Vec::new(),
                refused: Vec::new(),
                phone: String::new(),
            };
            insert_run(
                db,
                &skipped,
                &rec.name,
                slot_key.as_deref(),
                cfg.routines.effective_keep_runs(),
            )?;
            return Ok(StartCustomResult::Skipped(skipped));
        }
    }

    let run = CustomRoutineRun {
        id: Uuid::new_v4().to_string(),
        routine_id: rec.id.clone(),
        scheduled_for,
        trigger,
        started_at,
        finished_at: None,
        outcome: "running".to_string(),
        summary: String::new(),
        thread_id: rec.thread_id.clone(),
        tools_used: Vec::new(),
        refused: Vec::new(),
        phone: String::new(),
    };
    insert_run(
        db,
        &run,
        &rec.name,
        slot_key.as_deref(),
        cfg.routines.effective_keep_runs(),
    )?;

    let cancel = Arc::new(AtomicBool::new(false));
    let stop_requested = Arc::new(AtomicBool::new(false));
    reg.insert(
        rec.id.clone(),
        ActiveRun {
            run_id: run.id.clone(),
            cancel: Arc::clone(&cancel),
            stop_requested: Arc::clone(&stop_requested),
        },
    );
    drop(reg);

    let (done_tx, done_rx) = mpsc::channel::<CustomRoutineRun>();
    let (work_tx, work_rx) = mpsc::channel::<Result<crate::harness_chat::RoutineTurnResult, String>>();

    let w_cfg = Arc::clone(cfg);
    let w_db = db.clone();
    let w_rec = rec.clone();
    let Start { text: w_prompt, mut given } =
        start.unwrap_or_else(|| Start { text: chain::request(db, rec, &rec.prompt), given: Given::Nothing });
    // It works with the person's files, also when only their names are known or the person starts it.
    if rec.schedule.kind == ScheduleKind::NewFiles {
        given = Given::Private;
    }
    // What the next routine gets is as private as what this one reads and was given.
    let private = given == Given::Private || chain::reads_private(db, rec);
    let w_run_id = run.id.clone();
    let w_cancel = Arc::clone(&cancel);
    let w_loader = plugin_loader.or_else(|| default_plugin_loader(&w_db.data_dir()));
    let m_loader = w_loader.clone();
    let max_steps = cfg.routines.max_steps.max(1);
    let retry_secs = if is_auto { cfg.routines.retry_after_secs.min(900) } else { 0 };

    std::thread::spawn(move || {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let dot = match w_db.get_dot(&w_rec.agent) {
                Ok(Some(d)) => d,
                Ok(None) => return Err(format!("Agent '{}' no longer exists.", w_rec.agent)),
                Err(e) => return Err(e),
            };
            let turn = |session: &str| {
                run_routine_harness_turn_with_plugins(
                    &w_cfg,
                    &w_db,
                    &dot,
                    &w_rec.thread_id,
                    session,
                    &w_prompt,
                    &w_rec.model,
                    &w_rec.plugins,
                    Reading {
                        sites: &w_rec.sites, chrome: (w_rec.browser != Browser::Own).then_some(&w_rec.id), given,
                        workers_requested: eva_helpers::Directives::parse(&w_rec.prompt).workers,
                        free_search: w_rec.free_search,
                        apps_only: w_rec.apps_only,
                    },
                    max_steps,
                    &w_cancel,
                    w_loader.clone(),
                )
            };
            match turn(&w_run_id) {
                // Routines only read, so a second try after a model or network problem is safe.
                Err(e) if retry_secs > 0 && model_was_unreachable(&e) => {
                    let until = std::time::Instant::now() + Duration::from_secs(retry_secs);
                    while std::time::Instant::now() < until && !w_cancel.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                    if w_cancel.load(Ordering::SeqCst) {
                        return Err(e);
                    }
                    turn(&format!("{w_run_id}-again"))
                        .map_err(|e| format!("{} Eva tried twice.", e.trim_end()))
                }
                result => result,
            }
        }))
        .unwrap_or_else(|_| Err("The routine run crashed unexpectedly.".to_string()));
        let _ = work_tx.send(res);
    });

    let m_cfg = Arc::clone(cfg);
    let m_db = db.clone();
    let m_rec = rec.clone();
    let m_run = run.clone();
    let timeout_secs = cfg.routines.run_timeout_secs.max(1);
    let timeout = Duration::from_secs(timeout_secs + retry_secs);

    std::thread::spawn(move || {
        let timed_out;
        let work_res = match work_rx.recv_timeout(timeout) {
            Ok(r) => {
                timed_out = false;
                Some(r)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                timed_out = false;
                Some(Err("The routine worker stopped unexpectedly.".to_string()))
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                timed_out = true;
                cancel.store(true, Ordering::SeqCst);
                None
            }
        };

        let fin_iso = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
        let mut answer = String::new();
        let (outcome, summary, tools_used, refused) = if timed_out {
            (
                "failed".to_string(),
                format!(
                    "Stopped because it took longer than {}.",
                    format_timeout_limit(timeout_secs)
                ),
                Vec::new(),
                Vec::new(),
            )
        } else {
            match work_res.unwrap_or_else(|| Err("The routine worker stopped.".into())) {
                Ok(res) if res.stopped || stop_requested.load(Ordering::SeqCst) => (
                    "stopped".to_string(),
                    "Stopped by you.".to_string(),
                    res.tools_used,
                    res.refused,
                ),
                Ok(res) if res.hit_max_steps => (
                    "failed".to_string(),
                    format!("Stopped after reaching the {max_steps}-step limit."),
                    res.tools_used,
                    res.refused,
                ),
                Ok(res) => {
                    let summary = summarize_done_run_with_extra(
                        &res.answer,
                        &res.tools_used,
                        &res.refused,
                        res.any_tool_succeeded,
                    );
                    let outcome = finished_outcome_with_extra(
                        &res.tools_used,
                        &res.refused,
                        res.any_tool_succeeded,
                    );
                    answer = res.answer;
                    (outcome.to_string(), summary, res.tools_used, res.refused)
                }
                Err(err) => {
                    if stop_requested.load(Ordering::SeqCst) {
                        (
                            "stopped".to_string(),
                            "Stopped by you.".to_string(),
                            Vec::new(),
                            Vec::new(),
                        )
                    } else {
                        ("failed".to_string(), err, Vec::new(), Vec::new())
                    }
                }
            }
        };

        let final_run = finalize_run(
            &m_db,
            &m_run.id,
            &outcome,
            &summary,
            &tools_used,
            &refused,
            &fin_iso,
            m_cfg.routines.effective_keep_runs(),
        )
        .unwrap_or_else(|| CustomRoutineRun {
            finished_at: Some(fin_iso),
            outcome,
            summary,
            tools_used,
            refused,
            ..m_run.clone()
        });

        chain::hand_on(&m_db, &m_rec, &final_run, &answer, private);
        steps::settle_chrome(&m_db, m_loader.as_deref(), &m_rec);
        if let Some(todo) = steps::after_run(&m_db, &m_rec, &final_run) {
            if let Err(e) = steps::tell(&m_db, &m_rec, &final_run, &todo) {
                eprintln!("custom_routines: could not leave the missing step in the chat: {e}");
            }
        }
        notify_problem_if_needed(&m_cfg, &m_db, &m_rec.name, &final_run);
        let ended_well = final_run.outcome == "done";
        if is_auto && ended_well {
            if let Some(text) = finished_notice(chain::stays_inside(&m_db, &m_rec), &final_run.summary) {
                routines::desktop_notice(&m_cfg, &m_rec.name, &text, &routines::page_of(&m_rec.id));
            }
        }
        let _ = done_tx.send(final_run);

        if timed_out {
            // Wait for the cancelled worker to finish before releasing the concurrency lock.
            let _ = work_rx.recv();
        }
        if let Ok(mut reg) = active_registry().lock() {
            if reg.get(&m_rec.id).is_some_and(|a| a.run_id == m_run.id) {
                reg.remove(&m_rec.id);
            }
        }
        if is_auto && ended_well {
            deliver::send(&m_cfg, &m_db, &m_run, &answer, Utc::now(), || deliver::phone_chat(&m_cfg, &m_db));
        }
    });

    Ok(StartCustomResult::Started { run, done: done_rx })
}

// ------------------------------------------------------------------------------------------------
// Scheduler pass
// ------------------------------------------------------------------------------------------------

/// What the desktop shows when a scheduled run finishes without failing. Nothing when there was
/// nothing to report. Mail and app content stays inside Eva, since a notification can show on a
/// locked screen.
fn finished_notice(stays_inside: bool, summary: &str) -> Option<String> {
    if chain::nothing_to_hand_on(summary) {
        return None;
    }
    if !stays_inside {
        return Some(summary.trim().to_string());
    }
    Some("Finished, not checked. Open Eva to read it.".into())
}

/// The model or its network failed, not the routine itself.
fn model_was_unreachable(error: &str) -> bool {
    error.starts_with("All model lanes failed") || error.contains("failed after output started")
}

fn late_text(secs: i64) -> String {
    let m = secs / 60;
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{} h {} min", m / 60, m % 60)
    }
}

/// Whether the browser this routine reads with is busy with a sign-in by hand.
fn signing_in(db: &EvaDb, rec: &CustomRoutineRecord) -> bool {
    rec.browser == Browser::Own && !rec.sites.is_empty() && db.screens.signing_in(&rec.agent)
}

/// When a time that passed while the routine waited for the person became due: as soon as the last
/// step was done. Only for today or a one-time routine, since the next time covers the others.
fn waited_until(
    rec: &CustomRoutineRecord,
    needs: &[steps::Step],
    slot: DateTime<FixedOffset>,
    saved: DateTime<Utc>,
    clock: &dyn RoutineClock,
) -> Option<DateTime<Utc>> {
    let today = slot.date_naive() == clock.now_local().date_naive();
    let slot = slot.with_timezone(&Utc);
    steps::ready_since(needs).filter(|ready| {
        *ready > slot && slot >= saved && (today || rec.schedule.kind == ScheduleKind::Once)
    })
}

/// Evaluate all enabled custom routines once against `clock` and start due runs or record missed
/// daily/weekday slots. Returns the `done` receivers for any runs started in this tick (useful for
/// deterministic tests).
pub fn tick_custom(
    cfg: &Arc<EvaConfig>,
    db: &EvaDb,
    clock: &dyn RoutineClock,
    plugin_loader: Option<Arc<dyn PluginLoader>>,
) -> Vec<mpsc::Receiver<CustomRoutineRun>> {
    if !cfg.routines.custom_enabled {
        return Vec::new();
    }
    let Ok(routines) = list_records(db) else {
        return Vec::new();
    };
    let now_utc = clock.now_utc();
    let window_mins = cfg.routines.late_run_window_mins;
    let mut started_rxs = Vec::new();
    let saved = plugin_loader.clone().or_else(|| default_plugin_loader(&db.data_dir()));
    steps::connect_apps(db, saved.as_deref(), false);

    for rec in routines {
        // Its page says what is missing, also when it only runs by hand.
        let need = steps::settle_chrome(db, saved.as_deref(), &rec);
        if need.is_none() {
            db.chrome.settled(&rec.id);
        }
        // The others start from a time of the day, and these from something that happens.
        let by_event = matches!(rec.schedule.kind, ScheduleKind::AfterRun | ScheduleKind::AfterRoutine) || watch::watches(&rec);
        if !rec.enabled || by_event || rec.schedule.kind == ScheduleKind::Manual {
            continue;
        }
        if let Some(need) = need {
            browser::tell_once(cfg, db, &rec, need, clock);
        }
        // It starts by itself once the person has done what is missing, and never while they
        // are signing in with the browser it needs.
        let needs = steps::of_routine(db, &rec);
        if !steps::waits(&needs).is_empty() || signing_in(db, &rec) {
            continue;
        }
        match rec.schedule.kind {
            ScheduleKind::Manual
            | ScheduleKind::AfterRun
            | ScheduleKind::AfterRoutine
            | ScheduleKind::PageChanges
            | ScheduleKind::NewFiles => {}
            ScheduleKind::Daily | ScheduleKind::Weekdays | ScheduleKind::Weekly | ScheduleKind::Monthly | ScheduleKind::Once => {
                let Some((slot_local, slot_key)) = days::latest(clock, &rec.schedule) else {
                    continue;
                };
                let slot_utc = slot_local.with_timezone(&Utc);
                // A time that had already passed when the owner last saved or resumed the
                // routine was never due.
                let saved_utc = DateTime::parse_from_rfc3339(&rec.updated_at)
                    .ok()
                    .map(|d| d.with_timezone(&Utc))
                    .unwrap_or(now_utc);
                let has_run = slot_has_run(db, &rec.id, &slot_key);
                let due_utc = waited_until(&rec, &needs, slot_local, saved_utc, clock).unwrap_or(slot_utc);
                match routines::slot_action(now_utc, due_utc, saved_utc, has_run, window_mins) {
                    SlotAction::Nothing => {}
                    SlotAction::Run(_late) => {
                        let scheduled_for = format_local_rfc3339(slot_local);
                        if let Ok(StartCustomResult::Started { done, .. }) = start_custom(
                            cfg,
                            db,
                            &rec,
                            Some(scheduled_for),
                            Some(slot_key),
                            clock,
                            plugin_loader.clone(),
                        ) {
                            started_rxs.push(done);
                        }
                    }
                    SlotAction::Missed(late) => {
                        let scheduled_for = format_local_rfc3339(slot_local);
                        let now_s = now_utc.to_rfc3339_opts(SecondsFormat::Millis, true);
                        let run = CustomRoutineRun {
                            id: Uuid::new_v4().to_string(),
                            routine_id: rec.id.clone(),
                            scheduled_for: Some(scheduled_for),
                            trigger: None,
                            started_at: now_s.clone(),
                            finished_at: Some(now_s),
                            outcome: "missed".to_string(),
                            summary: format!(
                                "Eva was not running at {} and came back {} later, past the {window_mins}-minute window.",
                                slot_key.rsplit('-').next().unwrap_or_default(),
                                late_text(late)
                            ),
                            thread_id: rec.thread_id.clone(),
                            tools_used: Vec::new(),
                            refused: Vec::new(),
                            phone: String::new(),
                        };
                        if insert_run(
                            db,
                            &run,
                            &rec.name,
                            Some(&slot_key),
                            cfg.routines.effective_keep_runs(),
                        )
                        .is_ok()
                        {
                            notify_problem_if_needed(cfg, db, &rec.name, &run);
                        }
                    }
                }
            }
            ScheduleKind::EveryHours => {
                let Some(due_utc) = hours_due(db, &rec) else {
                    continue;
                };
                if now_utc >= due_utc {
                    let scheduled_for = format_local_rfc3339(clock.local(due_utc));
                    if let Ok(StartCustomResult::Started { done, .. }) = start_custom(
                        cfg,
                        db,
                        &rec,
                        Some(scheduled_for),
                        None,
                        clock,
                        plugin_loader.clone(),
                    ) {
                        started_rxs.push(done);
                    }
                }
            }
        }
    }

    started_rxs.extend(chain::tick(cfg, db, clock, plugin_loader.clone()));
    let eyes: Arc<dyn watch::Eyes> = Arc::new(watch::OwnEyes { cfg: Arc::clone(cfg), data: db.data_dir() });
    started_rxs.extend(watch::tick(cfg, db, clock, plugin_loader, &eyes).runs);
    started_rxs
}

// ------------------------------------------------------------------------------------------------
// After-run watcher (triggers `after_run` custom routines when a Workbench run finishes)
// ------------------------------------------------------------------------------------------------

/// Summary of a finished Workbench run taken from the daemon's cached run list (`wb status --json`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinishedWorkbenchRun {
    pub run_id: String,
    /// `"done"` or `"failed"`.
    pub outcome: String,
    /// Plain words for how the run ended (`"Finished"`, `"Failed"`, or `"Blocked"`).
    pub ended_label: String,
    /// One-line task title.
    pub task: String,
    /// Repository or folder name, if known.
    pub repo: Option<String>,
    /// Duration in seconds, if both start and finish timestamps are known.
    pub duration_secs: Option<u64>,
}

/// Read-only source of finished Workbench runs on this machine (injectable in tests).
pub trait RunListSource: Send + Sync {
    /// Returns `Some(runs)` when the run list was read, or `None` if Workbench is unavailable.
    fn finished_runs(&self, cfg: &EvaConfig) -> Option<Vec<FinishedWorkbenchRun>>;
}

/// Production run-list source backed by `runs::snapshot` (`wb status --json`).
#[derive(Clone, Copy, Debug, Default)]
pub struct WbStatusRunSource;

fn parse_finished_wb_run(inst: &serde_json::Value) -> Option<FinishedWorkbenchRun> {
    let run_id = inst["instance_id"].as_str()?.trim();
    if run_id.is_empty() {
        return None;
    }
    let status = inst["status"].as_str().unwrap_or("");
    let (state, _) = crate::runs::state_of(status);
    if !matches!(state, "done" | "failed") {
        return None;
    }
    let ended_label = match status {
        "blocked" => "Blocked",
        _ if state == "failed" => "Failed",
        _ => "Finished",
    };
    let cp = crate::runs::checkpoint(inst);
    let task = crate::runs::title_of(&crate::runs::full_task(inst, &cp));
    let repo = inst["repo"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            cp["config"]["repo_path"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|p| {
                    std::path::Path::new(p)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or(p)
                        .to_string()
                })
        });
    let num_val = |v: &serde_json::Value| -> Option<f64> {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    };
    let duration_secs = match (num_val(&inst["started_at"]), num_val(&inst["updated_at"])) {
        (Some(s), Some(u)) if s > 0.0 && u >= s => Some((u - s).round() as u64),
        _ => None,
    };
    Some(FinishedWorkbenchRun {
        run_id: run_id.to_string(),
        outcome: state.to_string(),
        ended_label: ended_label.to_string(),
        task,
        repo,
        duration_secs,
    })
}

impl RunListSource for WbStatusRunSource {
    fn finished_runs(&self, cfg: &EvaConfig) -> Option<Vec<FinishedWorkbenchRun>> {
        let snap = crate::runs::snapshot(cfg);
        if snap.get("error").is_some() {
            return None;
        }
        let instances = snap["instances"].as_array()?;
        Some(
            instances
                .iter()
                .filter_map(parse_finished_wb_run)
                .collect(),
        )
    }
}

/// Tracks Workbench runs that were already finished when the daemon started so they never trigger
/// `after_run` routines.
#[derive(Debug, Default)]
pub struct RunWatcher {
    initialized: bool,
    seen_at_boot: HashSet<String>,
}

impl RunWatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record all currently-finished Workbench runs as the boot baseline without starting anything.
    pub fn seed(&mut self, cfg: &EvaConfig, source: &dyn RunListSource) {
        if self.initialized {
            return;
        }
        if let Some(runs) = source.finished_runs(cfg) {
            for r in runs {
                self.seen_at_boot.insert(r.run_id);
            }
            self.initialized = true;
        }
    }
}

/// Build the user prompt sent to the model for an `after_run` routine: three or four plain lines
/// about the finished Workbench run followed by the routine's own request.
pub fn format_after_run_prompt(wb_run: &FinishedWorkbenchRun, request: &str) -> String {
    let mut lines = Vec::with_capacity(4);
    lines.push(format!("Task: {}", wb_run.task));
    if let Some(repo) = wb_run
        .repo
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lines.push(format!("Repository: {repo}"));
    }
    lines.push(format!("Ended: {}", wb_run.ended_label));
    if let Some(secs) = wb_run.duration_secs {
        lines.push(format!("Duration: {}", crate::runs::duration_words(secs)));
    }
    format!("{}\n\n{}", lines.join("\n"), request.trim())
}

/// Check the Workbench run list once and start every enabled `after_run` routine whose `when`
/// matches a newly finished run. Enforces boot baseline, durable once-per-run dedupe, overlap
/// skip, and the 6-starts/hour cap.
pub fn tick_after_run(
    cfg: &Arc<EvaConfig>,
    db: &EvaDb,
    watcher: &mut RunWatcher,
    source: &dyn RunListSource,
    clock: &dyn RoutineClock,
    plugin_loader: Option<Arc<dyn PluginLoader>>,
) -> Vec<mpsc::Receiver<CustomRoutineRun>> {
    if !cfg.routines.custom_enabled {
        return Vec::new();
    }
    let Some(finished) = source.finished_runs(cfg) else {
        return Vec::new();
    };
    if !watcher.initialized {
        for r in finished {
            watcher.seen_at_boot.insert(r.run_id);
        }
        watcher.initialized = true;
        return Vec::new();
    }

    let Ok(routines) = list_records(db) else {
        return Vec::new();
    };
    let after_run_routines: Vec<CustomRoutineRecord> = routines
        .into_iter()
        .filter(|r| r.enabled && r.schedule.kind == ScheduleKind::AfterRun)
        .collect();
    if after_run_routines.is_empty() {
        return Vec::new();
    }

    let mut started_rxs = Vec::new();
    for wb_run in &finished {
        if watcher.seen_at_boot.contains(&wb_run.run_id) {
            continue;
        }
        let slot_key = format!("run:{}", wb_run.run_id);
        for rec in &after_run_routines {
            let Some(when) = rec.schedule.when else {
                continue;
            };
            if !when.matches_outcome(&wb_run.outcome) {
                continue;
            }
            if slot_has_run(db, &rec.id, &slot_key) {
                continue;
            }
            let trigger = RoutineRunTrigger::run(&wb_run.run_id, &wb_run.outcome);
            let saved = plugin_loader.clone().or_else(|| default_plugin_loader(&db.data_dir()));
            steps::settle_chrome(db, saved.as_deref(), rec);
            let waits = waits_for(db, rec);
            if !waits.is_empty() {
                // Recorded, so the runs that finish meanwhile do not all start it at once later.
                chain::record_skipped(cfg, db, rec, trigger, &slot_key, format!("{waits}."), clock);
                continue;
            }
            let text = format_after_run_prompt(wb_run, &chain::request(db, rec, &rec.prompt));
            if let Ok(StartCustomResult::Started { done, .. }) = start_custom_inner(
                cfg,
                db,
                rec,
                None,
                Some(slot_key.clone()),
                Some(trigger),
                Some(Start { text, given: Given::Nothing }),
                clock,
                plugin_loader.clone(),
            ) {
                started_rxs.push(done);
            }
        }
    }

    started_rxs
}

// ------------------------------------------------------------------------------------------------
// HTTP routes
// ------------------------------------------------------------------------------------------------

#[derive(Clone)]
pub struct CustomRoutinesState {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
    pub clock: Arc<dyn RoutineClock>,
    pub plugin_loader: Option<Arc<dyn PluginLoader>>,
}

fn bad_field(field: &str, msg: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": msg.into(), "field": field })),
    )
        .into_response()
}

fn json_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

fn owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err(json_err(
            StatusCode::FORBIDDEN,
            "Cloudflare Zero Trust Access header missing or email not allowlisted",
        ))
    }
}

fn effective_plugin_loader(st: &CustomRoutinesState) -> Option<Arc<dyn PluginLoader>> {
    st.plugin_loader
        .clone()
        .or_else(|| default_plugin_loader(&st.db.data_dir()))
}

async fn api_list(State(st): State<CustomRoutinesState>, headers: HeaderMap) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let limit = st.cfg.routines.max_custom;
    let cfg = Arc::clone(&st.cfg);
    let db = st.db.clone();
    let clock = Arc::clone(&st.clock);
    let res = tokio::task::spawn_blocking(move || {
        let checked_at = format_local_rfc3339(clock.now_local());
        let timezone = clock.timezone_name();
        let records = list_records(&db)?;
        let routines: Vec<CustomRoutineView> = records
            .iter()
            .map(|r| build_view(&db, r, clock.as_ref()))
            .collect();
        Ok::<_, String>(json!({
            "checked_at": checked_at,
            "timezone": timezone,
            "limit": limit,
            // Whether a routine could send its answer to a phone chat now.
            "phone_chat": deliver::connected(&cfg, &db),
            "routines": routines,
        }))
    })
    .await;
    match res {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "Could not list routines."),
    }
}

#[derive(Deserialize)]
struct DraftInput {
    // Only the local Chat composer requests a bot suggestion.
    #[serde(default)]
    suggest_owner: bool,
    #[serde(default)]
    free_search: bool,
    #[serde(default)]
    text: String,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    plugins: Option<Vec<String>>,
    #[serde(default)]
    sites: Option<Vec<String>>,
    #[serde(default)]
    browser: Option<Browser>,
    #[serde(default)]
    schedule: Option<RawScheduleInput>,
}

#[derive(Deserialize)]
struct CapabilitiesInput {
    #[serde(default)]
    apps_only: bool,
    #[serde(default)]
    agent: Option<String>,
    #[serde(default)]
    prompt: String,
    #[serde(default)]
    schedule: Option<RawScheduleInput>,
    #[serde(default)]
    plugins: Vec<String>,
    #[serde(default)]
    sites: Vec<String>,
    #[serde(default)]
    browser: Browser,
}

#[derive(Deserialize)]
struct WhenInput {
    #[serde(flatten)]
    schedule: RawScheduleInput,
    /// The saved routine that it would change.
    #[serde(default)]
    id: Option<String>,
}

/// `POST /api/routines/custom/draft` — Rule-based English-only parser (no model call, changes nothing).
async fn api_draft(
    State(st): State<CustomRoutinesState>,
    headers: HeaderMap,
    Json(body): Json<DraftInput>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    if body.text.trim().is_empty() {
        return bad_field("text", "Write what you want this routine to do.");
    }
    let cfg = Arc::clone(&st.cfg);
    let db = st.db.clone();
    let clock = Arc::clone(&st.clock);
    let loader = effective_plugin_loader(&st);
    let res = tokio::task::spawn_blocking(move || {
        let mut draft = parse_draft(&body.text, clock.as_ref());
        let agent = body
            .agent
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&draft.routine.agent);
        let schedule_kind = body
            .schedule
            .as_ref()
            .and_then(|s| ScheduleKind::parse(&s.kind))
            .unwrap_or(draft.routine.schedule.kind);
        let schedule_on = body
            .schedule
            .as_ref()
            .and_then(|s| s.on.as_deref())
            .or(draft.routine.schedule.on.as_deref());
        let plugins = body.plugins.as_deref().unwrap_or(&draft.routine.plugins);
        let sites = body.sites.as_deref().unwrap_or(&[]);
        let browser = body.browser.unwrap_or_default();
        draft.capabilities = Some(describe_capabilities(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent,
                prompt: &draft.routine.prompt,
                schedule_kind,
                schedule_on,
                plugins,
                sites,
                browser,
                new_agent_internet: None,
                new_agent_keeps_signins: None,
            },
            loader.as_deref(),
        ));
        let mut response = json!(draft);
        if body.suggest_owner {
            response["suggestion"] = json!(crate::agent_spaces::schedule::suggest(
                &db, &body.text, &draft.routine.schedule, body.free_search,
            ));
        }
        response
    })
    .await;
    match res {
        Ok(draft) => Json(draft).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "Could not draft routine."),
    }
}

fn app_briefing_capabilities(plugins: &[String]) -> RoutineCapabilities {
    RoutineCapabilities {
        has_folder: false, can_run_commands: false, warning: plugins.is_empty(),
        note: if plugins.is_empty() {
            "Select an account to read before running this briefing."
        } else {
            "Only permitted reads from the selected accounts. No earlier answers, shared notes or other agents."
        }.into(),
    }
}

/// `POST /api/routines/custom/capabilities`: honest note on what a routine with these settings can
/// and cannot do, plus whether its instruction asks for a folder or command it lacks.
async fn api_capabilities(
    State(st): State<CustomRoutinesState>,
    headers: HeaderMap,
    Json(body): Json<CapabilitiesInput>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let cfg = Arc::clone(&st.cfg);
    let db = st.db.clone();
    let loader = effective_plugin_loader(&st);
    let res = tokio::task::spawn_blocking(move || {
        let agent = body
            .agent
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("eva");
        if body.apps_only { return app_briefing_capabilities(&body.plugins); }
        let schedule_kind = body
            .schedule
            .as_ref()
            .and_then(|s| ScheduleKind::parse(&s.kind))
            .unwrap_or(ScheduleKind::Manual);
        let schedule_on = body.schedule.as_ref().and_then(|s| s.on.as_deref());
        describe_capabilities(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent,
                prompt: &body.prompt,
                schedule_kind,
                schedule_on,
                plugins: &body.plugins,
                sites: &body.sites,
                browser: body.browser,
                new_agent_internet: None,
                new_agent_keeps_signins: None,
            },
            loader.as_deref(),
        )
    })
    .await;
    match res {
        Ok(caps) => Json(caps).into_response(),
        Err(_) => json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not inspect routine capabilities.",
        ),
    }
}

/// `POST /api/routines/custom/when`: a schedule that is not saved yet, in words and with the next
/// three times it would start. Changes nothing.
async fn api_when(
    State(st): State<CustomRoutinesState>,
    headers: HeaderMap,
    Json(body): Json<WhenInput>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let saved = match body.id.map(|id| get_record(&st.db, &id)).transpose() {
        Ok(saved) => saved.flatten(),
        Err(e) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    // Nothing but the time is looked at here. Saving checks the rest.
    if matches!(body.schedule.kind.trim(), "after_routine" | "page_changes" | "new_files") {
        return Json(json!({ "next": [] })).into_response();
    }
    let mut schedule = match validate_schedule(&st.db, &body.schedule) {
        Ok(schedule) => schedule,
        Err(e) => return bad_field(e.field, e.message),
    };
    if let Err(e) = days::still_ahead(&schedule, st.clock.as_ref()) {
        return bad_field("schedule", e);
    }
    days::settle(&mut schedule, saved.as_ref().map(|rec| &rec.schedule), st.clock.as_ref());
    let last = saved.as_ref().filter(|_| schedule.kind == ScheduleKind::EveryHours).and_then(|rec| last_start(&st.db, rec));
    Json(json!({
        "schedule": schedule,
        "words": days::words(&schedule),
        "next": days::upcoming(&schedule, last, st.clock.as_ref()),
    }))
    .into_response()
}

async fn api_create(
    State(st): State<CustomRoutinesState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(mut body): Json<RoutineInput>,
) -> Response {
    body.chosen_here = same_desktop(peer, &headers);
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let limit = st.cfg.routines.max_custom;
    let cfg = Arc::clone(&st.cfg);
    let db = st.db.clone();
    let clock = Arc::clone(&st.clock);
    let loader = effective_plugin_loader(&st);
    let res = tokio::task::spawn_blocking(move || {
        let current = count_records(&db).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, None, e))?;
        if current >= limit {
            return Err((
                StatusCode::CONFLICT,
                None,
                format!("You already have {limit} routines, which is the limit."),
            ));
        }
        deliver::may_turn_on(&body, false)?;
        let mut validated = validate_input(&db, &body, loader.as_deref())
            .map_err(|e| (StatusCode::BAD_REQUEST, Some(e.field), e.message))?;
        check_model(&cfg, &db, validated.model.as_deref(), "")?;
        can_start(&db, None, &mut validated.schedule, clock.as_ref())
            .map_err(|e| (StatusCode::BAD_REQUEST, Some("schedule"), e))?;
        let view = create_routine(&db, validated, clock.as_ref())
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, None, e))?;
        let mut view = settled(&db, loader.as_deref(), view, clock.as_ref());
        view.capabilities = Some(if view.apps_only {
            app_briefing_capabilities(&view.plugins)
        } else { describe_capabilities(
            Some(&cfg),
            &db,
            &RoutineScope {
                agent: &view.agent,
                prompt: &view.prompt,
                schedule_kind: view.schedule.kind,
                schedule_on: view.schedule.on.as_deref(),
                plugins: &view.plugins,
                sites: &view.sites,
                browser: view.browser,
                new_agent_internet: None,
                new_agent_keeps_signins: None,
            },
            loader.as_deref(),
        ) });
        db.append_audit(
            &actor,
            "custom_routine_created",
            &format!("id={} name={}", view.id, view.name),
        );
        Ok(view)
    })
    .await;

    match res {
        Ok(Ok(view)) => (StatusCode::CREATED, Json(view)).into_response(),
        Ok(Err((StatusCode::BAD_REQUEST, Some(field), msg))) => bad_field(field, msg),
        Ok(Err((code, _, msg))) => json_err(code, msg),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "Could not create routine."),
    }
}

/// A routine that was just saved, with what the person's Chrome needs for it now.
pub(crate) fn settled(db: &EvaDb, loader: Option<&dyn PluginLoader>, view: CustomRoutineView, clock: &dyn RoutineClock) -> CustomRoutineView {
    match get_record(db, &view.id) {
        Ok(Some(rec)) if rec.browser != Browser::Own => {
            steps::settle_chrome(db, loader, &rec);
            build_view(db, &rec, clock)
        }
        _ => view,
    }
}

type ChangeError = (StatusCode, Option<&'static str>, String);

/// A newly chosen model must be able to answer. One that was saved before may be away for now.
fn check_model(cfg: &EvaConfig, db: &EvaDb, chosen: Option<&str>, before: &str) -> Result<(), ChangeError> {
    match chosen {
        Some(model) if !model.is_empty() && model != before => crate::work_sessions::chosen_lanes(cfg, db, model)
            .map(|_| ())
            .map_err(|e| (StatusCode::BAD_REQUEST, Some("model"), e)),
        _ => Ok(()),
    }
}

/// Save a changed routine, with the same checks from the web page and from another Eva. Another Eva
/// changes no model, so it needs no `cfg`.
pub(crate) fn change(
    cfg: Option<&EvaConfig>,
    db: &EvaDb,
    id: &str,
    mut body: RoutineInput,
    clock: &dyn RoutineClock,
    loader: Option<Arc<dyn PluginLoader>>,
    actor: &str,
) -> Result<CustomRoutineView, ChangeError> {
    let Some(existing) =
        get_record(db, id).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, None, e))?
    else {
        return Err((StatusCode::NOT_FOUND, None, "Routine not found.".to_string()));
    };
    deliver::may_turn_on(&body, existing.send_result)?;
    body.sites.get_or_insert_with(|| existing.sites.clone());
    body.enabled.get_or_insert(existing.enabled);
    body.free_search.get_or_insert(existing.free_search);
    body.apps_only = Some(existing.apps_only || body.apps_only.unwrap_or_default());
    let mut validated = browser::keep(&mut body, &existing)
        .and_then(|()| validate_input(db, &body, loader.as_deref()))
        .map_err(|e| (StatusCode::BAD_REQUEST, Some(e.field), e.message))?;
    if let Some(cfg) = cfg {
        check_model(cfg, db, validated.model.as_deref(), &existing.model)?;
    }
    if validated.schedule != existing.schedule {
        can_start(db, Some(id), &mut validated.schedule, clock)
            .map_err(|e| (StatusCode::BAD_REQUEST, Some("schedule"), e))?;
    }
    let view = update_routine(db, &existing, validated, clock)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, None, e))?;
    let view = settled(db, loader.as_deref(), view, clock);
    db.append_audit(
        actor,
        "custom_routine_updated",
        &format!("id={} name={}", view.id, view.name),
    );
    Ok(view)
}

/// Read the websites of a routine in the browser that the person has just chosen.
pub(crate) fn choose_browser(
    db: &EvaDb,
    have: &CustomRoutineRecord,
    browser: Browser,
    loader: Arc<dyn PluginLoader>,
    actor: &str,
) -> Result<(), String> {
    let mut input = RoutineInput::of(&have.name, &have.prompt, &have.agent, &have.schedule);
    input.plugins = Some(have.plugins.clone());
    (input.browser, input.chosen_here) = (Some(browser), true);
    change(None, db, &have.id, input, &SystemLocalClock, Some(loader), actor).map(|_| ()).map_err(|e| e.2)
}

/// Switch a routine on or off and keep everything else about it.
pub(crate) fn switch(db: &EvaDb, id: &str, on: bool, actor: &str) -> Result<bool, String> {
    let Some(have) = get_record(db, id)? else { return Ok(false) };
    let mut input = RoutineInput::of(&have.name, &have.prompt, &have.agent, &have.schedule);
    input.enabled = Some(on);
    input.plugins = Some(have.plugins);
    let loader = default_plugin_loader(&db.data_dir());
    change(None, db, id, input, &SystemLocalClock, loader, actor).map(|_| true).map_err(|e| e.2)
}

async fn api_update(
    State(st): State<CustomRoutinesState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(mut body): Json<RoutineInput>,
) -> Response {
    body.chosen_here = same_desktop(peer, &headers);
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let cfg = Arc::clone(&st.cfg);
    let db = st.db.clone();
    let clock = Arc::clone(&st.clock);
    let loader = effective_plugin_loader(&st);
    let res = tokio::task::spawn_blocking(move || {
        change(Some(&cfg), &db, &id, body, clock.as_ref(), loader, &actor)
    })
    .await;

    match res {
        Ok(Ok(view)) => Json(view).into_response(),
        Ok(Err((StatusCode::BAD_REQUEST, Some(field), msg))) => bad_field(field, msg),
        Ok(Err((code, _, msg))) => json_err(code, msg),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "Could not update routine."),
    }
}

async fn api_delete(
    State(st): State<CustomRoutinesState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let db = st.db.clone();
    let res = tokio::task::spawn_blocking(move || {
        let deleted = delete_routine(&db, &id)?;
        if deleted {
            db.append_audit(&actor, "custom_routine_deleted", &format!("id={id}"));
        }
        Ok::<bool, String>(deleted)
    })
    .await;
    match res {
        Ok(Ok(true)) => Json(json!({ "ok": true })).into_response(),
        Ok(Ok(false)) => json_err(StatusCode::NOT_FOUND, "Routine not found."),
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, e),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "Could not delete routine."),
    }
}

const SIGNING_IN: &str =
    "The sign-in window of this agent is still open. Finish there, press I've signed in, then try again.";

/// Start a routine now, as Run now does.
pub(crate) fn run_now(
    cfg: &Arc<EvaConfig>,
    db: &EvaDb,
    id: &str,
    clock: &dyn RoutineClock,
    loader: Option<Arc<dyn PluginLoader>>,
    actor: &str,
) -> Result<CustomRoutineRun, (StatusCode, String)> {
    let Some(rec) = get_record(db, id).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
    else {
        return Err((StatusCode::NOT_FOUND, "Routine not found.".to_string()));
    };
    if signing_in(db, &rec) {
        return Err((StatusCode::CONFLICT, SIGNING_IN.to_string()));
    }
    let loader = loader.or_else(|| default_plugin_loader(&db.data_dir()));
    if let Some(need) = steps::settle_chrome(db, loader.as_deref(), &rec) {
        return Err((StatusCode::CONFLICT, format!("This routine waits for {}.", need.waits())));
    }
    match start_custom(cfg, db, &rec, None, None, clock, loader) {
        Ok(StartCustomResult::Started { run, .. }) => {
            db.append_audit(
                actor,
                "custom_routine_run",
                &format!("id={} run={}", rec.id, run.id),
            );
            Ok(run)
        }
        Ok(StartCustomResult::AlreadyRunning) | Ok(StartCustomResult::Skipped(_)) => Err((
            StatusCode::CONFLICT,
            "This routine is already running.".to_string(),
        )),
        Err(e) => Err((StatusCode::INTERNAL_SERVER_ERROR, e)),
    }
}

async fn api_run_now(
    State(st): State<CustomRoutinesState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let cfg = Arc::clone(&st.cfg);
    let db = st.db.clone();
    let clock = Arc::clone(&st.clock);
    let loader = effective_plugin_loader(&st);
    let res = tokio::task::spawn_blocking(move || run_now(&cfg, &db, &id, clock.as_ref(), loader, &actor))
    .await;

    match res {
        Ok(Ok(run)) => (StatusCode::ACCEPTED, Json(json!({ "run": run }))).into_response(),
        Ok(Err((code, msg))) => json_err(code, msg),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "Could not start routine."),
    }
}

async fn api_stop(
    State(st): State<CustomRoutinesState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let actor = match owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(r) => return r,
    };
    let db = st.db.clone();
    let res = tokio::task::spawn_blocking(move || {
        let Some(_rec) = get_record(&db, &id).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
        else {
            return Err((StatusCode::NOT_FOUND, "Routine not found.".to_string()));
        };
        let stopped = stop_custom(&id);
        if stopped {
            db.append_audit(&actor, "custom_routine_stopped", &format!("id={id}"));
        }
        Ok(stopped)
    })
    .await;

    match res {
        Ok(Ok(stopped)) => Json(json!({ "ok": true, "stopped": stopped })).into_response(),
        Ok(Err((code, msg))) => json_err(code, msg),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "Could not stop routine."),
    }
}

#[derive(Deserialize)]
struct RunsQuery {
    #[serde(default = "default_runs_limit")]
    limit: usize,
}
fn default_runs_limit() -> usize {
    20
}

async fn api_runs(
    State(st): State<CustomRoutinesState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<RunsQuery>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let db = st.db.clone();
    let limit = q.limit.clamp(1, 200);
    let res = tokio::task::spawn_blocking(move || {
        let Some(_rec) = get_record(&db, &id).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
        else {
            return Err((StatusCode::NOT_FOUND, "Routine not found.".to_string()));
        };
        Ok(list_runs(&db, &id, limit))
    })
    .await;

    match res {
        Ok(Ok(runs)) => Json(json!({ "runs": runs })).into_response(),
        Ok(Err((code, msg))) => json_err(code, msg),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "Could not list runs."),
    }
}

#[derive(Deserialize)]
struct AllRunsQuery {
    #[serde(default = "default_all_runs_limit")]
    limit: usize,
    #[serde(default)]
    before: Option<String>,
}
fn default_all_runs_limit() -> usize {
    30
}

async fn api_all_runs(
    State(st): State<CustomRoutinesState>,
    headers: HeaderMap,
    Query(q): Query<AllRunsQuery>,
) -> Response {
    if let Err(r) = owner(&st.cfg, &headers) {
        return r;
    }
    let db = st.db.clone();
    let limit = q.limit.clamp(1, 200);
    let before = q.before;
    let res = tokio::task::spawn_blocking(move || list_all_runs(&db, limit, before.as_deref()))
        .await;

    match res {
        Ok((runs, more)) => Json(json!({ "runs": runs, "more": more })).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "Could not list runs."),
    }
}

pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    routes_with_state(CustomRoutinesState {
        cfg,
        db,
        clock: Arc::new(SystemLocalClock),
        plugin_loader: None,
    })
}

pub fn routes_with_state<S: Clone + Send + Sync + 'static>(st: CustomRoutinesState) -> Router<S> {
    Router::new()
        .route("/api/routines/custom", get(api_list).post(api_create))
        .route("/api/routines/custom/draft", post(api_draft))
        .route("/api/routines/custom/capabilities", post(api_capabilities))
        .route("/api/routines/custom/when", post(api_when))
        .route("/api/routines/custom/runs", get(api_all_runs))
        .route(
            "/api/routines/custom/{id}",
            axum::routing::put(api_update).delete(api_delete),
        )
        .route("/api/routines/custom/{id}/run", post(api_run_now))
        .route("/api/routines/custom/{id}/stop", post(api_stop))
        .route("/api/routines/custom/{id}/runs", get(api_runs))
        .with_state(st)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::RwLock;

    mod handing;
    mod dates;
    mod offered;
    mod phone;
    mod waiting;
    mod watching;

    /// Deterministic test clock with programmable DST offset rules.
    struct FakeClock {
        now: RwLock<DateTime<Utc>>,
        tz_name: String,
        /// Maps a local `(date, hour, minute)` to a `LocalResult<DateTime<FixedOffset>>`.
        resolver: Box<dyn Fn(NaiveDate, u32, u32) -> LocalResult<DateTime<FixedOffset>> + Send + Sync>,
        /// Maps a UTC instant to its local FixedOffset.
        utc_offset: Box<dyn Fn(DateTime<Utc>) -> FixedOffset + Send + Sync>,
    }

    impl FakeClock {
        fn fixed(utc: DateTime<Utc>, offset_secs: i32, tz_name: &str) -> Self {
            let offset = FixedOffset::east_opt(offset_secs).unwrap();
            Self {
                now: RwLock::new(utc),
                tz_name: tz_name.to_string(),
                resolver: Box::new(move |d, h, m| {
                    let naive = d.and_hms_opt(h, m, 0).unwrap();
                    offset.from_local_datetime(&naive)
                }),
                utc_offset: Box::new(move |_| offset),
            }
        }

        fn set_utc(&self, utc: DateTime<Utc>) {
            *self.now.write().unwrap() = utc;
        }
    }

    impl RoutineClock for FakeClock {
        fn now_utc(&self) -> DateTime<Utc> {
            *self.now.read().unwrap()
        }

        fn now_local(&self) -> DateTime<FixedOffset> {
            let u = self.now_utc();
            u.with_timezone(&(self.utc_offset)(u))
        }

        fn resolve_local(&self, date: NaiveDate, hour: u32, minute: u32) -> DateTime<FixedOffset> {
            match (self.resolver)(date, hour, minute) {
                LocalResult::Single(dt) => dt,
                LocalResult::Ambiguous(earliest, _latest) => earliest,
                LocalResult::None => {
                    let naive = date.and_hms_opt(hour, minute, 0).unwrap();
                    for step in 1..=180i64 {
                        let cand = naive + ChronoDuration::minutes(step);
                        match (self.resolver)(cand.date(), cand.hour(), cand.minute()) {
                            LocalResult::Single(dt) => return dt,
                            LocalResult::Ambiguous(earliest, _) => return earliest,
                            LocalResult::None => continue,
                        }
                    }
                    self.now_local()
                }
            }
        }

        fn local(&self, at: DateTime<Utc>) -> DateTime<FixedOffset> {
            at.with_timezone(&(self.utc_offset)(at))
        }

        fn timezone_name(&self) -> String {
            self.tz_name.clone()
        }
    }

    fn temp_db() -> (std::path::PathBuf, EvaDb) {
        let dir = std::env::temp_dir().join(format!("eva-cr-test-{}", Uuid::new_v4().simple()));
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        routines::init_schema(&db).unwrap();
        (dir, db)
    }

    #[test]
    fn draft_parser_table() {
        let cases: &[(
            &str,
            ScheduleKind,
            Option<&str>,
            Option<u32>,
            Option<AfterRunWhen>,
            bool,
            &str,
            &str,
            &str,
        )] = &[
            (
                "every day at 8 check the news and summarize",
                ScheduleKind::Daily,
                Some("08:00"),
                None,
                None,
                false,
                "Every day at 08:00",
                "Check the news",
                "Check the news and summarize",
            ),
            (
                "each weekday at 7:30 read these three pages and tell me what changed",
                ScheduleKind::Weekdays,
                Some("07:30"),
                None,
                None,
                false,
                "Weekdays at 07:30",
                "Read these three pages",
                "Read these three pages and tell me what changed",
            ),
            (
                "Every weekday at 7:30 read https://example.com and tell me in one sentence what changed",
                ScheduleKind::Weekdays,
                Some("07:30"),
                None,
                None,
                false,
                "Weekdays at 07:30",
                "Read example.com",
                "Read https://example.com and tell me in one sentence what changed",
            ),
            (
                "at 18:00 on weekdays summarize open pull requests and recent commits",
                ScheduleKind::Weekdays,
                Some("18:00"),
                None,
                None,
                false,
                "Weekdays at 18:00",
                "Summarize open pull requests",
                "Summarize open pull requests and recent commits",
            ),
            (
                "daily at 6:15 pm check build logs",
                ScheduleKind::Daily,
                Some("18:15"),
                None,
                None,
                false,
                "Every day at 18:15",
                "Check build logs",
                "Check build logs",
            ),
            (
                "every day at 12am archive old notes",
                ScheduleKind::Daily,
                Some("00:00"),
                None,
                None,
                false,
                "Every day at 00:00",
                "Archive old notes",
                "Archive old notes",
            ),
            (
                "every day at 12pm send midday recap",
                ScheduleKind::Daily,
                Some("12:00"),
                None,
                None,
                false,
                "Every day at 12:00",
                "Send midday recap",
                "Send midday recap",
            ),
            (
                "every 6 hours check the folder for new files and list them",
                ScheduleKind::EveryHours,
                None,
                Some(6),
                None,
                false,
                "Every 6 hours",
                "Check the folder for new files",
                "Check the folder for new files and list them",
            ),
            (
                "every six hours check disk space",
                ScheduleKind::EveryHours,
                None,
                Some(6),
                None,
                false,
                "Every 6 hours",
                "Check disk space",
                "Check disk space",
            ),
            (
                "every hour check the status page",
                ScheduleKind::EveryHours,
                None,
                Some(1),
                None,
                false,
                "Every hour",
                "Check the status page",
                "Check the status page",
            ),
            (
                "twice a day review incoming notes",
                ScheduleKind::EveryHours,
                None,
                Some(12),
                None,
                false,
                "Every 12 hours",
                "Review incoming notes",
                "Review incoming notes",
            ),
            (
                "Daily at 8:00 check https://status.example.com/incidents in one sentence",
                ScheduleKind::Daily,
                Some("08:00"),
                None,
                None,
                false,
                "Every day at 08:00",
                "Check status.example.com",
                "Check https://status.example.com/incidents in one sentence",
            ),
            (
                "Every hour check www.example.com/feed and list new items",
                ScheduleKind::EveryHours,
                None,
                Some(1),
                None,
                false,
                "Every hour",
                "Check example.com",
                "Check www.example.com/feed and list new items",
            ),
            (
                "Every day at 10 check the extraordinarily comprehensive documentation overview",
                ScheduleKind::Daily,
                Some("10:00"),
                None,
                None,
                false,
                "Every day at 10:00",
                "Check the documentation overview",
                "Check the extraordinarily comprehensive documentation overview",
            ),
            (
                "summarize the latest project notes for me",
                ScheduleKind::Manual,
                None,
                None,
                None,
                true,
                "Run only when you start it",
                "Summarize the latest project notes",
                "summarize the latest project notes for me",
            ),
            (
                "check the status of the",
                ScheduleKind::Manual,
                None,
                None,
                None,
                true,
                "Run only when you start it",
                "Check the status",
                "check the status of the",
            ),
            (
                "after every run, tell me in one sentence what the run was about",
                ScheduleKind::AfterRun,
                None,
                None,
                Some(AfterRunWhen::Any),
                false,
                "After each Work run",
                "What the run was about",
                "Tell me in one sentence what the run was about",
            ),
            (
                "when a run fails, tell me in two sentences what broke in the tests",
                ScheduleKind::AfterRun,
                None,
                None,
                Some(AfterRunWhen::Failed),
                false,
                "After a Work run fails",
                "What broke in the tests",
                "Tell me in two sentences what broke in the tests",
            ),
            (
                "after a completed run, list the latest build artifacts and check sizes",
                ScheduleKind::AfterRun,
                None,
                None,
                Some(AfterRunWhen::Done),
                false,
                "After a Work run succeeds",
                "List the latest build artifacts",
                "List the latest build artifacts and check sizes",
            ),
            (
                "every day at 8 summarize in brief the open issues and blockers",
                ScheduleKind::Daily,
                Some("08:00"),
                None,
                None,
                false,
                "Every day at 08:00",
                "Summarize the open issues",
                "Summarize in brief the open issues and blockers",
            ),
            (
                "every 2 hours watch the repository for latest releases and notify",
                ScheduleKind::EveryHours,
                None,
                Some(2),
                None,
                false,
                "Every 2 hours",
                "Watch the repository for latest releases",
                "Watch the repository for latest releases and notify",
            ),
            (
                "every day at 9 check the folder for open",
                ScheduleKind::Daily,
                Some("09:00"),
                None,
                None,
                false,
                "Every day at 09:00",
                "Check the folder",
                "Check the folder for open",
            ),
            (
                "every 4 hours inspect the system logs for recent",
                ScheduleKind::EveryHours,
                None,
                Some(4),
                None,
                false,
                "Every 4 hours",
                "Inspect the system logs",
                "Inspect the system logs for recent",
            ),
            (
                "every day at 8 check the production environment configuration variables",
                ScheduleKind::Daily,
                Some("08:00"),
                None,
                None,
                false,
                "Every day at 08:00",
                "Check the production environment",
                "Check the production environment configuration variables",
            ),
            (
                "daily at 9 check and verify the server health",
                ScheduleKind::Daily,
                Some("09:00"),
                None,
                None,
                false,
                "Every day at 09:00",
                "Check and verify the server",
                "Check and verify the server health",
            ),
            (
                "every weekday at 9 review the very recent deployment metrics and error rates",
                ScheduleKind::Weekdays,
                Some("09:00"),
                None,
                None,
                false,
                "Weekdays at 09:00",
                "Review the very recent deployment",
                "Review the very recent deployment metrics and error rates",
            ),
        ];

        assert!(cases.len() >= 25);
        for &(text, kind, time, hours, when, unsure, understood, expected_name, expected_prompt) in
            cases
        {
            let d = parse_draft(text, &SystemLocalClock);
            assert_eq!(d.routine.schedule.kind, kind, "input: {text}");
            assert_eq!(d.routine.schedule.time.as_deref(), time, "input: {text}");
            assert_eq!(d.routine.schedule.hours, hours, "input: {text}");
            assert_eq!(d.routine.schedule.when, when, "input: {text}");
            assert_eq!(d.unsure, unsure, "input: {text}");
            assert_eq!(d.understood, understood, "input: {text}");
            assert_eq!(d.routine.name, expected_name, "input: {text}");
            assert_eq!(d.routine.prompt, expected_prompt, "input: {text}");
            assert!(
                d.routine.name.chars().count() <= MAX_AUTO_NAME_CHARS,
                "name too long: {}",
                d.routine.name
            );
            let last_word = d
                .routine
                .name
                .split_whitespace()
                .last()
                .unwrap_or("")
                .to_ascii_lowercase();
            assert!(
                !is_dangling_describing_word(&last_word),
                "name ends on describing word: {}",
                d.routine.name
            );
            assert_eq!(d.routine.agent, "eva");
            assert!(d.routine.enabled);
            assert!(d.routine.plugins.is_empty());
        }
    }

    #[test]
    fn notifications_keep_private_content_and_empty_results_away() {
        let (dir, db) = temp_db();
        let clock = SystemLocalClock;
        let input: RoutineInput = serde_json::from_value(json!({"name":"Call","prompt":"Remind me",
            "schedule":{"kind":"manual"}})).unwrap();
        let v = validate_input(&db, &input, None).map_err(|e| e.message).unwrap();
        let view = create_routine(&db, v, &clock).unwrap();
        let mut rec = get_record(&db, &view.id).unwrap().unwrap();
        assert_eq!(
            finished_notice(chain::stays_inside(&db, &rec), "Call the dentist.").as_deref(),
            Some("Call the dentist.")
        );
        assert_eq!(finished_notice(false, "Nothing new."), None);
        assert_eq!(finished_notice(false, "I looked at three pages. Nothing to hand on."), None);
        rec.sites = vec!["mail.example.com".into()];
        let private = finished_notice(chain::stays_inside(&db, &rec), "Sam wrote about the contract.").unwrap();
        assert_eq!(private, "Finished, not checked. Open Eva to read it.");
        assert!(!private.contains("Sam"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_chat_of_a_routine_is_unused_until_something_is_in_it() {
        let (dir, db) = temp_db();
        let input = serde_json::from_value(json!({"name":"Brief","prompt":"Write a brief","schedule":{"kind":"manual"}})).unwrap();
        let view = create_routine(&db, validate_input(&db, &input, None).map_err(|e| e.message).unwrap(), &SystemLocalClock).unwrap();
        let chat = get_record(&db, &view.id).unwrap().unwrap().thread_id;
        let empty = db.create_thread("eva", "New").unwrap().id;
        assert_eq!(unused_chats(&db, "eva"), [chat.clone()].into(), "{empty} is not of a routine");
        assert!(unused_chats(&db, "forge").is_empty());
        db.append_message_in_thread("eva", &chat, "assistant", "demo", "Good morning.").unwrap();
        assert!(unused_chats(&db, "eva").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn apps_only_cannot_expand_on_edit() {
        let (dir, db) = temp_db();
        let input: RoutineInput = serde_json::from_value(json!({
            "name":"Reviews", "prompt":"Draft replies", "schedule":{"kind":"every_hours", "hours":2},
            "apps_only":true, "enabled":false
        })).unwrap();
        let v = validate_input(&db, &input, None).map_err(|e| e.message).unwrap();
        let view = create_routine(&db, v, &SystemLocalClock).unwrap();
        assert!(view.apps_only);
        let id = &view.id;
        let edit = |body| change(None, &db, id, body, &SystemLocalClock, None, "owner");
        let body = RoutineInput { apps_only: Some(false), name:"New name".into(), ..input };
        assert!(edit(body.clone()).unwrap().apps_only);
        assert!(get_record(&db, id).unwrap().unwrap().apps_only);
        assert!(edit(RoutineInput { sites: Some(vec!["example.com".into()]), ..body.clone() }).is_err());
        assert!(edit(RoutineInput { free_search: Some(true), ..body }).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn free_search_persists_on_edit_and_blocks_other_connections() {
        let (dir, db) = temp_db();
        let input: RoutineInput = serde_json::from_value(json!({
            "name": "Brief", "prompt": "Find today’s news", "schedule": {"kind":"daily", "time":"07:00"},
            "free_search": true,
        })).unwrap();
        let validated = validate_input(&db, &input, None).map_err(|e| e.message).unwrap();
        let view = create_routine(&db, validated, &SystemLocalClock).unwrap();
        assert!(view.free_search);
        let id = &view.id;
        let edit = |body| change(None, &db, id, body, &SystemLocalClock, None, "owner");
        let body = RoutineInput { free_search: None, name: "Morning brief".into(), ..input };
        assert!(edit(body.clone()).unwrap().free_search);
        assert!(get_record(&db, id).unwrap().unwrap().free_search);
        let sites = vec!["news.example.com".into()];
        for bad in [
            RoutineInput { plugins: Some(vec!["demo".into()]), ..body.clone() },
            RoutineInput { sites: Some(sites.clone()), ..body.clone() },
            RoutineInput { schedule: Some(serde_json::from_value(json!({
                "kind":"page_changes", "on":"https://news.example.com"
            })).unwrap()), ..body.clone() },
        ] {
            assert_eq!(edit(bad).unwrap_err().1, Some("free_search"));
        }
        assert!(set_sites(&db, id, &sites).is_err());
        assert!(!edit(RoutineInput { free_search: Some(false), ..body }).unwrap().free_search);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_routine_keeps_its_model_until_someone_changes_it() {
        let (dir, db) = temp_db();
        let mut cfg = EvaConfig::default();
        cfg.lanes = vec![toml::from_str(
            "id = \"demo\"\nkind = \"openai\"\nenabled = true\nmodel = \"demo-large\"\nbase_url = \"http://127.0.0.1:9/v1\"",
        )
        .unwrap()];
        let edit = |id: &str, extra: serde_json::Value| {
            let mut body = json!({"name":"Brief","prompt":"Write a brief","schedule":{"kind":"manual"}});
            body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let body = serde_json::from_value(body).unwrap();
            change(Some(&cfg), &db, id, body, &SystemLocalClock, None, "owner")
        };
        let input = serde_json::from_value(json!({"name":"Brief","prompt":"Write a brief","schedule":{"kind":"manual"}})).unwrap();
        let view = create_routine(&db, validate_input(&db, &input, None).map_err(|e| e.message).unwrap(), &SystemLocalClock).unwrap();
        assert_eq!(view.model, "");
        assert_eq!(edit(&view.id, json!({"model":"lane:demo"})).unwrap().model, "lane:demo");
        assert_eq!(edit(&view.id, json!({})).unwrap().model, "lane:demo");
        assert_eq!(edit(&view.id, json!({"model":"lane:other"})).unwrap_err().1, Some("model"));
        // The switch in the list does not lose it.
        assert!(switch(&db, &view.id, true, "owner").unwrap());
        assert_eq!(get_record(&db, &view.id).unwrap().unwrap().model, "lane:demo");
        assert_eq!(edit(&view.id, json!({"model":""})).unwrap().model, "");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn drafts_understand_days_dates_and_plain_times_of_day() {
        // A Monday.
        let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        for (text, kind, on, time, understood) in [
            ("every Monday at 9 check the news", ScheduleKind::Weekly, Some("mon"), "09:00", "Every Monday at 09:00"),
            ("on Mondays, Thursdays and Fridays at 17:00 list open issues", ScheduleKind::Weekly, Some("mon,thu,fri"), "17:00", "Every Monday, Thursday and Friday at 17:00"),
            ("every week on friday at 4 pm write a summary", ScheduleKind::Weekly, Some("fri"), "16:00", "Every Friday at 16:00"),
            ("check the backup log weekly", ScheduleKind::Weekly, Some("mon"), "08:00", "Every Monday at 08:00"),
            ("tomorrow at 3 pm check the release page", ScheduleKind::Once, Some("2026-12-22"), "15:00", "Once on 2026-12-22 at 15:00"),
            ("on Monday at 10:30 read the notes", ScheduleKind::Once, Some("2026-12-28"), "10:30", "Once on 2026-12-28 at 10:30"),
            ("on 2027-01-04 at 9:00 check the news", ScheduleKind::Once, Some("2027-01-04"), "09:00", "Once on 2027-01-04 at 09:00"),
            ("every morning write me a brief", ScheduleKind::Daily, None, "08:00", "Every day at 08:00"),
            ("every evening list what changed today", ScheduleKind::Daily, None, "18:00", "Every day at 18:00"),
        ] {
            let d = parse_draft_on(text, today);
            assert_eq!(d.routine.schedule.kind, kind, "{text}");
            assert_eq!(d.routine.schedule.on.as_deref(), on, "{text}");
            assert_eq!(d.routine.schedule.time.as_deref(), Some(time), "{text}");
            assert_eq!(d.understood, understood, "{text}");
            assert!(!d.unsure, "{text}");
        }
        for text in ["summarize the weekly report", "what should I do tomorrow", "tell me about Monday"] {
            assert!(parse_draft_on(text, today).unsure, "{text}");
        }
    }

    #[test]
    fn weekly_and_one_time_routines_run_on_their_days_only() {
        let (dir, db) = temp_db();
        // Monday 2026-12-21, 07:00 UTC.
        let start = Utc.with_ymd_and_hms(2026, 12, 21, 7, 0, 0).unwrap();
        let clock = FakeClock::fixed(start, 0, "UTC");
        let save = |kind: &str, on: &str| {
            let input = RoutineInput {
                name: kind.into(),
                prompt: "Check".into(),
                agent: None,
                schedule: Some(RawScheduleInput {
                    kind: kind.into(),
                    time: Some("08:00".into()),
                    hours: None,
                    when: None,
                    on: Some(on.into()),
                }),
                enabled: None,
                plugins: None,
                sites: None,
                model: None,
                browser: None,
                send_result: None,
                free_search: None,
                apps_only: None,
                chosen_here: false,
            };
            let v = validate_input(&db, &input, None).map_err(|e| e.message)?;
            days::still_ahead(&v.schedule, &clock)?;
            create_routine(&db, v, &clock)
        };
        assert!(save("weekly", "").is_err());
        assert!(save("weekly", "someday").is_err());
        assert!(save("daily", "mon").is_err());
        assert!(save("once", "2026-12-20").unwrap_err().contains("not passed"));
        let week = save("weekly", "Thursday, mon").unwrap();
        assert_eq!(week.schedule.on.as_deref(), Some("mon,thu"));
        assert!(week.next_run_at.unwrap().starts_with("2026-12-21T08:00"));
        let once = save("once", "2027-02-03").unwrap();
        assert!(once.next_run_at.unwrap().starts_with("2027-02-03T08:00"));

        let next = |id: &str| build_view(&db, &get_record(&db, id).unwrap().unwrap(), &clock).next_run_at;
        clock.set_utc(Utc.with_ymd_and_hms(2026, 12, 22, 9, 0, 0).unwrap());
        assert!(next(&week.id).unwrap().starts_with("2026-12-24T08:00"));
        clock.set_utc(Utc.with_ymd_and_hms(2027, 2, 3, 8, 0, 5).unwrap());
        assert_eq!(next(&once.id), None);
        let rec = get_record(&db, &once.id).unwrap().unwrap();
        let (slot, key) = days::latest(&clock, &rec.schedule).unwrap();
        assert_eq!((slot.with_timezone(&Utc), key.as_str()), (Utc.with_ymd_and_hms(2027, 2, 3, 8, 0, 0).unwrap(), "2027-02-03-08:00"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_routine_whose_chat_was_deleted_gets_a_new_one() {
        let (dir, db) = temp_db();
        let clock = FakeClock::fixed(Utc.with_ymd_and_hms(2026, 12, 21, 7, 0, 0).unwrap(), 0, "UTC");
        let input: RoutineInput = serde_json::from_value(json!({
            "name": "Morning", "prompt": "Check", "schedule": {"kind": "daily", "time": "08:00"},
        })).unwrap();
        let id = create_routine(&db, validate_input(&db, &input, None).map_err(|e| e.message).unwrap(), &clock).unwrap().id;
        let rec = get_record(&db, &id).unwrap().unwrap();
        assert_eq!(with_chat(&db, &rec).unwrap().thread_id, rec.thread_id);
        db.delete_thread(&rec.agent, &rec.thread_id).unwrap();
        let next = with_chat(&db, &rec).unwrap().thread_id;
        assert_eq!(db.get_thread(&next).unwrap().unwrap().title, "Morning");
        assert_eq!(get_record(&db, &id).unwrap().unwrap().thread_id, next);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn summarize_answer_prefers_sentence_after_120_else_word_and_ellipsis() {
        // Short answer is returned unchanged without ellipsis.
        assert_eq!(summarize_answer("  All systems healthy.  "), "All systems healthy.");

        // Whole sentence ending after 120 chars and before 300 chars.
        let s1 = "I checked the release notes and verified every open pull request in the repository to see what changed since yesterday morning.";
        assert!(s1.chars().count() > MIN_SUMMARY_SENTENCE_CHARS);
        let s2 = "Two documentation fixes were merged and one test failure was resolved cleanly.";
        let s3 = "Everything else remains unchanged across the remaining modules, and there are no pending migration warnings or deprecations to address in the backlog right now.";
        let full = format!("{s1} {s2} {s3}");
        assert!(full.chars().count() > MAX_SUMMARY_CHARS);
        let sum = summarize_answer(&full);
        assert_eq!(sum, format!("{s1} {s2}…"));
        assert!(sum.chars().count() <= MAX_SUMMARY_CHARS);

        // Sentence ending before 120 chars falls back to last whole word, never mid-word.
        let early = "Done. ".to_string()
            + &"Here is a long continuous explanation without sentence stops about configuring the task scheduler (cron, etc.) ".repeat(3);
        let sum_word = summarize_answer(&early);
        assert!(sum_word.ends_with('…'));
        assert!(sum_word.chars().count() <= MAX_SUMMARY_CHARS);
        assert!(!sum_word.ends_with("(cron, etc…"));
        let before_ellipsis = sum_word.trim_end_matches('…');
        // Must align to a whole word boundary in `early`.
        let next_char = early[before_ellipsis.len()..].chars().next().unwrap();
        assert!(next_char.is_whitespace(), "expected whitespace after cut, got {next_char:?}");

        // Multi-byte UTF-8 safety and single overlong word fallback.
        let utf8_text = "Åäö ".repeat(90);
        let sum_utf8 = summarize_answer(&utf8_text);
        assert!(sum_utf8.ends_with('…'));
        assert!(sum_utf8.chars().count() <= MAX_SUMMARY_CHARS);

        let one_word = "é".repeat(350);
        let sum_one = summarize_answer(&one_word);
        assert!(sum_one.ends_with('…'));
        assert_eq!(sum_one.chars().count(), MAX_SUMMARY_CHARS);
    }

    #[test]
    fn a_routine_stopped_by_a_sign_in_page_fails_and_says_what_to_do() {
        let used = |name: &str, failed| ToolUsageRecord {
            allowed: false,
            name: name.into(),
            summary: String::new(),
            duration_ms: 1,
            failed,
        };
        let sign_in = format!("{UNREAD_SITE}mail.example.com: it asks for a sign-in. Sign in there.");
        let refused = [
            "Did not open news.example.org. This routine may read only mail.example.com.".to_string(),
            sign_in.clone(),
        ];
        let blocked = [used("update_todo", false), used("agent_screen", true)];
        assert_eq!(finished_outcome(&blocked, &refused), "failed");
        let summary = summarize_done_run("There is no mail to report.", &blocked, &refused);
        assert_eq!(summary, format!("{sign_in} There is no mail to report."));

        // Another listed page was read, so there is an answer. The refused one stays in the list.
        let partly = [used("agent_screen", true), used("agent_screen", false)];
        assert_eq!(finished_outcome(&partly, &refused), "done");
        assert_eq!(summarize_done_run("Two news items.", &partly, &refused), "Two news items.");
        // Every substantive tool step failed (`agent_screen` failed), so this run is failed too.
        assert_eq!(finished_outcome(&blocked, &refused[..1]), "failed");
        assert!(summarize_done_run("", &blocked, &refused[..1]).starts_with("Did not open news.example.org."));
    }

    #[test]
    fn summarize_done_run_prefixes_when_all_steps_refused_and_keeps_normal_when_mixed() {
        let refused_cmd = vec![
            "Refused to run command `uname -a` because this routine runs unattended.".to_string(),
        ];
        let failed_only = vec![ToolUsageRecord {
            allowed: false,
            name: "run_command".into(),
            summary: "Run command: uname -a".into(),
            duration_ms: 1,
            failed: true,
        }];
        let sum_all_refused = summarize_done_run(
            "I could not check the kernel version.",
            &failed_only,
            &refused_cmd,
        );
        assert_eq!(
            sum_all_refused,
            "Could not do this unattended: it needs to run a command (uname -a). I could not check the kernel version."
        );

        // Mixed: one step succeeded and one was refused -> keep normal summary.
        let mixed_tools = vec![
            ToolUsageRecord {
                allowed: false,
                name: "read_file".into(),
                summary: "Read README.md".into(),
                duration_ms: 2,
                failed: false,
            },
            ToolUsageRecord {
                allowed: false,
                name: "run_command".into(),
                summary: "Run command: uname -a".into(),
                duration_ms: 1,
                failed: true,
            },
        ];
        let sum_mixed = summarize_done_run(
            "Read README.md; skipped running uname -a.",
            &mixed_tools,
            &refused_cmd,
        );
        assert_eq!(sum_mixed, "Read README.md; skipped running uname -a.");

        // Write file, edit file, and plugin refusal prefixes.
        assert_eq!(
            summarize_done_run(
                "Skipped writing.",
                &[],
                &["Refused to write file `notes.md` because this routine runs unattended.".into()],
            ),
            "Could not do this unattended: it needs to write a file (notes.md). Skipped writing."
        );
        assert_eq!(
            summarize_done_run(
                "Skipped editing.",
                &[],
                &["Refused to edit file `notes.md` because this routine runs unattended.".into()],
            ),
            "Could not do this unattended: it needs to edit a file (notes.md). Skipped editing."
        );
        assert_eq!(
            summarize_done_run(
                "Skipped plugin action.",
                &[],
                &["Refused demo: Delete item because it needs approval and this routine runs unattended.".into()],
            ),
            "Could not do this unattended: it needs approval for demo: Delete item. Skipped plugin action."
        );
    }

    #[test]
    fn recover_marks_running_as_interrupted_and_notifies_once_per_streak() {
        let (dir, db) = temp_db();
        let cfg = EvaConfig::default();
        let clock = FakeClock::fixed(
            DateTime::parse_from_rfc3339("2026-12-04T08:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            3600,
            "+01:00",
        );
        let view = create_routine(
            &db,
            ValidatedRoutine {
                name: "Morning check".into(),
                prompt: "Check notes".into(),
                agent: "eva".into(),
                schedule: RoutineSchedule {
                    kind: ScheduleKind::Daily,
                    time: Some("08:00".into()),
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        let rec = get_record(&db, &view.id).unwrap().unwrap();
        let run = CustomRoutineRun {
            id: "run-crash-1".into(),
            routine_id: rec.id.clone(),
            scheduled_for: Some("2026-12-04T08:00:00+01:00".into()),
            trigger: None,
            started_at: "2026-12-04T07:00:01Z".into(),
            finished_at: None,
            outcome: "running".into(),
            summary: String::new(),
            thread_id: rec.thread_id.clone(),
            tools_used: Vec::new(),
            refused: Vec::new(),
            phone: String::new(),
        };
        insert_run(
            &db,
            &run,
            &rec.name,
            Some("2026-12-04-08:00"),
            DEFAULT_KEEP_RUNS,
        )
        .unwrap();

        let recovered = recover(&db).unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].0.outcome, "interrupted");
        assert!(recovered[0].0.finished_at.is_some());

        // Notify once for the streak.
        notify_problem_if_needed(&cfg, &db, &recovered[0].1, &recovered[0].0);
        // A second failure in the same streak does not emit a second notice.
        let run2 = CustomRoutineRun {
            id: "run-fail-2".into(),
            routine_id: rec.id.clone(),
            scheduled_for: Some("2026-12-05T08:00:00+01:00".into()),
            trigger: None,
            started_at: "2026-12-05T07:00:01Z".into(),
            finished_at: Some("2026-12-05T07:00:05Z".into()),
            outcome: "failed".into(),
            summary: "Model offline.".into(),
            thread_id: rec.thread_id.clone(),
            tools_used: Vec::new(),
            refused: Vec::new(),
            phone: String::new(),
        };
        insert_run(
            &db,
            &run2,
            &rec.name,
            Some("2026-12-05-08:00"),
            DEFAULT_KEEP_RUNS,
        )
        .unwrap();
        notify_problem_if_needed(&cfg, &db, &rec.name, &run2);

        let notices: Vec<_> = db
            .list_audit(50)
            .unwrap()
            .into_iter()
            .filter(|a| a.action == "routine_notice")
            .collect();
        assert_eq!(notices.len(), 1, "expected exactly one notice per failure streak");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn late_and_missed_after_restart_and_every_hours() {
        let (dir, db) = temp_db();
        let mut cfg = EvaConfig::default();
        cfg.routines.late_run_window_mins = 60;
        cfg.models.tier1_vertex_adc.enabled = false;
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier3_codex_wrapper.enabled = false;
        cfg.models.tier4_amazon_ergo.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        let cfg = Arc::new(cfg);

        // Created at 06:00+01:00 (05:00Z).
        let t0 = DateTime::parse_from_rfc3339("2026-12-04T05:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let clock = FakeClock::fixed(t0, 3600, "+01:00");

        let r_late = create_routine(
            &db,
            ValidatedRoutine {
                name: "Late test".into(),
                prompt: "Hi".into(),
                agent: "eva".into(),
                schedule: RoutineSchedule {
                    kind: ScheduleKind::Daily,
                    time: Some("07:00".into()),
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        let r_missed = create_routine(
            &db,
            ValidatedRoutine {
                name: "Missed test".into(),
                prompt: "Hi".into(),
                agent: "eva".into(),
                schedule: RoutineSchedule {
                    kind: ScheduleKind::Daily,
                    time: Some("06:15".into()),
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();

        // Advance clock to 07:30+01:00 (06:30Z):
        // - r_late (07:00) is 30 min late <= 60 min -> runs once!
        // - r_missed (06:15) is 75 min late > 60 min -> recorded as missed!
        clock.set_utc(
            DateTime::parse_from_rfc3339("2026-12-04T06:30:00Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        let rxs = tick_custom(&cfg, &db, &clock, None);
        assert_eq!(rxs.len(), 1, "only the late routine should start");
        for rx in rxs {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }

        let late_runs = list_runs(&db, &r_late.id, 10);
        assert_eq!(late_runs.len(), 1);
        assert_ne!(late_runs[0].outcome, "missed");
        assert_eq!(
            late_runs[0].scheduled_for.as_deref(),
            Some("2026-12-04T07:00:00+01:00")
        );

        let missed_runs = list_runs(&db, &r_missed.id, 10);
        assert_eq!(missed_runs.len(), 1);
        assert_eq!(missed_runs[0].outcome, "missed");

        // Second tick at the same time does not run either again.
        let rxs2 = tick_custom(&cfg, &db, &clock, None);
        assert!(rxs2.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dst_spring_forward_never_skips_and_fall_back_never_duplicates() {
        let (dir, db) = temp_db();
        let mut cfg = EvaConfig::default();
        cfg.models.tier1_vertex_adc.enabled = false;
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier3_codex_wrapper.enabled = false;
        cfg.models.tier4_amazon_ergo.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        let cfg = Arc::new(cfg);

        // 1. Spring-forward on 2026-03-29: 02:00..02:59 local does not exist (+01:00 -> +02:00).
        let plus1 = FixedOffset::east_opt(3600).unwrap();
        let plus2 = FixedOffset::east_opt(7200).unwrap();
        let spring_day = NaiveDate::from_ymd_opt(2026, 3, 29).unwrap();
        let spring_clock = FakeClock {
            now: RwLock::new(
                DateTime::parse_from_rfc3339("2026-03-29T00:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
            ),
            tz_name: "Europe/Example".into(),
            resolver: Box::new(move |d, h, m| {
                let naive = d.and_hms_opt(h, m, 0).unwrap();
                if d == spring_day && h == 2 {
                    LocalResult::None // Spring-forward gap!
                } else if d > spring_day || (d == spring_day && h >= 3) {
                    plus2.from_local_datetime(&naive)
                } else {
                    plus1.from_local_datetime(&naive)
                }
            }),
            utc_offset: Box::new(move |u| {
                if u >= DateTime::parse_from_rfc3339("2026-03-29T01:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc)
                {
                    plus2
                } else {
                    plus1
                }
            }),
        };

        let r_spring = create_routine(
            &db,
            ValidatedRoutine {
                name: "Spring routine".into(),
                prompt: "Hi".into(),
                agent: "eva".into(),
                schedule: RoutineSchedule {
                    kind: ScheduleKind::Daily,
                    time: Some("02:30".into()),
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &spring_clock,
        )
        .unwrap();
        // next_run_at resolves to 03:00+02:00 (first valid instant after the gap), not skipped!
        assert_eq!(
            r_spring.next_run_at.as_deref(),
            Some("2026-03-29T03:00:00+02:00")
        );

        // Advance to 03:00+02:00 (01:00Z) -> runs once for 2026-03-29.
        spring_clock.set_utc(
            DateTime::parse_from_rfc3339("2026-03-29T01:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        let rxs = tick_custom(&cfg, &db, &spring_clock, None);
        assert_eq!(rxs.len(), 1);
        for rx in rxs {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
        assert_eq!(list_runs(&db, &r_spring.id, 10).len(), 1);
        delete_routine(&db, &r_spring.id).unwrap();

        // 2. Fall-back on 2026-10-25: 02:00..02:59 occurs twice (+02:00 then +01:00).
        let fall_day = NaiveDate::from_ymd_opt(2026, 10, 25).unwrap();
        let fall_clock = FakeClock {
            now: RwLock::new(
                DateTime::parse_from_rfc3339("2026-10-24T23:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc),
            ),
            tz_name: "Europe/Example".into(),
            resolver: Box::new(move |d, h, m| {
                let naive = d.and_hms_opt(h, m, 0).unwrap();
                if d == fall_day && h == 2 {
                    LocalResult::Ambiguous(
                        plus2.from_local_datetime(&naive).unwrap(),
                        plus1.from_local_datetime(&naive).unwrap(),
                    )
                } else if d > fall_day || (d == fall_day && h >= 3) {
                    plus1.from_local_datetime(&naive)
                } else {
                    plus2.from_local_datetime(&naive)
                }
            }),
            utc_offset: Box::new(move |u| {
                if u >= DateTime::parse_from_rfc3339("2026-10-25T01:00:00Z")
                    .unwrap()
                    .with_timezone(&Utc)
                {
                    plus1
                } else {
                    plus2
                }
            }),
        };

        let r_fall = create_routine(
            &db,
            ValidatedRoutine {
                name: "Fall routine".into(),
                prompt: "Hi".into(),
                agent: "eva".into(),
                schedule: RoutineSchedule {
                    kind: ScheduleKind::Daily,
                    time: Some("02:30".into()),
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &fall_clock,
        )
        .unwrap();
        // First occurrence is 02:30+02:00 (00:30Z).
        assert_eq!(
            r_fall.next_run_at.as_deref(),
            Some("2026-10-25T02:30:00+02:00")
        );

        // Tick at first 02:30+02:00 (00:30Z) -> runs once.
        fall_clock.set_utc(
            DateTime::parse_from_rfc3339("2026-10-25T00:30:00Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        let rxs = tick_custom(&cfg, &db, &fall_clock, None);
        assert_eq!(rxs.len(), 1);
        for rx in rxs {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
        assert_eq!(list_runs(&db, &r_fall.id, 10).len(), 1);

        // Tick an hour later at second 02:30+01:00 (01:30Z) -> must NOT run again!
        fall_clock.set_utc(
            DateTime::parse_from_rfc3339("2026-10-25T01:30:00Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        let rxs2 = tick_custom(&cfg, &db, &fall_clock, None);
        assert!(rxs2.is_empty(), "must not run twice on fall-back day");
        assert_eq!(list_runs(&db, &r_fall.id, 10).len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_hours_counts_from_last_start() {
        let (dir, db) = temp_db();
        let mut cfg = EvaConfig::default();
        cfg.models.tier1_vertex_adc.enabled = false;
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier3_codex_wrapper.enabled = false;
        cfg.models.tier4_amazon_ergo.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        let cfg = Arc::new(cfg);

        let t0 = DateTime::parse_from_rfc3339("2026-12-04T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let clock = FakeClock::fixed(t0, 0, "UTC");
        let view = create_routine(
            &db,
            ValidatedRoutine {
                name: "Every 6h".into(),
                prompt: "Check folder".into(),
                agent: "eva".into(),
                schedule: RoutineSchedule {
                    kind: ScheduleKind::EveryHours,
                    time: None,
                    hours: Some(6),
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        assert_eq!(
            view.next_run_at.as_deref(),
            Some("2026-12-04T14:00:00+00:00")
        );

        // At +5h59m -> not due yet.
        clock.set_utc(t0 + ChronoDuration::minutes(5 * 60 + 59));
        assert!(tick_custom(&cfg, &db, &clock, None).is_empty());

        // At +6h -> due and runs.
        clock.set_utc(t0 + ChronoDuration::hours(6));
        let rxs = tick_custom(&cfg, &db, &clock, None);
        assert_eq!(rxs.len(), 1);
        for rx in rxs {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
        assert_eq!(list_runs(&db, &view.id, 10).len(), 1);

        // At +11h59m (5h59m after last start) -> not due yet.
        clock.set_utc(t0 + ChronoDuration::hours(11) + ChronoDuration::minutes(59));
        assert!(tick_custom(&cfg, &db, &clock, None).is_empty());

        // At +12h (6h after last start) -> runs a second time.
        clock.set_utc(t0 + ChronoDuration::hours(12));
        let rxs2 = tick_custom(&cfg, &db, &clock, None);
        assert_eq!(rxs2.len(), 1);
        for rx in rxs2 {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
        assert_eq!(list_runs(&db, &view.id, 10).len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct FakeRunSource {
        runs: RwLock<Option<Vec<FinishedWorkbenchRun>>>,
    }

    impl FakeRunSource {
        fn new(runs: Option<Vec<FinishedWorkbenchRun>>) -> Self {
            Self {
                runs: RwLock::new(runs),
            }
        }

        fn set(&self, runs: Option<Vec<FinishedWorkbenchRun>>) {
            *self.runs.write().unwrap() = runs;
        }
    }

    impl RunListSource for FakeRunSource {
        fn finished_runs(&self, _cfg: &EvaConfig) -> Option<Vec<FinishedWorkbenchRun>> {
            self.runs.read().unwrap().clone()
        }
    }

    fn sample_wb_run(id: &str, outcome: &str, ended_label: &str) -> FinishedWorkbenchRun {
        FinishedWorkbenchRun {
            run_id: id.to_string(),
            outcome: outcome.to_string(),
            ended_label: ended_label.to_string(),
            task: format!("Task for {id}"),
            repo: Some("demo-repo".to_string()),
            duration_secs: Some(245),
        }
    }

    #[test]
    fn draft_parser_after_run_sentences() {
        let cases: &[(&str, AfterRunWhen, &str, &str, &str)] = &[
            (
                "when a run fails, read its report and tell me what went wrong",
                AfterRunWhen::Failed,
                "After a Work run fails",
                "Read its report",
                "Read its report and tell me what went wrong",
            ),
            (
                "after every run, summarize what changed",
                AfterRunWhen::Any,
                "After each Work run",
                "Summarize what changed",
                "Summarize what changed",
            ),
            (
                "whenever a run succeeds, post a short summary",
                AfterRunWhen::Done,
                "After a Work run succeeds",
                "Post a short summary",
                "Post a short summary",
            ),
            (
                "after each run, check the diff",
                AfterRunWhen::Any,
                "After each Work run",
                "Check the diff",
                "Check the diff",
            ),
            (
                "when a workbench run is blocked, explain why it stopped",
                AfterRunWhen::Failed,
                "After a Work run fails",
                "Explain why it stopped",
                "Explain why it stopped",
            ),
            (
                "after a completed run, list the changed files",
                AfterRunWhen::Done,
                "After a Work run succeeds",
                "List the changed files",
                "List the changed files",
            ),
        ];

        for &(text, expected_when, expected_understood, expected_name, expected_prompt) in cases {
            let d = parse_draft(text, &SystemLocalClock);
            assert_eq!(d.routine.schedule.kind, ScheduleKind::AfterRun, "input: {text}");
            assert_eq!(d.routine.schedule.when, Some(expected_when), "input: {text}");
            assert_eq!(d.routine.schedule.time, None, "input: {text}");
            assert_eq!(d.routine.schedule.hours, None, "input: {text}");
            assert!(!d.unsure, "input: {text}");
            assert_eq!(d.understood, expected_understood, "input: {text}");
            assert_eq!(d.routine.name, expected_name, "input: {text}");
            assert_eq!(d.routine.prompt, expected_prompt, "input: {text}");
        }
    }

    #[test]
    fn validate_after_run_and_bad_when() {
        let (dir, db) = temp_db();
        let clock = FakeClock::fixed(
            DateTime::parse_from_rfc3339("2026-12-04T08:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            0,
            "UTC",
        );

        // Valid values: any, failed, done; next_run_at is absent.
        for (raw_when, expected) in [
            ("any", AfterRunWhen::Any),
            ("failed", AfterRunWhen::Failed),
            ("done", AfterRunWhen::Done),
        ] {
            let input = RoutineInput {
                name: format!("Check {raw_when}"),
                prompt: "Summarize what happened".into(),
                agent: Some("eva".into()),
                schedule: Some(RawScheduleInput {
                    kind: "after_run".into(),
                    time: None,
                    hours: None,
                    when: Some(raw_when.into()),
                    on: None,
                }),
                enabled: Some(true),
                plugins: None,
                sites: None,
                model: None,
                browser: None,
                send_result: None,
                free_search: None,
                apps_only: None,
                chosen_here: false,
            };
            let validated = validate_input(&db, &input, None).unwrap();
            assert_eq!(validated.schedule.kind, ScheduleKind::AfterRun);
            assert_eq!(validated.schedule.when, Some(expected));
            let view = create_routine(&db, validated, &clock).unwrap();
            assert!(view.next_run_at.is_none());
            let json = serde_json::to_value(&view).unwrap();
            assert_eq!(json["schedule"], json!({ "kind": "after_run", "when": raw_when }));
            assert!(json.get("next_run_at").is_none());
        }

        // Missing or bad `when` -> field == "schedule.when".
        for bad_when in [None, Some("".to_string()), Some("always".to_string())] {
            let input = RoutineInput {
                name: "Bad when".into(),
                prompt: "Summarize".into(),
                agent: Some("eva".into()),
                schedule: Some(RawScheduleInput {
                    kind: "after_run".into(),
                    time: None,
                    hours: None,
                    when: bad_when,
                    on: None,
                }),
                enabled: Some(true),
                plugins: None,
                sites: None,
                model: None,
                browser: None,
                send_result: None,
                free_search: None,
                apps_only: None,
                chosen_here: false,
            };
            let err = validate_input(&db, &input, None).err().expect("expected error");
            assert_eq!(err.field, "schedule.when");
        }

        // `when` on non-after_run schedule is rejected with field "schedule.when".
        let bad_manual = RoutineInput {
            name: "Manual with when".into(),
            prompt: "Summarize".into(),
            agent: Some("eva".into()),
            schedule: Some(RawScheduleInput {
                kind: "manual".into(),
                time: None,
                hours: None,
                when: Some("any".into()),
                on: None,
            }),
            enabled: Some(true),
            plugins: None,
            sites: None,
            model: None,
            browser: None,
            send_result: None,
            free_search: None,
            apps_only: None,
            chosen_here: false,
        };
        let err = validate_input(&db, &bad_manual, None).err().expect("expected error");
        assert_eq!(err.field, "schedule.when");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_schema_migration_opens_existing_data() {
        let dir = std::env::temp_dir().join(format!("eva-cr-mig-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("eva.db");
        {
            // Create a pre-after_run database without `schedule_when` or `trigger_json`.
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE custom_routines (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    prompt TEXT NOT NULL,
                    agent TEXT NOT NULL,
                    schedule_kind TEXT NOT NULL,
                    schedule_time TEXT,
                    schedule_hours INTEGER,
                    enabled INTEGER NOT NULL DEFAULT 1,
                    plugins_json TEXT NOT NULL DEFAULT '[]',
                    thread_id TEXT NOT NULL,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL
                );
                CREATE TABLE custom_routine_runs (
                    id TEXT PRIMARY KEY,
                    routine_id TEXT NOT NULL,
                    scheduled_for TEXT,
                    slot_key TEXT,
                    started_at TEXT NOT NULL,
                    finished_at TEXT,
                    outcome TEXT NOT NULL,
                    summary TEXT NOT NULL DEFAULT '',
                    thread_id TEXT NOT NULL DEFAULT '',
                    tools_used_json TEXT NOT NULL DEFAULT '[]',
                    refused_json TEXT NOT NULL DEFAULT '[]',
                    notified_at TEXT,
                    seq INTEGER NOT NULL
                );
                INSERT INTO custom_routines VALUES (
                    'old-r1', 'Morning check', 'Check notes', 'eva', 'daily', '08:00', NULL,
                    1, '[]', 't-old', '2026-12-01T08:00:00Z', '2026-12-01T08:00:00Z'
                );
                INSERT INTO custom_routine_runs VALUES (
                    'old-run1', 'old-r1', '2026-12-01T08:00:00+00:00', '2026-12-01-08:00',
                    '2026-12-01T08:00:01Z', '2026-12-01T08:00:05Z', 'done', 'All good.',
                    't-old', '[]', '[]', NULL, 1
                );",
            )
            .unwrap();
        }

        let db = EvaDb::open(db_path).unwrap();
        let rec = get_record(&db, "old-r1").unwrap().expect("old routine must open");
        assert_eq!((rec.browser, rec.send_result), (Browser::Own, false));
        assert!(!rec.free_search);
        assert_eq!(rec.schedule.kind, ScheduleKind::Daily);
        assert_eq!(rec.schedule.time.as_deref(), Some("08:00"));
        assert_eq!(rec.schedule.when, None);
        let (feed, more) = list_all_runs(&db, 10, None);
        assert!(!more);
        assert_eq!(feed.len(), 1);
        assert_eq!(feed[0].run.id, "old-run1");
        assert_eq!(feed[0].routine_name, "Morning check");

        let old_run = get_run(&db, "old-run1").expect("old run must open");
        assert_eq!(old_run.outcome, "done");
        assert!(old_run.trigger.is_none() && old_run.phone.is_empty());
        let old_run_json = serde_json::to_value(&old_run).unwrap();
        assert!(old_run_json.get("trigger").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_finished_wb_run_maps_statuses_and_omits_non_finished() {
        let snap_instances = vec![
            json!({
                "instance_id": "run-1",
                "status": "running",
                "task": "Still going",
                "repo": "demo-repo",
                "started_at": 1000.0,
                "updated_at": 1050.0
            }),
            json!({
                "instance_id": "run-2",
                "status": "stopped",
                "task": "Cancelled by user",
                "repo": "demo-repo",
                "started_at": 1000.0,
                "updated_at": 1050.0
            }),
            json!({
                "instance_id": "run-3",
                "status": "completed",
                "task": "Fix flaky login test\nMore details on line 2",
                "repo": "demo-repo",
                "started_at": 1000.0,
                "updated_at": 1245.0
            }),
            json!({
                "instance_id": "run-4",
                "status": "blocked",
                "task": "Deploy release",
                "checkpoint_json": r#"{"config":{"repo_path":"/home/user/demo-repo"}}"#,
                "started_at": 2000.0,
                "updated_at": 2090.0
            }),
            json!({
                "instance_id": "run-5",
                "status": "failed",
                "task": "Run integration suite",
                "repo": "demo-repo",
                "started_at": 3000.0,
                "updated_at": 3045.0
            }),
        ];

        let parsed: Vec<FinishedWorkbenchRun> = snap_instances
            .iter()
            .filter_map(parse_finished_wb_run)
            .collect();
        assert_eq!(parsed.len(), 3);

        assert_eq!(parsed[0].run_id, "run-3");
        assert_eq!(parsed[0].outcome, "done");
        assert_eq!(parsed[0].ended_label, "Finished");
        assert_eq!(parsed[0].task, "Fix flaky login test");
        assert_eq!(parsed[0].repo.as_deref(), Some("demo-repo"));
        assert_eq!(parsed[0].duration_secs, Some(245));

        assert_eq!(parsed[1].run_id, "run-4");
        assert_eq!(parsed[1].outcome, "failed");
        assert_eq!(parsed[1].ended_label, "Blocked");
        assert_eq!(parsed[1].repo.as_deref(), Some("demo-repo"));
        assert_eq!(parsed[1].duration_secs, Some(90));

        assert_eq!(parsed[2].run_id, "run-5");
        assert_eq!(parsed[2].outcome, "failed");
        assert_eq!(parsed[2].ended_label, "Failed");
        assert_eq!(parsed[2].duration_secs, Some(45));
    }

    #[test]
    fn format_after_run_prompt_lines() {
        let wb = FinishedWorkbenchRun {
            run_id: "run-20261204-080000-abcd".into(),
            outcome: "failed".into(),
            ended_label: "Failed".into(),
            task: "Fix flaky login test".into(),
            repo: Some("demo-repo".into()),
            duration_secs: Some(245),
        };
        let prompt = format_after_run_prompt(&wb, "Read its report and tell me what went wrong.");
        assert_eq!(
            prompt,
            "Task: Fix flaky login test\nRepository: demo-repo\nEnded: Failed\nDuration: 4 min\n\nRead its report and tell me what went wrong."
        );

        let wb_no_repo = FinishedWorkbenchRun {
            repo: None,
            duration_secs: None,
            ended_label: "Finished".into(),
            outcome: "done".into(),
            ..wb
        };
        let prompt2 = format_after_run_prompt(&wb_no_repo, "Summarize what changed.");
        assert_eq!(
            prompt2,
            "Task: Fix flaky login test\nEnded: Finished\n\nSummarize what changed."
        );
    }

    #[test]
    fn after_run_when_matching_boot_baseline_restart_dedupe_and_hourly_cap() {
        let (dir, db) = temp_db();
        let mut cfg = EvaConfig::default();
        cfg.models.tier1_vertex_adc.enabled = false;
        cfg.models.tier2_windows_gpu.enabled = false;
        cfg.models.tier3_codex_wrapper.enabled = false;
        cfg.models.tier4_amazon_ergo.enabled = false;
        cfg.models.tier4_fedora_local.enabled = false;
        let cfg = Arc::new(cfg);

        let t0 = DateTime::parse_from_rfc3339("2026-12-04T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let clock = FakeClock::fixed(t0, 0, "UTC");

        let make = |name: &str, when: AfterRunWhen, enabled: bool| {
            create_routine(
                &db,
                ValidatedRoutine {
                    name: name.into(),
                    prompt: "Check the run".into(),
                    agent: "eva".into(),
                    schedule: RoutineSchedule {
                        kind: ScheduleKind::AfterRun,
                        time: None,
                        hours: None,
                        when: Some(when),
                        on: None,
                    },
                    enabled,
                    plugins: Vec::new(),
                    sites: Vec::new(),
                    model: None,
                    browser: Default::default(),
                    send_result: None,
                    free_search: None,
                    apps_only: None,
                },
                &clock,
            )
            .unwrap()
        };

        let r_any = make("Any", AfterRunWhen::Any, true);
        let r_failed = make("Failed", AfterRunWhen::Failed, true);
        let r_done = make("Done", AfterRunWhen::Done, true);
        let r_disabled = make("Disabled", AfterRunWhen::Any, false);

        // 1. Boot baseline: a run already finished at start-up starts nothing.
        let boot_done = sample_wb_run("run-boot-1", "done", "Finished");
        let source = FakeRunSource::new(Some(vec![boot_done.clone()]));
        let mut watcher = RunWatcher::new();
        let rxs0 = tick_after_run(&cfg, &db, &mut watcher, &source, &clock, None);
        assert!(rxs0.is_empty(), "boot baseline must not start anything");
        assert!(list_runs(&db, &r_any.id, 10).is_empty());
        assert!(list_runs(&db, &r_failed.id, 10).is_empty());
        assert!(list_runs(&db, &r_done.id, 10).is_empty());

        // 2. A completed run starts `any` and `done`, NOT `failed` or `disabled`.
        let wb_done = sample_wb_run("run-new-done", "done", "Finished");
        source.set(Some(vec![boot_done.clone(), wb_done.clone()]));
        let rxs1 = tick_after_run(&cfg, &db, &mut watcher, &source, &clock, None);
        assert_eq!(rxs1.len(), 2);
        for rx in rxs1 {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
        assert_eq!(list_runs(&db, &r_any.id, 10).len(), 1);
        assert_eq!(list_runs(&db, &r_done.id, 10).len(), 1);
        assert!(list_runs(&db, &r_failed.id, 10).is_empty());
        assert!(list_runs(&db, &r_disabled.id, 10).is_empty());

        // Check wire shape of run-triggered CustomRoutineRun (`trigger` present, `scheduled_for` absent).
        let triggered_run = &list_runs(&db, &r_done.id, 10)[0];
        let v = serde_json::to_value(triggered_run).unwrap();
        assert!(v.get("scheduled_for").is_none());
        assert_eq!(
            v["trigger"],
            json!({ "kind": "run", "run_id": "run-new-done", "outcome": "done" })
        );

        // 3. A failed/blocked run starts `any` and `failed`, NOT `done`.
        let wb_fail = sample_wb_run("run-new-fail", "failed", "Blocked");
        source.set(Some(vec![boot_done.clone(), wb_done.clone(), wb_fail.clone()]));
        let rxs2 = tick_after_run(&cfg, &db, &mut watcher, &source, &clock, None);
        assert_eq!(rxs2.len(), 2);
        for rx in rxs2 {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
        assert_eq!(list_runs(&db, &r_any.id, 10).len(), 2);
        assert_eq!(list_runs(&db, &r_failed.id, 10).len(), 1);
        assert_eq!(list_runs(&db, &r_done.id, 10).len(), 1);
        assert_eq!(
            list_runs(&db, &r_failed.id, 10)[0].trigger,
            Some(RoutineRunTrigger::run("run-new-fail", "failed"))
        );

        // 4. Across a restart (brand-new RunWatcher initialized empty), already-handled runs do NOT start again.
        let mut restarted_watcher = RunWatcher::new();
        source.set(Some(Vec::new()));
        restarted_watcher.seed(&cfg, &source);
        source.set(Some(vec![wb_done.clone(), wb_fail.clone()]));
        let rxs3 = tick_after_run(&cfg, &db, &mut restarted_watcher, &source, &clock, None);
        assert!(rxs3.is_empty(), "must not restart for already-handled runs after restart");
        assert_eq!(list_runs(&db, &r_any.id, 10).len(), 2);

        // 5. Hourly cap: `r_any` already has 2 starts in this hour. Add 4 more -> 6 total starts.
        //    The 7th finished run within the hour is recorded as "skipped".
        for n in 3..=6 {
            clock.set_utc(t0 + ChronoDuration::minutes(n));
            let wb = sample_wb_run(&format!("run-cap-{n}"), "done", "Finished");
            source.set(Some(vec![wb]));
            let rxs = tick_after_run(&cfg, &db, &mut restarted_watcher, &source, &clock, None);
            for rx in rxs {
                let _ = rx.recv_timeout(Duration::from_secs(5));
            }
        }
        let any_runs_before_cap = list_runs(&db, &r_any.id, 20);
        assert_eq!(any_runs_before_cap.len(), 6);
        assert!(any_runs_before_cap.iter().all(|r| r.outcome != "skipped"));

        // 7th within the same hour -> skipped for r_any (r_done only had 5 starts so far, so r_done starts).
        clock.set_utc(t0 + ChronoDuration::minutes(10));
        source.set(Some(vec![sample_wb_run("run-cap-7", "done", "Finished")]));
        let rxs_cap = tick_after_run(&cfg, &db, &mut restarted_watcher, &source, &clock, None);
        for rx in rxs_cap {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
        let any_runs_after_cap = list_runs(&db, &r_any.id, 20);
        assert_eq!(any_runs_after_cap.len(), 7);
        assert_eq!(any_runs_after_cap[0].outcome, "skipped");
        assert_eq!(
            any_runs_after_cap[0].trigger,
            Some(RoutineRunTrigger::run("run-cap-7", "done"))
        );
        assert!(
            any_runs_after_cap[0].summary.contains("6 times in the last hour"),
            "{}",
            any_runs_after_cap[0].summary
        );

        // Advance clock by > 1 hour -> hourly cap window clears, next run starts again.
        clock.set_utc(t0 + ChronoDuration::minutes(70));
        source.set(Some(vec![sample_wb_run("run-cap-8", "done", "Finished")]));
        let rxs_after_hour = tick_after_run(&cfg, &db, &mut restarted_watcher, &source, &clock, None);
        assert!(!rxs_after_hour.is_empty());
        for rx in rxs_after_hour {
            let _ = rx.recv_timeout(Duration::from_secs(5));
        }
        let any_runs_later = list_runs(&db, &r_any.id, 20);
        assert_eq!(any_runs_later.len(), 8);
        assert_ne!(any_runs_later[0].outcome, "skipped");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keep_runs_prunes_finished_keeps_running_leaves_thread_and_clamps_minimum() {
        let mut cfg = crate::config::RoutinesConfig::default();
        assert_eq!(cfg.keep_runs, DEFAULT_KEEP_RUNS);
        assert_eq!(cfg.effective_keep_runs(), 200);
        cfg.keep_runs = 0;
        assert_eq!(cfg.effective_keep_runs(), MIN_KEEP_RUNS);
        cfg.keep_runs = 3;
        assert_eq!(cfg.effective_keep_runs(), MIN_KEEP_RUNS);
        cfg.keep_runs = 10;
        assert_eq!(cfg.effective_keep_runs(), 10);
        cfg.keep_runs = 42;
        assert_eq!(cfg.effective_keep_runs(), 42);

        let (dir, db) = temp_db();
        let t0 = DateTime::parse_from_rfc3339("2026-12-04T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let clock = FakeClock::fixed(t0, 0, "UTC");

        let view = create_routine(
            &db,
            ValidatedRoutine {
                name: "Hourly check".into(),
                prompt: "Check logs".into(),
                agent: "eva".into(),
                schedule: RoutineSchedule {
                    kind: ScheduleKind::Manual,
                    time: None,
                    hours: None,
                    when: None,
                    on: None,
                },
                enabled: true,
                plugins: Vec::new(),
                sites: Vec::new(),
                model: None,
                browser: Default::default(),
                send_result: None,
                free_search: None,
                apps_only: None,
            },
            &clock,
        )
        .unwrap();
        let rec = get_record(&db, &view.id).unwrap().unwrap();

        // Write a message into the routine's chat thread to verify pruning leaves threads alone.
        db.append_message_in_thread("eva", &rec.thread_id, "eva", "test", "First run answer")
            .unwrap();

        let make_run = |id: &str, outcome: &str, finished_at: Option<&str>| CustomRoutineRun {
            id: id.into(),
            routine_id: rec.id.clone(),
            scheduled_for: None,
            trigger: None,
            started_at: "2026-12-04T08:00:00Z".into(),
            finished_at: finished_at.map(str::to_string),
            outcome: outcome.into(),
            summary: format!("summary {id}"),
            thread_id: rec.thread_id.clone(),
            tools_used: Vec::new(),
            refused: Vec::new(),
            phone: String::new(),
        };

        // Insert one active running run first (lowest seq).
        insert_run(
            &db,
            &make_run("run-active", "running", None),
            &rec.name,
            None,
            3, // below minimum 10 -> clamped to 10
        )
        .unwrap();

        // Insert 15 finished runs with keep_runs = 3 (clamped to 10).
        for i in 1..=15 {
            insert_run(
                &db,
                &make_run(&format!("run-fin-{i:02}"), "done", Some("2026-12-04T08:01:00Z")),
                &rec.name,
                None,
                3,
            )
            .unwrap();
        }

        let runs = list_runs(&db, &rec.id, 100);
        // 10 newest finished runs + 1 still-running run = 11 total.
        assert_eq!(runs.len(), 11);
        assert!(
            runs.iter().any(|r| r.id == "run-active" && r.outcome == "running"),
            "running run must never be removed"
        );
        let finished_ids: Vec<&str> = runs
            .iter()
            .filter(|r| r.outcome != "running")
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(
            finished_ids,
            vec![
                "run-fin-15",
                "run-fin-14",
                "run-fin-13",
                "run-fin-12",
                "run-fin-11",
                "run-fin-10",
                "run-fin-09",
                "run-fin-08",
                "run-fin-07",
                "run-fin-06",
            ]
        );

        // Chat thread and its message remain untouched.
        let msgs = db.list_messages_for_thread("eva", &rec.thread_id, 20).unwrap();
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].content, "First run answer");

        // Finalizing the active run triggers pruning so only 10 finished runs remain.
        let _ = finalize_run(
            &db,
            "run-active",
            "done",
            "finished late",
            &[],
            &[],
            "2026-12-04T09:00:00Z",
            10,
        );
        let after_finalize = list_runs(&db, &rec.id, 100);
        assert_eq!(after_finalize.len(), 10);
        assert!(after_finalize.iter().all(|r| r.outcome != "running"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_all_runs_order_before_more_limit_bounds_and_deleted_routine() {
        let (dir, db) = temp_db();
        let t0 = DateTime::parse_from_rfc3339("2026-12-04T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let clock = FakeClock::fixed(t0, 0, "UTC");

        let make_routine = |name: &str| {
            let v = create_routine(
                &db,
                ValidatedRoutine {
                    name: name.into(),
                    prompt: "Check".into(),
                    agent: "eva".into(),
                    schedule: RoutineSchedule {
                        kind: ScheduleKind::Manual,
                        time: None,
                        hours: None,
                        when: None,
                        on: None,
                    },
                    enabled: true,
                    plugins: Vec::new(),
                    sites: Vec::new(),
                    model: None,
                    browser: Default::default(),
                    send_result: None,
                    free_search: None,
                    apps_only: None,
                },
                &clock,
            )
            .unwrap();
            get_record(&db, &v.id).unwrap().unwrap()
        };

        let r_alpha = make_routine("Alpha check");
        let r_beta = make_routine("Beta watch");

        let add = |rec: &CustomRoutineRecord, id: &str| {
            insert_run(
                &db,
                &CustomRoutineRun {
                    id: id.into(),
                    routine_id: rec.id.clone(),
                    scheduled_for: None,
                    trigger: None,
                    started_at: "2026-12-04T08:00:00Z".into(),
                    finished_at: Some("2026-12-04T08:00:05Z".into()),
                    outcome: "done".into(),
                    summary: format!("done {id}"),
                    thread_id: rec.thread_id.clone(),
                    tools_used: Vec::new(),
                    refused: Vec::new(),
                    phone: String::new(),
                },
                &rec.name,
                None,
                DEFAULT_KEEP_RUNS,
            )
            .unwrap();
        };

        add(&r_alpha, "r1");
        add(&r_beta, "r2");
        add(&r_alpha, "r3");
        add(&r_beta, "r4");
        add(&r_alpha, "r5");

        // Remove Alpha; its runs must remain in the cross-routine feed with their name.
        assert!(delete_routine(&db, &r_alpha.id).unwrap());

        let (page1, more1) = list_all_runs(&db, 2, None);
        assert!(more1);
        assert_eq!(page1.len(), 2);
        assert_eq!(page1[0].run.id, "r5");
        assert_eq!(page1[0].routine_name, "Alpha check");
        assert_eq!(page1[1].run.id, "r4");
        assert_eq!(page1[1].routine_name, "Beta watch");

        let (page2, more2) = list_all_runs(&db, 2, Some(&page1[1].run.id));
        assert!(more2);
        assert_eq!(page2.len(), 2);
        assert_eq!(page2[0].run.id, "r3");
        assert_eq!(page2[0].routine_name, "Alpha check");
        assert_eq!(page2[1].run.id, "r2");
        assert_eq!(page2[1].routine_name, "Beta watch");

        let (page3, more3) = list_all_runs(&db, 2, Some(&page2[1].run.id));
        assert!(!more3);
        assert_eq!(page3.len(), 1);
        assert_eq!(page3[0].run.id, "r1");
        assert_eq!(page3[0].routine_name, "Alpha check");

        // Unknown `before` id returns empty and more=false.
        let (empty, more_empty) = list_all_runs(&db, 10, Some("no-such-run"));
        assert!(empty.is_empty());
        assert!(!more_empty);

        // Limit bounds: 0 clamps to 1, 999 clamps to 200.
        let (one, more_one) = list_all_runs(&db, 0, None);
        assert_eq!(one.len(), 1);
        assert!(more_one);
        let (all, more_all) = list_all_runs(&db, 999, None);
        assert_eq!(all.len(), 5);
        assert!(!more_all);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn finished_outcome_is_failed_when_every_step_failed() {
        let step = |name: &str, summary: &str, failed: bool| ToolUsageRecord {
            allowed: false,
            name: name.into(),
            summary: summary.into(),
            duration_ms: 5,
            failed,
        };

        // Missing folder (single failed tool step, no refusal) -> failed with recorded tool error.
        let missing = [step("list_dir", "Could not list ~/notes", true)];
        assert_eq!(finished_outcome(&missing, &[]), "failed");
        assert_eq!(
            summarize_done_run("No todo items found.", &missing, &[]),
            "Could not list ~/notes. No todo items found."
        );

        // Multiple failed steps -> failed with first recorded failure reason.
        let both_failed = [
            step("list_dir", "Could not list ~/notes", true),
            step("read_file", "Could not read ~/notes/todo.md", true),
        ];
        assert_eq!(finished_outcome(&both_failed, &[]), "failed");
        assert_eq!(
            summarize_done_run("", &both_failed, &[]),
            "Could not list ~/notes."
        );

        // Planning tool succeeded, but the only real tool step failed -> failed.
        let plan_then_fail = [
            step("update_todo", "Updated checklist", false),
            step("read_file", "Could not read ~/notes/todo.md", true),
        ];
        assert_eq!(finished_outcome(&plan_then_fail, &[]), "failed");

        // A worker's report cannot turn an unread site into a successful check.
        let delegated = [step("task", "Started one worker", false)];
        let unread = [format!("{UNREAD_SITE}example.com")];
        assert_eq!(finished_outcome(&delegated, &unread), "failed");

        // An answer without any step.
        assert_eq!(finished_outcome(&[], &[]), "done");
        assert_eq!(summarize_done_run("Plain answer.", &[], &[]), "Plain answer.");

        // One step worked.
        let one_ok = [step("read_page", "Read example.com", false)];
        assert_eq!(finished_outcome(&one_ok, &[]), "done");

        // One worked and one failed.
        let mixed = [
            step("read_page", "Read example.com", false),
            step("read_file", "Could not read ~/notes/todo.md", true),
        ];
        assert_eq!(finished_outcome(&mixed, &[]), "done");
    }

    #[tokio::test]
    async fn api_draft_and_capabilities_report_honest_limits_and_warnings() {
        let (dir, db) = temp_db();
        let st = CustomRoutinesState {
            cfg: Arc::new(EvaConfig::default()),
            db,
            clock: Arc::new(FakeClock::fixed(Utc::now(), 0, "UTC")),
            plugin_loader: None,
        };

        // Sentence naming ~/notes -> warning is true and note states no folder / no commands.
        let resp = api_draft(
            State(st.clone()),
            HeaderMap::new(),
            Json(DraftInput {
                suggest_owner: false,
                free_search: false,
                text: "Every morning at 8, tell me what is on my todo list in ~/notes".into(),
                agent: None,
                plugins: None,
                sites: None,
                browser: None,
                schedule: None,
            }),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["capabilities"]["warning"], true);
        assert_eq!(body["capabilities"]["has_folder"], false);
        assert_eq!(body["capabilities"]["can_run_commands"], false);
        assert_eq!(
            body["capabilities"]["note"],
            "This routine has no folder of yours and cannot run commands. It can read the web and write you an answer."
        );

        // Plain web sentence -> quiet line (warning: false).
        let resp2 = api_capabilities(
            State(st),
            HeaderMap::new(),
            Json(CapabilitiesInput {
                apps_only: false,
                agent: Some("eva".into()),
                prompt: "Read https://example.com/releases and summarize changes".into(),
                schedule: Some(RawScheduleInput {
                    kind: "daily".into(),
                    time: Some("08:00".into()),
                    hours: None,
                    when: None,
                    on: None,
                }),
                plugins: Vec::new(),
                sites: Vec::new(),
                browser: Browser::Own,
            }),
        )
        .await;
        assert_eq!(resp2.status(), StatusCode::OK);
        let bytes2 = axum::body::to_bytes(resp2.into_body(), 16 * 1024).await.unwrap();
        let caps: RoutineCapabilities = serde_json::from_slice(&bytes2).unwrap();
        assert!(!caps.warning);
        assert!(!caps.has_folder);
        assert!(!caps.can_run_commands);
        assert!(caps.note.contains("no folder of yours and cannot run commands"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}

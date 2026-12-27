//! A routine that starts after another routine and is handed its result.
//!
//! When a run ends with a result, one line per routine that follows it is written here in the same
//! moment. The scheduler starts the followers from these lines, so a result starts a routine once
//! at most, a restart loses nothing, and a routine that is switched on later gets no old results.

use super::*;
use super::given::{self, Given, Start};

/// Longest result that is handed on.
const MAX_CHARS: usize = 12_000;
/// A result older than this starts nothing any more.
const MAX_AGE_HOURS: i64 = 24;
const KEEP: i64 = 20;
/// How a routine says that the next one has nothing to do.
pub(crate) const NOTHING: &str = "Nothing to hand on.";

pub(super) fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS routine_handovers (
            source_run TEXT NOT NULL,
            follower TEXT NOT NULL,
            source TEXT NOT NULL,
            source_name TEXT NOT NULL,
            text TEXT NOT NULL,
            private INTEGER NOT NULL DEFAULT 0,
            state TEXT NOT NULL DEFAULT 'waiting',
            reason TEXT NOT NULL DEFAULT '',
            at TEXT NOT NULL,
            run_id TEXT NOT NULL DEFAULT '',
            PRIMARY KEY(source_run, follower)
        );",
    )
    .map_err(|e| format!("routine_handovers schema init failed: {e}"))
}

/// The routine before this one, as the list shows it. No name means that it was deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct After {
    pub name: String,
    pub enabled: bool,
}

/// The last result that went from one routine to another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Handed {
    pub at: String,
    pub from: String,
    pub to: String,
    /// waiting | started | skipped
    pub state: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

fn plain(text: &str) -> String {
    text.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

/// Whether an answer is only the sentence that there is nothing to tell.
pub(super) fn nothing_new(answer: &str) -> bool {
    matches!(plain(answer).as_str(), "" | "nothing new" | "nothing new today" | "nothing to hand on" | "nothing to report")
}

/// Whether an answer leaves the next routine without work. It may say first what it looked at.
pub(super) fn nothing_to_hand_on(answer: &str) -> bool {
    let last = answer.trim().rsplit('\n').next().unwrap_or_default();
    let last = last.trim_end_matches(|c: char| !c.is_alphanumeric());
    let sentence = last.rsplit(['.', '!', '?', ':', ';']).next().unwrap_or(last);
    let sentence = plain(sentence);
    nothing_new(answer) || sentence.ends_with("nothing to hand on") && sentence.split_whitespace().count() <= 8
}

fn follows(rec: &CustomRoutineRecord, source: &str) -> bool {
    rec.schedule.kind == ScheduleKind::AfterRoutine && rec.schedule.on.as_deref() == Some(source)
}

fn followers(db: &EvaDb, source: &str) -> Vec<CustomRoutineRecord> {
    list_records(db).unwrap_or_default().into_iter().filter(|r| r.enabled && follows(r, source)).collect()
}

/// Whether `on` can start the routine `own`, which has no ID while it is being made.
pub(crate) fn check(db: &EvaDb, own: Option<&str>, on: &str) -> Result<(), String> {
    let mut at = get_record(db, on)?.ok_or("Choose a routine that exists. This one was deleted.")?;
    let first = at.name.clone();
    for _ in 0..=count_records(db)? {
        if own == Some(at.id.as_str()) {
            return Err(if on == at.id {
                "A routine cannot start after itself.".into()
            } else {
                format!("This would go round in a circle, because {first} already starts after this routine.")
            });
        }
        let before = at.schedule.on.clone().filter(|_| at.schedule.kind == ScheduleKind::AfterRoutine);
        match before.map(|id| get_record(db, &id)).transpose()?.flatten() {
            Some(rec) => at = rec,
            None => return Ok(()),
        }
    }
    Err("These routines already go round in a circle. Choose another start for one of them.".into())
}

/// The request of a routine, with a word about who gets the result besides its own chat.
pub(super) fn request(db: &EvaDb, rec: &CustomRoutineRecord, request: &str) -> String {
    let next: Vec<String> = followers(db, &rec.id).into_iter().map(|r| format!("\"{}\"", r.name)).collect();
    if next.is_empty() && rec.send_result {
        return format!(
            "{request}\n\nEva sends your whole answer to the person's phone chat by itself. If there is nothing worth telling them, answer only: Nothing new."
        );
    }
    if next.is_empty() {
        return request.to_owned();
    }
    format!(
        "{request}\n\nWhen you are done, Eva hands your answer to {}, which works on it by itself. Put the result and its links in the answer. If there is nothing worth handing on, say in one sentence what you checked and end with exactly: {NOTHING}",
        next.join(" and ")
    )
}

/// Whether what this routine reads is behind the person's sign-in, or its agent keeps off the
/// internet. When in doubt it is.
pub(super) fn reads_private(db: &EvaDb, rec: &CustomRoutineRecord) -> bool {
    let Ok(prefs) = crate::agent_spaces::load(db, &rec.agent) else { return true };
    !crate::agent_spaces::may_use_internet(prefs.as_ref())
        || !rec.sites.is_empty()
            && (rec.browser != Browser::Own || prefs.is_some_and(|p| p.options.keeps_signins()))
}

/// Whether an answer of this routine may hold text from the person's accounts or files, read by the
/// routine itself or by one before it. Such text is not shown outside Eva.
pub(crate) fn stays_inside(db: &EvaDb, rec: &CustomRoutineRecord) -> bool {
    let mut at = rec.clone();
    for _ in 0..=count_records(db).unwrap_or(0) {
        if !at.sites.is_empty() || !at.plugins.is_empty() || at.schedule.kind == ScheduleKind::NewFiles {
            return true;
        }
        let before = at.schedule.on.clone().filter(|_| at.schedule.kind == ScheduleKind::AfterRoutine);
        match before.map(|id| get_record(db, &id)) {
            None => return false,
            Some(Ok(Some(rec))) => at = rec,
            // Nobody knows any more what that one read.
            Some(_) => return true,
        }
    }
    true
}

/// Where the result of a run went.
pub(crate) struct Got {
    pub rec: CustomRoutineRecord,
    /// Its own run, once that has started.
    pub run: Option<CustomRoutineRun>,
    /// Why it did not start.
    pub skipped: String,
}

/// The routines that got the result of this run.
pub(crate) fn got(db: &EvaDb, run: &str) -> Vec<Got> {
    let rows = db.open_conn().map_err(|e| e.to_string()).and_then(|conn| {
        let mut q = conn
            .prepare("SELECT follower,state,reason,run_id FROM routine_handovers WHERE source_run=?1 ORDER BY rowid")
            .map_err(|e| e.to_string())?;
        let rows = q.query_map([run], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect::<Vec<(String, String, String, String)>>())
    });
    let rows = rows.unwrap_or_default().into_iter();
    rows.filter_map(|(follower, state, reason, run)| {
        let rec = get_record(db, &follower).ok().flatten()?;
        let skipped = if state == "skipped" { reason } else { String::new() };
        Some(Got { rec, run: get_run(db, &run), skipped })
    })
    .collect()
}

/// Whether another routine waits for the result of this run.
pub(crate) fn goes_on(db: &EvaDb, rec: &CustomRoutineRecord, run: &CustomRoutineRun) -> bool {
    run.outcome == "done" && !followers(db, &rec.id).is_empty()
}

/// Keep the result of a finished run for every routine that follows it.
pub(super) fn hand_on(db: &EvaDb, rec: &CustomRoutineRecord, run: &CustomRoutineRun, answer: &str, private: bool) {
    if run.outcome != "done" || nothing_to_hand_on(answer) {
        return;
    }
    let Ok(conn) = db.open_conn() else { return };
    let text = given::cut(answer.trim(), MAX_CHARS);
    for next in followers(db, &rec.id) {
        let _ = conn.execute(
            "INSERT OR IGNORE INTO routine_handovers(source_run,follower,source,source_name,text,private,at) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![run.id, next.id, rec.id, rec.name, text, private, now_iso()],
        );
        let _ = conn.execute(
            "DELETE FROM routine_handovers WHERE follower=?1 AND state!='waiting'
             AND rowid NOT IN (SELECT rowid FROM routine_handovers WHERE follower=?1 ORDER BY rowid DESC LIMIT ?2)",
            params![next.id, KEEP],
        );
    }
}

struct Waiting {
    source_run: String,
    follower: String,
    source: String,
    source_name: String,
    text: String,
    private: bool,
    at: String,
}

fn waiting(db: &EvaDb) -> Result<Vec<Waiting>, String> {
    let conn = db.open_conn()?;
    let mut q = conn
        .prepare("SELECT source_run,follower,source,source_name,text,private,at FROM routine_handovers WHERE state='waiting' ORDER BY rowid")
        .map_err(|e| e.to_string())?;
    let rows = q
        .query_map([], |r| {
            Ok(Waiting {
                source_run: r.get(0)?,
                follower: r.get(1)?,
                source: r.get(2)?,
                source_name: r.get(3)?,
                text: r.get(4)?,
                private: r.get(5)?,
                at: r.get(6)?,
            })
        })
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

impl Waiting {
    fn set(&self, db: &EvaDb, from: &str, state: &str, reason: &str, run: &str) -> bool {
        db.open_conn().is_ok_and(|c| {
            c.execute(
                "UPDATE routine_handovers SET state=?4,reason=?5,run_id=?6,text='' WHERE source_run=?1 AND follower=?2 AND state=?3",
                params![self.source_run, self.follower, from, state, reason, run],
            )
            .is_ok_and(|n| n == 1)
        })
    }

    fn skip(&self, db: &EvaDb, reason: &str) -> bool {
        self.set(db, "waiting", "skipped", reason, "")
    }

    fn old(&self, now: DateTime<Utc>) -> bool {
        DateTime::parse_from_rfc3339(&self.at)
            .map_or(true, |at| now - at.with_timezone(&Utc) > ChronoDuration::hours(MAX_AGE_HOURS))
    }
}

/// Start the routines that a result waits for.
pub(super) fn tick(
    cfg: &Arc<EvaConfig>,
    db: &EvaDb,
    clock: &dyn RoutineClock,
    loader: Option<Arc<dyn PluginLoader>>,
) -> Vec<mpsc::Receiver<CustomRoutineRun>> {
    let mut started = Vec::new();
    for line in waiting(db).unwrap_or_default() {
        let Ok(Some(rec)) = get_record(db, &line.follower) else {
            line.skip(db, "The next routine was deleted.");
            continue;
        };
        if !rec.enabled || !follows(&rec, &line.source) {
            line.skip(db, &format!("{} was switched off.", rec.name));
            continue;
        }
        if line.old(clock.now_utc()) {
            line.skip(db, "Eva could not start it within a day.");
            continue;
        }
        // The result waits until the routine is free.
        if is_running(&rec.id) || signing_in(db, &rec) {
            continue;
        }
        let trigger = RoutineRunTrigger {
            kind: "routine".into(),
            run_id: line.source_run.clone(),
            outcome: "done".into(),
            name: Some(line.source_name.clone()),
        };
        let slot = format!("routine-run:{}", line.source_run);
        let saved = loader.clone().or_else(|| default_plugin_loader(&db.data_dir()));
        steps::settle_chrome(db, saved.as_deref(), &rec);
        let waits = waits_for(db, &rec);
        if !waits.is_empty() {
            let reason = format!("{waits}.");
            if line.skip(db, &reason) {
                record_skipped(cfg, db, &rec, trigger, &slot, reason, clock);
            }
            continue;
        }
        // Taken before the start, so that nothing can start it twice.
        if !line.set(db, "waiting", "started", "", "") {
            continue;
        }
        let about = format!("The routine \"{}\" has just finished and hands you its result.", line.source_name);
        let start = Start {
            text: given::with(&request(db, &rec, &rec.prompt), &about, &line.text),
            given: if line.private { Given::Private } else { Given::Outside },
        };
        match start_custom_inner(cfg, db, &rec, None, Some(slot), Some(trigger), Some(start), clock, loader.clone()) {
            Ok(StartCustomResult::Started { run, done }) => {
                line.set(db, "started", "started", "", &run.id);
                started.push(done);
            }
            Ok(StartCustomResult::Skipped(run)) => {
                line.set(db, "started", "skipped", &run.summary, &run.id);
            }
            Ok(StartCustomResult::AlreadyRunning) => {
                line.set(db, "started", "skipped", "It was still running.", "");
            }
            Err(e) => {
                line.set(db, "started", "skipped", &e, "");
            }
        }
    }
    started
}

/// Say in the runs of a routine why nothing started.
pub(super) fn record_skipped(
    cfg: &EvaConfig,
    db: &EvaDb,
    rec: &CustomRoutineRecord,
    trigger: RoutineRunTrigger,
    slot: &str,
    summary: String,
    clock: &dyn RoutineClock,
) {
    let now = clock.now_utc().to_rfc3339_opts(SecondsFormat::Millis, true);
    let run = CustomRoutineRun {
        id: Uuid::new_v4().to_string(),
        routine_id: rec.id.clone(),
        scheduled_for: None,
        trigger: Some(trigger),
        started_at: now.clone(),
        finished_at: Some(now),
        outcome: "skipped".into(),
        summary,
        thread_id: rec.thread_id.clone(),
        tools_used: Vec::new(),
        refused: Vec::new(),
        phone: String::new(),
    };
    let _ = insert_run(db, &run, &rec.name, Some(slot), cfg.routines.effective_keep_runs());
}

pub(super) fn after(db: &EvaDb, rec: &CustomRoutineRecord) -> Option<After> {
    let on = rec.schedule.on.as_deref().filter(|_| rec.schedule.kind == ScheduleKind::AfterRoutine)?;
    let before = get_record(db, on).ok().flatten();
    Some(before.map_or(After { name: String::new(), enabled: false }, |r| After { name: r.name, enabled: r.enabled }))
}

/// The last hand-over from or to a routine.
pub(super) fn last(db: &EvaDb, rec: &CustomRoutineRecord) -> Option<Handed> {
    db.open_conn()
        .ok()?
        .query_row(
            "SELECT h.at,h.source_name,COALESCE(r.name,''),h.state,h.reason FROM routine_handovers h
             LEFT JOIN custom_routines r ON r.id=h.follower WHERE h.source=?1 OR h.follower=?1 ORDER BY h.rowid DESC LIMIT 1",
            [&rec.id],
            |r| Ok(Handed { at: r.get(0)?, from: r.get(1)?, to: r.get(2)?, state: r.get(3)?, reason: r.get(4)? }),
        )
        .optional()
        .ok()
        .flatten()
}

pub(super) fn forget(conn: &Connection, id: &str) {
    let _ = conn.execute("DELETE FROM routine_handovers WHERE source=?1 OR follower=?1", [id]);
}

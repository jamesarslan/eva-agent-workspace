//! What an agent or a routine still needs from the person: a sign-in to a site, a connected app,
//! a first run that worked. It is kept with the agent and the routine instead of in one card, so
//! every page shows the same and every step can be done again at any time.
use super::*;
use crate::custom_routines::{self, site_host, Browser, CustomRoutineRecord, CustomRoutineRun, ScheduleKind, SystemLocalClock};
use crate::harness_chat::PluginLoader;
use crate::my_chrome::Need;
use chrono::{DateTime, Utc};
use serde_json::Value;

pub(crate) mod api;
mod chrome;
mod talk;
pub(crate) use chrome::{browser_chosen, settle as settle_chrome};
#[cfg(test)]
pub(crate) use chrome::{check_sites, choose};
pub(crate) use talk::{attached, discuss, meant_here, prompt_block, routines_here};

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    SignIn,
    Connect,
    /// The person's Chrome, for a routine that reads there.
    Chrome,
    /// A sign-in in the person's Chrome.
    ChromeSite,
    FirstRun,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::SignIn => "sign_in",
            Self::Connect => "connect",
            Self::Chrome => "chrome",
            Self::ChromeSite => "chrome_site",
            Self::FirstRun => "first_run",
        }
    }
    fn parse(saved: &str) -> Self {
        let all = [Self::Connect, Self::Chrome, Self::ChromeSite];
        all.into_iter().find(|kind| kind.as_str() == saved).unwrap_or(Self::SignIn)
    }
}

/// `Open` holds the schedule of a routine back. `Failed` is a step to look at again, for a
/// routine that still did part of its work.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Open,
    Done,
    Failed,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct Step {
    pub kind: Kind,
    /// The site or the app. Empty for Chrome itself and for the first run.
    pub what: String,
    pub state: Status,
    /// Why it is not done, or `opened` while the person signs in.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// What helps with Chrome: `share`, `open`, `update`, `switch`, `connect` or `choose`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<&'static str>,
    pub changed: String,
}

/// The note of a sign-in whose window was opened. The person still has to say that they are done.
const OPENED: &str = "opened";
const STILL_ASKS: &str = "The site still asks for a sign-in.";
/// The person said so, and the site gave no clear answer.
const UNSURE: &str = "Eva could not check this sign-in. The next run shows whether it works.";
const NOT_CONNECTED: &str = "It is not connected yet.";
const ASKED: &str = "The site asked for a sign-in during a run.";
/// Set once the setups of an older Eva have their steps.
const UPGRADED: &str = "setup_steps_ready";

pub(crate) fn init(c: &Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS setup_steps(
            agent TEXT NOT NULL, routine TEXT NOT NULL DEFAULT '', kind TEXT NOT NULL, what TEXT NOT NULL,
            state TEXT NOT NULL, note TEXT NOT NULL DEFAULT '', changed TEXT NOT NULL,
            PRIMARY KEY(agent,routine,kind,what)
        );
        CREATE TABLE IF NOT EXISTS setup_chats(
            dot TEXT NOT NULL, thread TEXT NOT NULL, agent TEXT NOT NULL, routine TEXT NOT NULL,
            PRIMARY KEY(dot,thread)
        );",
    )
    .map_err(|_| STORE.to_owned())
}

/// The name under which a site keeps its sign-in. Slack shows its messages on a second address.
fn account_site(host: &str) -> String {
    match host.strip_prefix("www.").unwrap_or(host) {
        "app.slack.com" => "slack.com".into(),
        host => host.into(),
    }
}

/// Add the addresses that belong to the same sign-in and drop what is listed twice.
pub(super) fn whole_sites(sites: &mut Vec<String>) {
    let slack = sites.iter().any(|s| account_site(s) == "slack.com");
    if slack && !sites.iter().any(|s| s == "app.slack.com") {
        sites.push("app.slack.com".into());
    }
    let mut seen = BTreeSet::new();
    sites.retain(|s| seen.insert(s.clone()));
}

/// One entry for each sign-in among these sites.
pub(super) fn sign_ins(sites: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for site in sites.iter().map(|s| account_site(s)) {
        if !out.contains(&site) {
            out.push(site);
        }
    }
    out
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn from_row(r: &rusqlite::Row) -> rusqlite::Result<Step> {
    let kind = Kind::parse(&r.get::<_, String>(0)?);
    let state = match r.get::<_, String>(2)?.as_str() {
        "done" => Status::Done,
        "failed" => Status::Failed,
        _ => Status::Open,
    };
    let note: String = r.get(3)?;
    let need = Some(&note).filter(|_| kind == Kind::Chrome && state != Status::Done).map(|code| Need::named(code));
    Ok(Step {
        kind,
        what: r.get(1)?,
        state,
        next: need.map(Need::code),
        note: need.map_or(note, |need| format!("Waits for {}.", need.waits())),
        changed: r.get(4)?,
    })
}

/// The saved steps of an agent (`routine` empty) or of one routine.
fn saved(db: &EvaDb, agent: &str, routine: &str) -> Vec<Step> {
    let read = || -> rusqlite::Result<Vec<Step>> {
        let c = db.open_conn().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut q = c.prepare(
            "SELECT kind,what,state,note,changed FROM setup_steps WHERE agent=?1 AND routine=?2 ORDER BY rowid",
        )?;
        let rows = q.query_map([agent, routine], from_row)?;
        rows.collect()
    };
    read().unwrap_or_default()
}

/// Ask for these steps. A step that is already known keeps its state, so a sign-in that works is
/// never asked for twice. Returns the new ones.
pub(crate) fn need(db: &EvaDb, agent: &str, routine: &str, kind: &str, what: &[String]) -> Result<Vec<String>, String> {
    let c = db.open_conn()?;
    let mut added = Vec::new();
    for name in what {
        let new = c
            .execute(
                "INSERT INTO setup_steps VALUES(?1,?2,?3,?4,'open','',?5) ON CONFLICT DO NOTHING",
                params![agent, routine, kind, name, now()],
            )
            .map_err(|_| STORE)?;
        if new == 1 {
            added.push(name.clone());
        }
    }
    Ok(added)
}

/// Take back steps of a setup that could not be saved.
pub(super) fn take_back(db: &EvaDb, agent: &str, sites: &[String]) {
    let Ok(c) = db.open_conn() else { return };
    for site in sites {
        let _ = c.execute("DELETE FROM setup_steps WHERE agent=?1 AND routine='' AND what=?2", [agent, site.as_str()]);
    }
}

/// The sign-ins of an agent. Every routine it has shares them.
pub(crate) fn of_agent(db: &EvaDb, agent: &str) -> Vec<Step> {
    saved(db, agent, "")
}

/// The sign-ins and apps this routine needs.
pub(crate) fn of_routine(db: &EvaDb, rec: &CustomRoutineRecord) -> Vec<Step> {
    let own = rec.browser == Browser::Own;
    let sites = sign_ins(&rec.sites);
    let mut steps = if own { saved(db, &rec.agent, "") } else { Vec::new() };
    steps.extend(saved(db, &rec.agent, &rec.id));
    steps.retain(|s| match s.kind {
        Kind::Chrome => !own,
        Kind::ChromeSite => !own && sites.contains(&s.what),
        Kind::SignIn => sites.contains(&s.what),
        Kind::Connect | Kind::FirstRun => true,
    });
    steps
}

/// What is missing before a routine can read in the person's Chrome.
fn chrome_need(steps: &[Step]) -> Option<Need> {
    steps.iter().find_map(|s| s.next).map(Need::named)
}

/// What a routine waits for before it runs on its schedule, in words. Empty when it can run.
pub(crate) fn waits(steps: &[Step]) -> String {
    let (sites, apps) = named(steps, |state| state == Status::Open);
    let mut parts: Vec<String> = chrome_need(steps).map(|need| need.waits().to_owned()).into_iter().collect();
    if !sites.is_empty() {
        parts.push(format!("the sign-in to {}", list(&sites)));
    }
    if !apps.is_empty() {
        parts.push(format!("{} to be connected", list(&apps)));
    }
    if parts.is_empty() {
        return String::new();
    }
    format!("Waits for {}", parts.join(" and for "))
}

/// What the person still has to do, such as `sign in to slack.com`. Empty when nothing is missing.
pub(crate) fn missing(steps: &[Step]) -> String {
    let (sites, apps) = named(steps, |state| state != Status::Done);
    let mut parts: Vec<String> = chrome_need(steps).map(|need| need.todo().to_owned()).into_iter().collect();
    if !sites.is_empty() {
        parts.push(format!("sign in to {}", list(&sites)));
    }
    if !apps.is_empty() {
        parts.push(format!("connect {}", list(&apps)));
    }
    parts.join(" and ")
}

/// The sites and the apps of the steps in such a state.
fn named(steps: &[Step], wanted: impl Fn(Status) -> bool) -> (Vec<&str>, Vec<&str>) {
    let of = |kinds: &[Kind]| steps.iter().filter(|s| kinds.contains(&s.kind) && wanted(s.state)).map(|s| s.what.as_str()).collect();
    (of(&[Kind::SignIn, Kind::ChromeSite]), of(&[Kind::Connect]))
}

fn list(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

/// When the last step of a routine was done. A time that passed before that was waited for, not
/// missed.
pub(crate) fn ready_since(steps: &[Step]) -> Option<DateTime<Utc>> {
    let times = steps.iter().filter(|s| s.state == Status::Done);
    times.filter_map(|s| DateTime::parse_from_rfc3339(&s.changed).ok()).max().map(|at| at.with_timezone(&Utc))
}

/// What a site showed a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    Page,
    SignIn,
    /// Another site. Many sites do that to people who are not signed in.
    Elsewhere,
}

/// Note what a site showed a run, so its sign-in is asked for again when it has to be. `routine`
/// is named when it read in the person's Chrome, and empty for the agent's own browser.
pub(crate) fn site_answered(db: &EvaDb, agent: &str, routine: &str, host: &str, shown: Shown) {
    let site = account_site(host);
    let kind = if routine.is_empty() { Kind::SignIn } else { Kind::ChromeSite }.as_str();
    if routine.is_empty() && shown != Shown::Elsewhere {
        crate::agent_screen::seen_at_work(db, agent, host, shown == Shown::SignIn);
    }
    let Ok(c) = db.open_conn() else { return };
    if shown == Shown::SignIn {
        let _ = c.execute(
            "INSERT INTO setup_steps VALUES(?1,?5,?6,?2,'failed',?3,?4) ON CONFLICT DO NOTHING",
            params![agent, site, ASKED, now(), routine, kind],
        );
    }
    let _ = if shown == Shown::Page {
        c.execute(
            "UPDATE setup_steps SET state='done',note='',changed=?3
             WHERE agent=?1 AND routine=?4 AND kind=?5 AND what=?2 AND state<>'done'",
            params![agent, site, now(), routine, kind],
        )
    } else {
        c.execute(
            "UPDATE setup_steps SET state=CASE state WHEN 'open' THEN 'open' ELSE 'failed' END,note=?4,changed=?3
             WHERE agent=?1 AND routine=?5 AND kind=?6 AND what=?2",
            params![agent, site, now(), ASKED, routine, kind],
        )
    };
}

/// After a run: a sign-in that made it fail holds the schedule until it is done again. Returns
/// what the person has to do, if anything.
pub(crate) fn after_run(db: &EvaDb, rec: &CustomRoutineRecord, run: &CustomRoutineRun) -> Option<String> {
    if run.outcome == "failed" {
        let c = db.open_conn().ok()?;
        for site in sign_ins(&rec.sites) {
            let _ = c.execute(
                "UPDATE setup_steps SET state='open' WHERE agent=?1 AND what=?2 AND state='failed' AND changed>=?3
                 AND CASE WHEN ?4 THEN routine='' ELSE routine=?5 AND kind='chrome_site' END",
                params![rec.agent, site, run.started_at, rec.browser == Browser::Own, rec.id],
            );
        }
    }
    Some(missing(&of_routine(db, rec))).filter(|text| !text.is_empty())
}

/// Leave the button for the missing step under the answer of this run. A run that ended before
/// the model started has no answer, so it gets one here.
pub(crate) fn tell(db: &EvaDb, rec: &CustomRoutineRecord, run: &CustomRoutineRun, todo: &str) -> Result<(), String> {
    let notice = db::MessageNotice::about_setup(&rec.agent, &rec.id, todo);
    let c = db.open_conn()?;
    let answer: Option<i64> = c
        .query_row(
            "SELECT id FROM messages WHERE dot_id=?1 AND thread_id=?2 AND sender='assistant' AND created_at>=?3 ORDER BY id DESC LIMIT 1",
            params![rec.agent, rec.thread_id, run.started_at],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    match answer {
        Some(id) => db.add_notice(&c, id, notice),
        None => {
            let text = format!("This run did not finish: {}", run.summary);
            db.append_message_with_meta(&rec.agent, &rec.thread_id, "assistant", "", &text, &[notice], &[], 0).map(|_| ())
        }
    }
}

/// Nobody asks for these sites any more. A sign-in that works is kept.
pub(crate) fn release(db: &EvaDb, agent: &str, sites: &[String]) {
    let others = custom_routines::list_records(db).unwrap_or_default();
    let used: Vec<String> = others.iter().filter(|r| r.agent == agent && r.browser == Browser::Own).flat_map(|r| sign_ins(&r.sites)).collect();
    let gone: Vec<String> = sign_ins(sites).into_iter().filter(|s| !used.contains(s)).collect();
    if let Ok(c) = db.open_conn() {
        for site in gone {
            let _ = c.execute(
                "DELETE FROM setup_steps WHERE agent=?1 AND routine='' AND what=?2 AND state<>'done'",
                [agent, site.as_str()],
            );
        }
    }
}

pub(crate) fn forget_routine(db: &EvaDb, id: &str) {
    if let Ok(c) = db.open_conn() {
        let _ = c.execute("DELETE FROM setup_steps WHERE routine=?1", [id]);
        let _ = c.execute("DELETE FROM setup_chats WHERE routine=?1", [id]);
    }
}

/// The sign-in window of an agent was opened or closed. `answer` is what the screen returned: what
/// it knows about each site. A site that no setup asked for becomes a step once its sign-in works,
/// so a later routine does not ask for it again.
pub(crate) fn window(db: &EvaDb, agent: &str, answer: &Value) {
    let mut found: Vec<(String, &str, &str)> = Vec::new();
    for row in answer["sites"].as_array().into_iter().flatten() {
        let Some(host) = row["host"].as_str().and_then(site_host) else { continue };
        let (site, state) = (account_site(&host), row["state"].as_str().unwrap_or(""));
        let note = row["note"].as_str().unwrap_or("");
        match found.iter_mut().find(|(name, ..)| *name == site) {
            // Two addresses of one sign-in: the one that still asks decides.
            Some(entry) if state == "asks" => *entry = (site, state, note),
            Some(_) => (),
            None => found.push((site, state, note)),
        }
    }
    let works: Vec<String> = found.iter().filter(|(_, state, _)| *state == "signed_in").map(|(site, ..)| site.clone()).collect();
    let _ = need(db, agent, "", "sign_in", &works);
    let steps = saved(db, agent, "");
    let Ok(c) = db.open_conn() else { return };
    for (site, said, why) in found {
        let Some(step) = steps.iter().find(|s| s.what == site) else { continue };
        let (state, note) = match said {
            // Opening the window again does not undo a sign-in that works.
            "open" if step.state == Status::Done => continue,
            "open" => ("open", OPENED.to_owned()),
            "signed_in" => ("done", String::new()),
            "asks" => ("open", STILL_ASKS.to_owned()),
            "unknown" => ("done", format!("{UNSURE} {why}").trim_end().to_owned()),
            _ => ("open", why.to_owned()),
        };
        let _ = c.execute(
            "UPDATE setup_steps SET state=?3,note=?4,changed=?5 WHERE agent=?1 AND routine='' AND what=?2",
            params![agent, step.what, state, note, now()],
        );
    }
}

/// Give a routine the apps it waited for, as soon as they are connected.
pub(crate) fn connect_apps(db: &EvaDb, loader: Option<&dyn PluginLoader>, all: bool) {
    let read = || -> rusqlite::Result<Vec<(String, String)>> {
        let c = db.open_conn().map_err(|_| rusqlite::Error::InvalidQuery)?;
        let mut q = c.prepare("SELECT routine,what FROM setup_steps WHERE kind='connect' AND (?1 OR state<>'done')")?;
        let rows = q.query_map([all], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    };
    let waiting = read().unwrap_or_default();
    let Some(loader) = loader.filter(|_| !waiting.is_empty()) else { return };
    for (routine, app) in waiting {
        let account = setup::connected(loader, &app);
        let Ok(Some(rec)) = custom_routines::get_record(db, &routine) else { continue };
        let (state, note) = match account.map(|id| custom_routines::add_account(db, &rec, &id, loader)) {
            Some(Ok(())) => ("done", String::new()),
            Some(Err(why)) => ("failed", why),
            None => ("open", NOT_CONNECTED.to_owned()),
        };
        if let Ok(c) = db.open_conn() {
            let _ = c.execute(
                "UPDATE setup_steps SET state=?3,note=?4,changed=?5 WHERE routine=?1 AND what=?2 AND (state<>?3 OR note<>?4)",
                params![routine, app, state, note, now()],
            );
        }
    }
}

/// Whether the routine ever worked, from its runs.
fn first_run(db: &EvaDb, rec: &CustomRoutineRecord) -> Step {
    let runs = custom_routines::list_runs(db, &rec.id, 200);
    let ended: Vec<&CustomRoutineRun> =
        runs.iter().filter(|r| matches!(r.outcome.as_str(), "done" | "failed" | "interrupted")).collect();
    let worked = ended.iter().find(|r| r.outcome == "done");
    let (state, run) = match (worked, ended.first()) {
        (Some(run), _) => (Status::Done, Some(run)),
        (None, Some(run)) => (Status::Failed, Some(run)),
        _ => (Status::Open, None),
    };
    Step {
        kind: Kind::FirstRun,
        what: String::new(),
        state,
        note: run.filter(|_| state == Status::Failed).map(|r| r.summary.clone()).unwrap_or_default(),
        next: None,
        changed: run.and_then(|r| r.finished_at.clone()).unwrap_or_default(),
    }
}

/// Everything the pages show: each agent with its sign-ins, each routine with its steps.
pub(crate) fn overview(db: &EvaDb) -> Result<Value, String> {
    let clock = SystemLocalClock;
    let settings = super::overview(db)?;
    let made = talk::made_in_chat(db)?;
    let mut agents = serde_json::Map::new();
    for dot in db.list_dots()?.into_iter().filter(|d| d.enabled) {
        let steps = saved(db, &dot.id, "");
        let prefs = settings.get(&dot.id);
        agents.insert(dot.id.clone(), json!({
            "name": dot.name,
            "revision": prefs.map_or(0, |p| p.revision),
            "signing_in": db.screens.signing_in(&dot.id),
            "missing": missing(&steps),
            "steps": steps,
        }));
    }
    let mut routines = serde_json::Map::new();
    for rec in custom_routines::list_records(db)? {
        let mut steps = of_routine(db, &rec);
        let todo = missing(&steps);
        let waiting = if rec.enabled { waits(&steps) } else { String::new() };
        let from_chat = made.contains(&rec.id);
        let own_time = !matches!(rec.schedule.kind, ScheduleKind::AfterRoutine | ScheduleKind::PageChanges | ScheduleKind::NewFiles);
        // Without a result, a page or a file there is nothing to try it with.
        if own_time && (from_chat || !steps.is_empty()) {
            steps.push(first_run(db, &rec));
        }
        let last = custom_routines::last_run(db, &rec.id, false);
        routines.insert(rec.id.clone(), json!({
            "name": rec.name,
            "agent": rec.agent,
            "enabled": rec.enabled,
            "thread": rec.thread_id,
            "next_run_at": custom_routines::compute_next_run_at(db, &rec, &clock),
            "manual": rec.schedule.kind == custom_routines::ScheduleKind::Manual,
            "waits": waiting,
            "missing": todo,
            "after": rec.schedule.on.as_ref().filter(|_| rec.schedule.kind == ScheduleKind::AfterRoutine),
            "watches": custom_routines::watch::place_of(&rec),
            "browser": rec.browser,
            "sites": rec.sites,
            "steps": steps,
            "last": last.map(|run| json!({"outcome": run.outcome, "summary": run.summary, "at": run.started_at})),
        }));
    }
    Ok(json!({"agents": agents, "routines": routines}))
}

/// Get an agent ready for a sign-in: it keeps sign-ins only after the person asked for one.
/// Returns its revision.
pub(crate) fn allow_sign_in(db: &EvaDb, agent: &str) -> Result<i64, String> {
    db.get_dot(agent)?.ok_or(STALE)?;
    // An agent that nobody has changed yet has no saved settings.
    if let Some(prefs) = load(db, agent)? {
        if prefs.archived {
            return Err("Restore this agent first.".into());
        }
        if prefs.options.keep_signins && prefs.options.screen != Screen::Off {
            return Ok(prefs.revision);
        }
    }
    let edit = setup::allow_sign_in(db, agent)?;
    super::apply(db, edit)?;
    db.screens.invalidate(agent);
    Ok(load(db, agent)?.map_or(0, |p| p.revision))
}

/// Give an agent without a screen a private browser on this computer, as the person asked with one
/// press. Everything else about it stays as it was.
pub(crate) fn turn_on_browser(db: &EvaDb, agent: &str) -> Result<Preferences, String> {
    super::apply(db, setup::turn_on_browser(db, agent)?)?;
    db.screens.invalidate(agent);
    load(db, agent)?.ok_or_else(|| STALE.into())
}

/// Setups that an older Eva made have no steps yet. What is known about them comes from their
/// last run. Runs once, so a site that the person removes later stays removed.
pub(crate) fn upgrade(db: &EvaDb) -> Result<(), String> {
    let c = db.open_conn()?;
    let ready: bool = c
        .query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE key=?1)", [UPGRADED], |r| r.get(0))
        .map_err(|_| STORE)?;
    if ready {
        return Ok(());
    }
    for (done, created) in talk::finished_setups(&c)? {
        let names = |key: &str| -> Vec<String> {
            done[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
        };
        let agent = done["agent"]["id"].as_str().unwrap_or_default();
        if db.get_dot(agent)?.is_none() {
            continue;
        }
        let mut sign_in: Vec<String> = names("sign_in").iter().filter_map(|s| site_host(s)).collect();
        let routine = custom_routines::get_record(db, done["routine"]["id"].as_str().unwrap_or_default())?;
        let runs = routine.as_ref().map(|r| custom_routines::list_runs(db, &r.id, 1)).unwrap_or_default();
        if let Some(rec) = &routine {
            let mut sites = rec.sites.clone();
            sites.extend(sign_in.iter().cloned());
            whole_sites(&mut sites);
            if sites != rec.sites && sites.len() <= custom_routines::MAX_SITES {
                custom_routines::set_sites(db, &rec.id, &sites)?;
            }
            if sign_in.is_empty() {
                sign_in = sites;
            }
            need(db, agent, &rec.id, "connect", &names("connect"))?;
        }
        let pressed: bool = c
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM audit_log WHERE action='agent_screen' AND detail=?1 AND unixepoch(created_at)>=?2)",
                params![format!("agent={agent} action=signed_in"), created],
                |r| r.get(0),
            )
            .unwrap_or(false);
        let worked = runs.first().is_some_and(|r| r.outcome == "done");
        for site in need(db, agent, "", "sign_in", &sign_ins(&sign_in))? {
            let asked = |line: &String| {
                let host = line.strip_prefix(custom_routines::UNREAD_SITE).and_then(|rest| rest.split(':').next());
                host.is_some_and(|host| account_site(host) == site)
            };
            let (state, note) = match runs.first() {
                Some(run) if run.refused.iter().any(asked) => (if worked { "failed" } else { "open" }, ASKED),
                Some(_) if worked => ("done", ""),
                _ => ("open", if pressed { OPENED } else { "" }),
            };
            c.execute(
                "UPDATE setup_steps SET state=?3,note=?4 WHERE agent=?1 AND routine='' AND what=?2",
                params![agent, site, state, note],
            )
            .map_err(|_| STORE)?;
        }
    }
    c.execute(
        "INSERT INTO settings(key,value,updated_at,updated_by) VALUES(?1,'1',?2,'eva-d')",
        params![UPGRADED, now()],
    )
    .map_err(|_| STORE)?;
    Ok(())
}

#[cfg(test)]
mod tests;

//! Skills that Eva writes for herself and keeps improving. Each is a folder of one agent in Eva's
//! data folder, with SKILL.md and a few supporting files. Every change is recorded with the text
//! before and after it, so a person can see it and take it back. What the person locked or put away
//! stays as it is, and nothing here is ever deleted for good without a person.
use super::*;
use rusqlite::Row;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub(crate) mod api;
mod check;
mod theirs;
pub(crate) mod tool;

pub(crate) use check::SKILL;

/// Kind of the notice under an answer. The page reads what it is about from here.
pub(crate) const NOTICE: &str = "skill_learned";

/// Name inside the skill's folder and its text.
pub(crate) type Files = BTreeMap<String, String>;

/// Skills one agent has in use. More would only fill the list that every request carries.
const MOST: usize = 60;
const KEEP_CHANGES: usize = 20;
const KEEP_DRAFTS: usize = 20;
/// Not used for so many days: first marked, then put away.
const MARK_AFTER: i64 = 30;
const AWAY_AFTER: i64 = 60;
const FOLDER: &str = "Could not read Eva's own skills. Check the data folder.";
const SAVE: &str = "Could not save this skill. Check the space in the data folder.";
const GONE: &str = "This skill is not there any more. Reload the page.";
const MOVED_ON: &str = "The skill changed after this. Open it under Skills and undo its last change first.";

pub(crate) fn init(c: &Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS own_skills(
            agent TEXT NOT NULL, name TEXT NOT NULL, locked INTEGER NOT NULL DEFAULT 0, away INTEGER NOT NULL DEFAULT 0,
            touched TEXT NOT NULL, PRIMARY KEY(agent,name)
        ) WITHOUT ROWID;
        CREATE TABLE IF NOT EXISTS own_skill_changes(
            id TEXT PRIMARY KEY, agent TEXT NOT NULL, name TEXT NOT NULL, what TEXT NOT NULL, by TEXT NOT NULL,
            place TEXT NOT NULL, thread TEXT NOT NULL, turn TEXT NOT NULL, message INTEGER NOT NULL,
            before TEXT NOT NULL, after TEXT NOT NULL, state TEXT NOT NULL, reason TEXT NOT NULL, created INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS own_skill_changes_by_skill ON own_skill_changes(agent,name,created DESC);
        CREATE INDEX IF NOT EXISTS own_skill_changes_by_place ON own_skill_changes(place,thread);",
    ).map_err(|_| STORE.to_owned())
}

/// Whether Eva learns by herself. One choice for all agents. A single agent can still be left out.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Learning {
    #[default]
    On,
    /// Everything waits as a draft until the person saves it.
    Ask,
    Off,
}

const SETTING: &str = "skills.learning";

impl Learning {
    fn word(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Ask => "ask",
            Self::Off => "off",
        }
    }

    pub(crate) fn chosen(db: &EvaDb) -> Self {
        let saved: Option<String> = db.open_conn().ok()
            .and_then(|c| c.query_row("SELECT value FROM settings WHERE key=?1", [SETTING], |r| r.get(0)).optional().ok()?);
        match saved.as_deref() {
            Some("ask") => Self::Ask,
            Some("off") => Self::Off,
            _ => Self::On,
        }
    }

    /// The choice as it counts for one agent.
    pub(crate) fn of(db: &EvaDb, prefs: Option<&Preferences>) -> Self {
        if prefs.is_some_and(|p| p.archived || p.options.disable_learning) { Self::Off } else { Self::chosen(db) }
    }

    fn save(self, db: &EvaDb, actor: &str) -> Result<(), String> {
        db.open_conn()?.execute(
            "INSERT INTO settings(key,value,updated_at,updated_by) VALUES (?1,?2,?3,?4)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value,updated_at=excluded.updated_at,updated_by=excluded.updated_by",
            params![SETTING, self.word(), chrono::Utc::now().to_rfc3339(), actor],
        ).map_err(|_| STORE)?;
        db.append_audit(actor, "skills_learning", self.word());
        Ok(())
    }
}

/// Who made a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    /// The agent during its work.
    Work,
    /// The look back after an answer.
    LookBack,
    Person,
}

impl By {
    fn word(self) -> &'static str {
        match self {
            Self::Work => "work",
            Self::LookBack => "look_back",
            Self::Person => "person",
        }
    }
}

/// The conversation a change came from, so that the person sees it there.
#[derive(Clone, Debug, Default)]
pub(crate) struct Origin {
    /// `chat` or `work`.
    pub(crate) place: &'static str,
    /// The chat or the Work session.
    pub(crate) thread: String,
    /// The turn that runs now. Its answer has no number yet.
    pub(crate) turn: String,
    /// The answer that a look back was about.
    pub(crate) message: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Skill {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) files: Files,
    pub(crate) locked: bool,
    /// Put away by the person.
    pub(crate) away: bool,
    /// Days since it was last used, changed or brought back.
    pub(crate) idle: i64,
    /// A routine names it.
    pub(crate) wanted: bool,
}

impl Skill {
    pub(crate) fn text(&self) -> &str {
        self.files.get(SKILL).map_or("", String::as_str)
    }
    fn kept(&self) -> bool {
        self.locked || self.wanted
    }
    /// Not used for a month. Only a mark.
    fn stale(&self) -> bool {
        self.idle >= MARK_AFTER && !self.kept()
    }
    /// Nobody used it for two months, so it is out of the way until somebody wants it.
    fn resting(&self) -> bool {
        self.idle >= AWAY_AFTER && !self.kept()
    }
    pub(crate) fn in_use(&self) -> bool {
        !self.away && !self.resting()
    }
}

/// One recorded change, or a draft that waits for the person.
#[derive(Clone, Debug)]
pub(crate) struct Change {
    pub(crate) id: String,
    pub(crate) agent: String,
    pub(crate) name: String,
    pub(crate) what: String,
    by: String,
    place: String,
    thread: String,
    before: Option<Files>,
    after: Option<Files>,
    /// `done`, `undone`, `waiting` or `discarded`.
    pub(crate) state: String,
    pub(crate) reason: String,
    created: i64,
}

impl Change {
    fn read(r: &Row<'_>) -> rusqlite::Result<Self> {
        let files = |i| -> rusqlite::Result<Option<Files>> { Ok(serde_json::from_str(&r.get::<_, String>(i)?).unwrap_or_default()) };
        Ok(Self {
            id: r.get(0)?, agent: r.get(1)?, name: r.get(2)?, what: r.get(3)?, by: r.get(4)?, place: r.get(5)?, thread: r.get(6)?,
            before: files(7)?, after: files(8)?, state: r.get(9)?, reason: r.get(10)?, created: r.get(11)?,
        })
    }

    pub(crate) fn waits(&self) -> bool {
        self.state == "waiting"
    }

    /// The line under an answer or in a session.
    pub(crate) fn line(&self) -> String {
        if self.waits() {
            format!("Skill to check: {}", self.name)
        } else if self.what == "put_away" {
            format!("Put away: {}", self.name)
        } else {
            format!("Learned: {}", self.name)
        }
    }

    /// What it is about, for the person and for a model: the description of a new skill, else the new lines, cut short.
    pub(crate) fn summary(&self) -> String {
        let created = self.after.as_ref().filter(|_| self.before.is_none()).and_then(|files| files.get(SKILL));
        if let Some(Ok((_, description))) = created.map(|text| eva_harness::skills::parse_skill_front_matter(text)) {
            return description.chars().take(300).collect();
        }
        let none = Files::new();
        let (before, after) = (self.before.as_ref().unwrap_or(&none), self.after.as_ref().unwrap_or(&none));
        let new = after.iter().flat_map(|(file, text)| {
            let old = before.get(file).map_or("", String::as_str);
            text.lines().filter(move |line| !line.trim().is_empty() && !old.lines().any(|l| l == *line))
        });
        new.collect::<Vec<_>>().join(" ").chars().take(300).collect()
    }
}

const CHANGE: &str = "SELECT id,agent,name,what,by,place,thread,before,after,state,reason,created FROM own_skill_changes";

/// Reading a skill, comparing it and writing it back is one step.
fn one_at_a_time() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The folder with the skills of one agent. `None` for a name that is no plain folder name.
fn home(db: &EvaDb, agent: &str) -> Option<PathBuf> {
    check::plain_name(agent).then(|| db.data_dir().join("skills").join(agent))
}

fn folder(db: &EvaDb, agent: &str, name: &str) -> Result<PathBuf, String> {
    home(db, agent).filter(|_| check::plain_name(name)).map(|dir| dir.join(name)).ok_or_else(|| GONE.into())
}

/// The text files of one skill folder. Links and anything unexpected are left out.
fn read_files(dir: &Path) -> Option<Files> {
    let is_dir = |p: &Path| fs::symlink_metadata(p).is_ok_and(|m| m.is_dir());
    if !is_dir(dir) {
        return None;
    }
    let mut files = Files::new();
    for (inside, at) in std::iter::once(("", dir.to_path_buf())).chain(check::FOLDERS.map(|f| (f, dir.join(f)))) {
        if !is_dir(&at) {
            continue;
        }
        for entry in fs::read_dir(&at).ok()?.flatten() {
            if !entry.file_type().is_ok_and(|t| t.is_file()) {
                continue;
            }
            let Ok(file) = entry.file_name().into_string() else { continue };
            let name = if inside.is_empty() { file } else { format!("{inside}/{file}") };
            if name == SKILL || check::supporting(&name) {
                if let Ok(text) = fs::read_to_string(entry.path()) {
                    files.insert(name, text);
                }
            }
        }
    }
    files.contains_key(SKILL).then_some(files)
}

/// Make the folder hold exactly `after`. Each file is written beside its place and moved there.
fn write_files(dir: &Path, after: Option<&Files>) -> std::io::Result<()> {
    let Some(files) = after else {
        return match fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    };
    for (name, text) in files {
        let path = dir.join(name);
        let parent = path.parent().unwrap_or(dir);
        fs::create_dir_all(parent)?;
        let part = parent.join(format!(".{}.part", uuid::Uuid::new_v4().simple()));
        fs::write(&part, text)?;
        fs::rename(&part, &path)?;
    }
    for name in read_files(dir).unwrap_or_default().keys().filter(|name| !files.contains_key(*name)) {
        fs::remove_file(dir.join(name))?;
    }
    Ok(())
}

fn today() -> chrono::NaiveDate {
    chrono::Utc::now().date_naive()
}

/// Every own skill of an agent, also those that are put away.
pub(crate) fn list(db: &EvaDb, agent: &str) -> Result<Vec<Skill>, String> {
    let Some(home) = home(db, agent).filter(|dir| dir.is_dir()) else { return Ok(Vec::new()) };
    let c = db.open_conn()?;
    let routines = routine_texts(&c, agent);
    let mut skills = Vec::new();
    for entry in fs::read_dir(home).map_err(|_| FOLDER)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        let Some(files) = check::plain_name(&name).then(|| read_files(&entry.path())).flatten() else { continue };
        let Ok((_, description)) = eva_harness::skills::parse_skill_front_matter(&files[SKILL]) else { continue };
        skills.push(described(&c, agent, name, description, files, &routines)?);
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(skills)
}

fn described(c: &Connection, agent: &str, name: String, description: String, files: Files, routines: &[String]) -> Result<Skill, String> {
    let known: Option<(bool, bool, String)> = c.query_row(
        "SELECT locked,away,touched FROM own_skills WHERE agent=?1 AND name=?2", [agent, &name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).optional().map_err(|_| STORE)?;
    if known.is_none() {
        // A folder that came back from a backup starts to count today.
        c.execute("INSERT OR IGNORE INTO own_skills(agent,name,touched) VALUES (?1,?2,?3)", params![agent, name, today().to_string()]).map_err(|_| STORE)?;
    }
    let (locked, away, touched) = known.unwrap_or_else(|| (false, false, today().to_string()));
    let used = usage(c, agent, &name)?.1;
    let last = [Some(touched), used].into_iter().flatten().filter_map(|day| day.parse::<chrono::NaiveDate>().ok()).max();
    let idle = last.map_or(0, |day| (today() - day).num_days());
    let wanted = routines.iter().any(|text| text.contains(&name));
    Ok(Skill { name, description, files, locked, away, idle, wanted })
}

/// How often a skill was opened in the last 90 days, and when last.
fn usage(c: &Connection, agent: &str, name: &str) -> Result<(u64, Option<String>), String> {
    c.query_row("SELECT COALESCE(SUM(replies),0),MAX(day) FROM agent_usage WHERE agent=?1 AND skill=?2", [agent, name], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|_| STORE.into())
}

/// What the routines of an agent are told to do.
fn routine_texts(c: &Connection, agent: &str) -> Vec<String> {
    c.prepare("SELECT prompt FROM custom_routines WHERE agent=?1")
        .and_then(|mut q| q.query_map([agent], |r| r.get(0))?.collect())
        .unwrap_or_default()
}

pub(crate) fn find(db: &EvaDb, agent: &str, name: &str) -> Option<Skill> {
    list(db, agent).ok()?.into_iter().find(|s| s.name == name)
}

pub(crate) fn is_own(db: &EvaDb, agent: &str, name: &str) -> bool {
    folder(db, agent, name).is_ok_and(|dir| dir.join(SKILL).is_file())
}

/// Add the own skills to what an agent can open. A chat with a smaller selection of its own, `limit`,
/// than the agent has keeps to that. Never call this where somebody else than the person can ask.
pub(crate) fn offer(db: &EvaDb, agent: &str, prefs: Option<&Preferences>, limit: Option<&[String]>, skills: &mut Vec<eva_turns::SkillSource>) {
    let approved = prefs.and_then(|p| p.options.tools.as_ref()).map(|tools| tools.skills.as_slice());
    if limit.is_some() && limit != approved {
        return;
    }
    for skill in list(db, agent).unwrap_or_default() {
        if !skill.in_use() || skills.iter().any(|s| s.name == skill.name) {
            continue;
        }
        let Ok(dir) = folder(db, agent, &skill.name) else { continue };
        skills.push(eva_turns::SkillSource::new(skill.name.clone(), skill.description.clone(), move |path| {
            let files = read_files(&dir).ok_or("This skill was put away. Go on without it.")?;
            read_one(&files, path.unwrap_or(SKILL))
        }));
    }
}

/// One file of a skill. SKILL.md also says which other files there are.
fn read_one(files: &Files, path: &str) -> Result<String, String> {
    let path = path.trim().trim_start_matches("./");
    let path = if path.is_empty() { SKILL } else { path };
    let Some(text) = files.get(path) else {
        return Err(format!("This skill has no file {path}. It has: {}.", files.keys().cloned().collect::<Vec<_>>().join(", ")));
    };
    let others: Vec<_> = files.keys().filter(|name| *name != SKILL).cloned().collect();
    if path != SKILL || others.is_empty() {
        return Ok(text.clone());
    }
    let scripts = if others.iter().any(|name| name.starts_with("scripts/")) {
        " Commands cannot run a script from here. Read it, write a copy into the project folder and run that."
    } else {
        ""
    };
    Ok(format!("{text}\n\n(Other files of this skill, to open with read_skill and path: {}.{scripts})", others.join(", ")))
}

/// What a change is about, before anybody decided about it.
pub(crate) struct Proposal<'a> {
    pub(crate) agent: &'a str,
    pub(crate) name: &'a str,
    pub(crate) what: &'static str,
    /// The files it starts from. `None` for a new skill.
    pub(crate) before: Option<Files>,
    pub(crate) after: Files,
    pub(crate) by: By,
    pub(crate) origin: &'a Origin,
    /// Why a person has to look at it first, whatever it says.
    pub(crate) wait: Option<&'static str>,
}

/// Save a change of an own skill, or keep it as a draft when something speaks against it.
pub(crate) fn save(db: &EvaDb, p: Proposal<'_>) -> Result<Change, String> {
    let before = p.before;
    let checked = check::files(db, p.name, p.after)?;
    let reasons: Vec<&str> = p.wait.into_iter().chain(checked.reasons).collect();
    let _guard = one_at_a_time();
    let mut change = Change {
        id: uuid::Uuid::new_v4().simple().to_string(), agent: p.agent.into(), name: p.name.into(), what: p.what.into(),
        by: p.by.word().into(), place: p.origin.place.into(), thread: p.origin.thread.clone(), before, after: Some(checked.files),
        state: if reasons.is_empty() { "done" } else { "waiting" }.into(), reason: reasons.join(" "), created: chrono::Utc::now().timestamp(),
    };
    let dir = folder(db, p.agent, p.name)?;
    if read_files(&dir) != change.before {
        return Err("This skill changed in the meantime. Read it again before you change it.".into());
    }
    if change.before == change.after {
        return Err("Nothing would change in this skill.".into());
    }
    if change.before.is_none() && list(db, p.agent)?.iter().filter(|s| s.in_use()).count() >= MOST {
        return Err(format!("You keep {MOST} skills already. Add this to the closest one, or put one away first."));
    }
    record(db, &mut change, p.origin)?;
    Ok(change)
}

/// Take a skill out of use. The files stay.
pub(crate) fn put_away(db: &EvaDb, agent: &str, name: &str, by: By, origin: &Origin) -> Result<Change, String> {
    let _guard = one_at_a_time();
    let skill = find(db, agent, name).ok_or(GONE)?;
    if skill.away {
        return Err("This skill is put away already.".into());
    }
    let mut change = Change {
        id: uuid::Uuid::new_v4().simple().to_string(), agent: agent.into(), name: name.into(), what: "put_away".into(), by: by.word().into(),
        place: origin.place.into(), thread: origin.thread.clone(), before: Some(skill.files.clone()), after: Some(skill.files),
        state: "done".into(), reason: String::new(), created: chrono::Utc::now().timestamp(),
    };
    record(db, &mut change, origin)?;
    Ok(change)
}

/// Write down a change and, when it counts at once, the files too. The caller holds the lock.
fn record(db: &EvaDb, change: &mut Change, origin: &Origin) -> Result<(), String> {
    let json = |files: &Option<Files>| serde_json::to_string(files).map_err(|_| SAVE.to_owned());
    let mut c = db.open_conn()?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORE)?;
    if change.waits() {
        // The same draft twice helps nobody.
        t.execute("DELETE FROM own_skill_changes WHERE agent=?1 AND name=?2 AND state='waiting'", [&change.agent, &change.name]).map_err(|_| STORE)?;
    }
    t.execute(
        "INSERT INTO own_skill_changes(id,agent,name,what,by,place,thread,turn,message,before,after,state,reason,created)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
        params![change.id, change.agent, change.name, change.what, change.by, change.place, change.thread, origin.turn, origin.message,
            json(&change.before)?, json(&change.after)?, change.state, change.reason, change.created],
    ).map_err(|_| STORE)?;
    for (waiting, keep) in [(false, KEEP_CHANGES), (true, KEEP_DRAFTS)] {
        // Drafts count for the agent, saved changes for each skill.
        t.execute("DELETE FROM own_skill_changes WHERE agent=?1 AND (state='waiting')=?2 AND (?2 OR name=?3) AND id NOT IN
              (SELECT id FROM own_skill_changes WHERE agent=?1 AND (state='waiting')=?2 AND (?2 OR name=?3) ORDER BY created DESC,rowid DESC LIMIT ?4)",
            params![change.agent, waiting, change.name, keep]).map_err(|_| STORE)?;
    }
    if change.state == "done" {
        carry_out(db, &t, change, false)?;
    }
    t.commit().map_err(|_| STORE.into())
}

/// Bring the files and the state in line with a change, or with its opposite.
fn carry_out(db: &EvaDb, t: &Connection, change: &Change, back: bool) -> Result<(), String> {
    let away = change.what == "put_away" && !back;
    t.execute(
        "INSERT INTO own_skills(agent,name,away,touched) VALUES (?1,?2,?3,?4)
         ON CONFLICT(agent,name) DO UPDATE SET away=excluded.away,touched=excluded.touched",
        params![change.agent, change.name, away, today().to_string()],
    ).map_err(|_| STORE)?;
    if change.before == change.after {
        return Ok(());
    }
    let dir = folder(db, &change.agent, &change.name)?;
    let (from, to) = if back { (&change.after, &change.before) } else { (&change.before, &change.after) };
    write_files(&dir, to.as_ref()).map_err(|_| {
        // Half a skill is worse than the old one.
        let _ = write_files(&dir, from.as_ref());
        SAVE.to_owned()
    })
}

pub(crate) fn change(db: &EvaDb, id: &str) -> Result<Change, String> {
    db.open_conn()?.query_row(&format!("{CHANGE} WHERE id=?1"), [id], Change::read).optional().map_err(|_| STORE)?.ok_or_else(|| GONE.into())
}

/// Take back one change. Refused once the skill was changed again.
pub(crate) fn undo(db: &EvaDb, id: &str) -> Result<Change, String> {
    settle(db, id, "done", "undone", true)
}

/// Save a waiting draft. The person saw it with the reason why it waited.
fn accept(db: &EvaDb, id: &str) -> Result<Change, String> {
    settle(db, id, "waiting", "done", false)
}

fn settle(db: &EvaDb, id: &str, from: &str, to: &str, back: bool) -> Result<Change, String> {
    let _guard = one_at_a_time();
    let mut change = change(db, id)?;
    if change.state != from {
        return Err(if back { "This was already taken back." } else { "This draft was already decided." }.into());
    }
    let now = read_files(&folder(db, &change.agent, &change.name)?);
    if now != *(if back { &change.after } else { &change.before }) {
        return Err(if back { MOVED_ON } else { "The skill changed after this draft was written, so it no longer fits. Discard it." }.into());
    }
    let mut c = db.open_conn()?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORE)?;
    t.execute("UPDATE own_skill_changes SET state=?2 WHERE id=?1", [id, to]).map_err(|_| STORE)?;
    carry_out(db, &t, &change, back)?;
    t.commit().map_err(|_| STORE)?;
    change.state = to.into();
    Ok(change)
}

fn discard(db: &EvaDb, id: &str) -> Result<(), String> {
    let done = db.open_conn()?.execute("UPDATE own_skill_changes SET state='discarded' WHERE id=?1 AND state='waiting'", [id]).map_err(|_| STORE)?;
    if done == 1 { Ok(()) } else { Err("This draft was already decided.".into()) }
}

/// Lock or unlock a skill, put it away or bring it back.
fn mark(db: &EvaDb, agent: &str, name: &str, column: &str, on: bool) -> Result<(), String> {
    let _guard = one_at_a_time();
    if !is_own(db, agent, name) {
        return Err(GONE.into());
    }
    let c = db.open_conn()?;
    c.execute(
        &format!("INSERT INTO own_skills(agent,name,{column},touched) VALUES (?1,?2,?3,?4)
            ON CONFLICT(agent,name) DO UPDATE SET {column}=excluded.{column},touched=excluded.touched"),
        params![agent, name, on, today().to_string()],
    ).map_err(|_| STORE)?;
    if column == "away" && !on {
        c.execute("UPDATE own_skill_changes SET state='undone' WHERE agent=?1 AND name=?2 AND what='put_away' AND state='done'", [agent, name]).map_err(|_| STORE)?;
    }
    Ok(())
}

fn changes(db: &EvaDb, filter: &str, values: impl rusqlite::Params) -> Result<Vec<Change>, String> {
    let c = db.open_conn()?;
    let mut q = c.prepare(&format!("{CHANGE} WHERE {filter} ORDER BY created DESC,rowid DESC")).map_err(|_| STORE)?;
    let rows = q.query_map(values, Change::read).map_err(|_| STORE)?;
    rows.collect::<Result<_, _>>().map_err(|_| STORE.into())
}

/// Changes of one skill, newest first.
fn history(db: &EvaDb, agent: &str, name: &str) -> Result<Vec<Change>, String> {
    changes(db, "agent=?1 AND name=?2", [agent, name])
}

/// What came out of one answer in Chat.
fn of_message(db: &EvaDb, message: i64) -> Result<Vec<Change>, String> {
    changes(db, "place='chat' AND (message=?1 OR turn<>'' AND turn=(SELECT turn_id FROM messages WHERE id=?1))", [message])
}

fn of_session(db: &EvaDb, session: &str) -> Result<Vec<Change>, String> {
    changes(db, "place='work' AND thread=?1", [session])
}

/// Drafts that wait, and what the person took back lately, for the next look back. A change that the
/// agent made later, together with the person, settles what was taken back before.
pub(crate) fn told(db: &EvaDb, agent: &str) -> Result<(Vec<Change>, Vec<Change>), String> {
    let recent = changes(db, "agent=?1 AND created>unixepoch('now','-30 days') AND (state='waiting' OR state IN ('undone','discarded') AND NOT EXISTS (
        SELECT 1 FROM own_skill_changes later WHERE later.agent=own_skill_changes.agent AND later.name=own_skill_changes.name
            AND later.state='done' AND later.by='work' AND later.rowid>own_skill_changes.rowid))", [agent])?;
    Ok(recent.into_iter().partition(Change::waits))
}

/// Pairs of skills in use that say nearly the same about when to use them.
pub(crate) fn twins(skills: &[Skill]) -> Vec<(&str, &str)> {
    let free: Vec<_> = skills.iter().filter(|s| s.in_use() && !s.locked).collect();
    let mut pairs = Vec::new();
    for (i, a) in free.iter().enumerate() {
        pairs.extend(free[i + 1..].iter().filter(|b| alike(a, &b.name, &b.description)).map(|b| (a.name.as_str(), b.name.as_str())));
    }
    pairs
}

/// Whether a skill is for the same work as another name and description.
pub(crate) fn alike(skill: &Skill, name: &str, description: &str) -> bool {
    let of = |name: &str, about: &str| format!("{} {about}", name.replace('-', " "));
    eva_recall::similarity(&of(&skill.name, &skill.description), &of(name, description)) >= 0.6
}

#[cfg(test)]
mod tests;

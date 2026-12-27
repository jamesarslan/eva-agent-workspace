//! Results of work on another computer that come after the turn which started it has ended. A row
//! says which session a chat waits for. While there is such a row one task looks at that computer
//! now and then, and otherwise it sleeps. The same task tells a computer that the owner took their
//! yes to free work back, see `free.rs`.
use super::tools::Origin;
use super::*;
use crate::db::MessageNotice;
use eva_machines::other_eva::work::{Done, Event, EventKind, News, State, Work};
use eva_machines::other_eva::tidy_block;
use rusqlite::{params, Connection, OptionalExtension, Row};

#[cfg(test)]
pub(super) mod tests;

/// The kinds of what Eva writes into the chat. After a result nothing more comes for a message.
pub(super) const RESULT_CAME: &str = "computer_result";
pub(super) const WAITS: &str = "computer_waits";
/// The target of a session on this computer.
pub(super) const HERE_TARGET: &str = "here";
/// Seconds between two looks: soon after the message, and later.
const SOON: i64 = 20;
const SLOW: i64 = 120;
const SLOW_AFTER: i64 = 600;
/// A tool reads for as long as this, and the task does not come in between.
const READING: i64 = 60;
/// After this nobody looks any more.
const GIVE_UP: i64 = 24 * 3_600;
/// A finished turn without a word. The answer may only be on its way.
const NO_ANSWER: i64 = 90;
const FORGET: i64 = 30 * 24 * 3_600;
/// Characters of a result in the chat.
const RESULT: usize = 6_000;

/// Called whenever a database is opened, so it has to leave an existing one as it is.
pub(crate) fn init_schema(conn: &Connection) -> Result<(), String> {
    super::answer::work::init_schema(conn)?;
    super::free::init_schema(conn)?;
    super::hub::init_schema(conn)?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sent_work (
            target  TEXT NOT NULL,
            session TEXT NOT NULL,
            agent   TEXT NOT NULL,
            thread  TEXT NOT NULL,
            place   TEXT NOT NULL,
            after   INTEGER NOT NULL,
            waits   INTEGER NOT NULL,
            asked   INTEGER NOT NULL DEFAULT 0,
            ended   INTEGER NOT NULL DEFAULT 0,
            sent_at INTEGER NOT NULL,
            next_at INTEGER NOT NULL,
            PRIMARY KEY (target, session, agent, thread)
        );
        CREATE INDEX IF NOT EXISTS idx_sent_work_waits ON sent_work(waits, next_at);",
    )
    .map_err(|e| e.to_string())
}

/// `waits` of a row: nobody waits any more, somebody looks for the result, and a Work session that
/// has not read it. For that one Eva looks only while its goal rests.
const NOBODY: i64 = 0;
const LOOKED_FOR: i64 = 1;
const NOT_READ: i64 = 2;

/// Who gets a result. A Work session has no agent here, and it reads its results itself.
fn key(origin: &Origin) -> (&str, &str) {
    match origin {
        Origin::Chat { agent, thread } => (agent, thread),
        Origin::Work { session } => ("", session),
    }
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A message went to this session. Its result starts after the event with the number `after`.
/// `place` is what the chat calls it: its project.
pub(super) fn sent(db: &EvaDb, origin: &Origin, target: &str, session: &str, place: &str, after: u64) {
    let (agent, thread) = key(origin);
    let waits = if matches!(origin, Origin::Chat { .. }) { LOOKED_FOR } else { NOT_READ };
    let written = db.open_conn().and_then(|conn| {
        conn.execute("DELETE FROM sent_work WHERE sent_at<?1", [now() - FORGET]).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO sent_work (target, session, agent, thread, place, after, waits, sent_at, next_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8 + ?9)
             ON CONFLICT DO UPDATE SET after=excluded.after, waits=excluded.waits, asked=0, ended=0,
                 sent_at=excluded.sent_at, next_at=excluded.next_at,
                 place=CASE excluded.place WHEN '' THEN place ELSE excluded.place END",
            params![target, session, agent, thread, place, after as i64, waits, now(), SOON],
        )
        .map_err(|e| e.to_string())
    });
    if let Err(e) = written {
        eprintln!("other_evas: a session on another computer could not be written down: {e}");
    }
    db.computers.here.sent().notify_one();
}

/// The sessions on this computer that the chat started or wrote to and that did not end, newest first.
pub(super) fn open(db: &EvaDb, origin: &Origin, target: &str) -> Vec<String> {
    let (agent, thread) = key(origin);
    let read = |conn: Connection| -> rusqlite::Result<Vec<String>> {
        let sql = "SELECT session FROM sent_work WHERE target=?1 AND agent=?2 AND thread=?3 AND ended=0 AND sent_at>?4 ORDER BY sent_at DESC, rowid DESC";
        let mut q = conn.prepare(sql)?;
        let rows = q.query_map(params![target, agent, thread, now() - GIVE_UP], |r| r.get(0))?;
        rows.collect()
    };
    db.open_conn().ok().and_then(|conn| read(conn).ok()).unwrap_or_default()
}

/// The sessions on other computers that work for a Work session here, as far as it knows.
#[derive(Default)]
pub(crate) struct Unfinished {
    /// "gpu-box in demo-repo", each once.
    pub places: Vec<String>,
    /// The first of them that waits for somebody.
    pub asks: Option<String>,
}

pub(crate) fn unfinished(db: &EvaDb, session: &str) -> Unfinished {
    let read = |conn: Connection| -> rusqlite::Result<Vec<Sent>> {
        let sql = format!("{COLUMNS} WHERE agent='' AND thread=?1 AND waits<>?2 AND sent_at>?3 ORDER BY sent_at, rowid");
        let mut q = conn.prepare(&sql)?;
        let rows = q.query_map(params![session, NOBODY, now() - GIVE_UP], row)?;
        rows.collect()
    };
    let all = db.open_conn().ok().and_then(|conn| read(conn).ok()).unwrap_or_default();
    let mut open = Unfinished::default();
    for sent in all {
        let place = sent.with_place(&sent.computer(db).map_or(sent.target.clone(), |m| m.map_or(HERE.into(), |m| m.label)));
        if sent.asked && open.asks.is_none() {
            open.asks = Some(place.clone());
        }
        if !open.places.contains(&place) {
            open.places.push(place);
        }
    }
    open
}

/// The goal of this Work session rests until one of them is done. The first look is now.
pub(crate) fn look_for(db: &EvaDb, session: &str) {
    let sql = "UPDATE sent_work SET waits=?2, next_at=?3 WHERE agent='' AND thread=?1 AND waits<>?4";
    let row = params![session, LOOKED_FOR, now(), NOBODY];
    if let Err(e) = db.open_conn().and_then(|conn| conn.execute(sql, row).map_err(|e| e.to_string())) {
        eprintln!("other_evas: a goal cannot wait for another computer: {e}");
    }
    db.computers.here.sent().notify_one();
}

/// A tool reads this session now. The number after which it is new to the chat, when it knows it.
pub(super) fn reading(db: &EvaDb, origin: &Origin, target: &str, session: &str) -> Option<u64> {
    let (agent, thread) = key(origin);
    let sql = "UPDATE sent_work SET next_at=MAX(next_at, ?5) WHERE target=?1 AND session=?2 AND agent=?3 AND thread=?4 RETURNING after";
    let row = params![target, session, agent, thread, now() + READING];
    let after = db.open_conn().ok()?.query_row(sql, row, |r| r.get::<_, i64>(0)).optional().ok()??;
    Some(after as u64)
}

/// The agent here read the result itself, so nothing comes later.
pub(super) fn was_read(db: &EvaDb, origin: &Origin, target: &str, session: &str, number: u64) {
    change(db, origin, target, session, "waits=0, after=?5", Some(number));
}

/// The agent here read that the session waits for somebody, and tells the person itself.
pub(super) fn waits_for_somebody(db: &EvaDb, origin: &Origin, target: &str, session: &str) {
    change(db, origin, target, session, "asked=1", None);
}

/// The session was ended from here, or is gone.
pub(super) fn ended(db: &EvaDb, origin: &Origin, target: &str, session: &str) {
    change(db, origin, target, session, "waits=0, ended=1", None);
}

/// Its turn was ended from here. The session stays.
pub(super) fn interrupted(db: &EvaDb, origin: &Origin, target: &str, session: &str) {
    change(db, origin, target, session, "waits=0", None);
}

fn change(db: &EvaDb, origin: &Origin, target: &str, session: &str, what: &str, number: Option<u64>) {
    let (agent, thread) = key(origin);
    let sql = format!("UPDATE sent_work SET {what} WHERE target=?1 AND session=?2 AND agent=?3 AND thread=?4");
    let number = number.map(|n| n as i64);
    let mut values: Vec<&dyn rusqlite::ToSql> = vec![&target, &session, &agent, &thread];
    values.extend(number.as_ref().map(|n| n as &dyn rusqlite::ToSql));
    if let Err(e) = db.open_conn().and_then(|conn| conn.execute(&sql, values.as_slice()).map_err(|e| e.to_string())) {
        eprintln!("other_evas: a session on another computer could not be written down: {e}");
    }
}

/// One session that a chat or a goal waits for.
struct Sent {
    target: String,
    session: String,
    agent: String,
    thread: String,
    place: String,
    after: i64,
    asked: bool,
    sent_at: i64,
}

const COLUMNS: &str = "SELECT target, session, agent, thread, place, after, asked, sent_at FROM sent_work";

fn row(r: &Row<'_>) -> rusqlite::Result<Sent> {
    Ok(Sent {
        target: r.get(0)?,
        session: r.get(1)?,
        agent: r.get(2)?,
        thread: r.get(3)?,
        place: r.get(4)?,
        after: r.get(5)?,
        asked: r.get(6)?,
        sent_at: r.get(7)?,
    })
}

fn due(db: &EvaDb) -> Result<Vec<Sent>, String> {
    let conn = db.open_conn()?;
    let mut q = conn.prepare(&format!("{COLUMNS} WHERE waits=1 AND next_at<=?1 ORDER BY next_at")).map_err(|e| e.to_string())?;
    let rows = q.query_map([now()], row).map_err(|e| e.to_string())?;
    rows.collect::<Result<_, _>>().map_err(|e| e.to_string())
}

/// Whether a chat or a goal here waits for something on this computer.
pub(super) fn waits_for(db: &EvaDb, target: &str) -> bool {
    let sql = "SELECT EXISTS(SELECT 1 FROM sent_work WHERE waits=1 AND target=?1 AND sent_at>?2)";
    db.open_conn().ok().and_then(|conn| conn.query_row(sql, params![target, now() - GIVE_UP], |r| r.get(0)).ok()).unwrap_or(false)
}

/// Something is new on this computer, so whoever waits looks now.
pub(super) fn look_now(db: &EvaDb, target: &str) {
    let sql = "UPDATE sent_work SET next_at=?2 WHERE waits=1 AND target=?1";
    if db.open_conn().is_ok_and(|conn| conn.execute(sql, params![target, now()]).is_ok_and(|rows| rows > 0)) {
        db.computers.here.sent().notify_one();
    }
}

/// The saved computers with a session that somebody here waits for.
fn waited_for(db: &EvaDb) -> Vec<MachineSummary> {
    machines(&db.data_dir()).list().into_iter().filter(|m| waits_for(db, &m.target)).collect()
}

/// How long until the next look. `None` when no chat waits for anything.
fn next_look(db: &EvaDb) -> Option<Duration> {
    let conn = db.open_conn().ok()?;
    let at: Option<i64> = conn.query_row("SELECT MIN(next_at) FROM sent_work WHERE waits=1", [], |r| r.get(0)).ok()?;
    Some(Duration::from_secs((at? - now()).max(1) as u64))
}

/// Called once when the daemon starts.
pub(crate) fn spawn(st: AppState) {
    tokio::spawn(async move {
        let sent = st.db.computers.here.sent();
        loop {
            match next_look(&st.db).into_iter().chain(free::next_look(&st.db)).min() {
                None => sent.notified().await,
                Some(wait) => {
                    let _ = tokio::time::timeout(wait, sent.notified()).await;
                    free::take_all_back(&st.db).await;
                    look_at_all(&st.db).await;
                    Computers::of(&st.db).follow(waited_for(&st.db));
                }
            }
        }
    });
}

async fn look_at_all(db: &EvaDb) {
    for sent in due(db).unwrap_or_default() {
        look_at(db, &sent).await;
    }
}

async fn look_at(db: &EvaDb, sent: &Sent) {
    let computers = Computers::of(db);
    if sent.is_for_a_goal() && computers.resting(&sent.thread).is_none() {
        sent.claim(db, "waits=2");
        sent.look_when_it_rests(db);
        return;
    }
    let machine = sent.computer(db);
    let name = machine.as_ref().map_or(sent.target.as_str(), |m| m.as_ref().map_or(HERE, |m| m.label.as_str()));
    let age = now() - sent.sent_at;
    if age > GIVE_UP {
        if sent.claim(db, "waits=0") {
            sent.tell_a_goal(db, &format!("The session on {} gave no result for a day.", sent.with_place(name)));
        }
        return;
    }
    // Before the question, so that a computer that does not answer is not asked in a loop.
    // One that tells its news is only asked in case some of them got lost.
    let wait = if age < SLOW_AFTER && !db.computers.hub.follows(&sent.target) { SOON } else { SLOW };
    sent.claim(db, &format!("next_at={}", now() + wait));
    let Some(machine) = &machine else {
        // The owner removed this computer.
        if sent.claim(db, "waits=0, ended=1") {
            sent.tell_a_goal(db, "The computer with the session that you waited for is no longer saved here.");
        }
        return;
    };
    match news(&computers, machine.as_ref(), sent).await {
        Err(refused) if refused.code == "gone" => {
            if sent.claim(db, "waits=0, ended=1") {
                sent.tell(db, RESULT_CAME, &format!("The session on {} is gone.", sent.with_place(name)), "");
            }
        }
        Err(_) => {}
        Ok(news) => sent.heard(db, name, age, news),
    }
}

/// Everything after the message, in as many pages as it takes.
async fn news(computers: &Computers, machine: Option<&MachineSummary>, sent: &Sent) -> Result<News, Refused> {
    let mut all = Vec::new();
    let mut after = sent.after as u64;
    loop {
        let ask = Work::SessionRead { id: sent.session.clone(), after, wait: 0 };
        let done = match machine {
            Some(m) => computers.work(m, &ask, "eva").await?,
            None => computers.work_here(&ask, "eva").await?,
        };
        let Done::News(news) = done else { unreachable!("an answer fits its request") };
        after = news.number;
        all.extend(news.events);
        if !news.more {
            return Ok(News { events: all, ..news });
        }
    }
}

/// The last thing the agent said: what follows its last step.
pub(super) fn result(events: &[Event]) -> String {
    let text = |events: &[Event]| {
        let said = events.iter().filter(|e| e.kind == EventKind::Answer).map(|e| e.text.trim());
        said.filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n\n")
    };
    let last = events.iter().rposition(|e| e.kind == EventKind::Step).map_or(0, |at| at + 1);
    let end = text(&events[last..]);
    if end.is_empty() { text(events) } else { end }
}

/// Why the agent stopped, when it said nothing after its last step.
fn cut_off(events: &[Event]) -> Option<&str> {
    let last = events.iter().rposition(|e| e.kind == EventKind::Step).map_or(0, |at| at + 1);
    let end = &events[last..];
    let answered = end.iter().any(|e| e.kind == EventKind::Answer && !e.text.trim().is_empty());
    end.iter().rev().find(|e| e.kind == EventKind::Note && !answered).map(|e| e.text.as_str())
}

impl Sent {
    fn is_for_a_goal(&self) -> bool {
        self.agent.is_empty()
    }

    /// The saved computer, `Some(None)` for this one, or nothing when the owner removed it.
    fn computer(&self, db: &EvaDb) -> Option<Option<MachineSummary>> {
        if self.target == HERE_TARGET {
            return Some(None);
        }
        machines(&db.data_dir()).list().into_iter().find(|m| m.target == self.target).map(Some)
    }

    /// Change this row unless somebody else did in the meantime. Only who gets `true` may write
    /// into the chat: a crash in between loses one message and never repeats it.
    fn claim(&self, db: &EvaDb, set: &str) -> bool {
        let sql = format!(
            "UPDATE sent_work SET {set} WHERE target=?1 AND session=?2 AND agent=?3 AND thread=?4 AND waits=1 AND after=?5 AND asked=?6"
        );
        let row = params![self.target, self.session, self.agent, self.thread, self.after, self.asked];
        db.open_conn().and_then(|conn| conn.execute(&sql, row).map_err(|e| e.to_string())) == Ok(1)
    }

    fn heard(&self, db: &EvaDb, name: &str, age: i64, news: News) {
        let said = result(&news.events);
        match news.state {
            // Somebody answered. The next question is told again.
            State::Starting | State::Running if self.asked => {
                self.claim(db, "asked=0");
                if let Some(live) = Computers::of(db).resting(&self.thread) {
                    live.say_who_works();
                }
            }
            State::Starting | State::Running => {}
            State::NeedsYou if self.asked => {}
            State::NeedsYou if self.is_for_a_goal() => {
                if self.claim(db, "asked=1") {
                    self.tell_a_goal(db, &format!("The agent on {} waits for somebody. {} You may answer a question. A step that needs a yes is only for the person, so tell them where it waits.", self.with_place(name), self.how_to_read()));
                }
            }
            State::NeedsYou => {
                if self.claim(db, "asked=1") {
                    let waits = news.waiting.first().map(|w| w.short()).unwrap_or_default();
                    let head = format!("The session on {} waits for you. Answer it on its page under Computers.", self.with_place(name));
                    self.tell(db, WAITS, &head, &waits);
                }
            }
            State::Idle | State::Ended => {
                let why = cut_off(&news.events);
                if said.is_empty() && why.is_none() && age < NO_ANSWER {
                    return;
                }
                let set = if news.state == State::Ended { "waits=0, ended=1" } else { "waits=0" };
                let place = self.with_place(name);
                if self.is_for_a_goal() {
                    // The agent here reads all of it itself.
                    if self.claim(db, set) {
                        let head = if why.is_some() { "stopped before it had a result" } else { "is done" };
                        self.tell_a_goal(db, &format!("The agent on {place} {head}. {}", self.how_to_read()));
                    }
                } else if self.claim(db, &format!("{set}, after={}", news.number)) {
                    let (head, text) = match why {
                        Some(why) => (format!("The session on {place} stopped before it had a result."), why),
                        None if said.is_empty() => (format!("The session on {place} ended without an answer."), ""),
                        None => (format!("Result of the session on {place}:"), said.as_str()),
                    };
                    self.tell(db, RESULT_CAME, &head, text);
                }
            }
        }
    }

    /// "gpu-box in demo-repo".
    fn with_place(&self, name: &str) -> String {
        if self.place.is_empty() { name.into() } else { format!("{name} in {}", self.place) }
    }

    fn how_to_read(&self) -> String {
        format!("Read it with look_on_computer what=read, session {}, then go on with the goal.", self.session)
    }

    /// The next round of the goal starts with this. It never has words of the other agent in it.
    /// When the goal rests no longer, the session is as unread as before.
    fn tell_a_goal(&self, db: &EvaDb, news: &str) {
        if !self.is_for_a_goal() || Computers::of(db).resting(&self.thread).is_some_and(|live| live.news_from_there(news)) {
            return;
        }
        let sql = "UPDATE sent_work SET waits=?1, asked=?2 WHERE target=?3 AND session=?4 AND agent='' AND thread=?5 AND after=?6";
        let row = params![NOT_READ, self.asked, self.target, self.session, self.thread, self.after];
        if let Err(e) = db.open_conn().and_then(|conn| conn.execute(sql, row).map_err(|e| e.to_string())) {
            eprintln!("other_evas: a session on another computer could not be written down: {e}");
        }
        self.look_when_it_rests(db);
    }

    /// Nobody looks for this row any more. A goal that began to rest at the same moment had asked
    /// for it just before, so it asks once more.
    fn look_when_it_rests(&self, db: &EvaDb) {
        if Computers::of(db).resting(&self.thread).is_some() {
            look_for(db, &self.thread);
        }
    }

    /// `head` says where the text comes from. It is in the message itself, because the model reads
    /// that too. The notice only names the kind.
    fn tell(&self, db: &EvaDb, kind: &str, head: &str, text: &str) {
        if self.is_for_a_goal() {
            return self.tell_a_goal(db, head);
        }
        if !db.get_thread(&self.thread).is_ok_and(|t| t.is_some_and(|t| t.dot_id == self.agent)) {
            return;
        }
        let text = format!("{head}\n\n{}", tidy_block(&db.secrets_vault.scrub_output(text), RESULT));
        let notice = MessageNotice::new(kind, "");
        if let Err(e) = db.append_message_with_notices(&self.agent, &self.thread, "assistant", "", text.trim(), &[notice]) {
            eprintln!("other_evas: a result could not be added to its chat: {e}");
        }
        Computers::of(db).look_again_soon(&self.target);
    }
}

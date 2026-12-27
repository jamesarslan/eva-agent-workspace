//! All computers in one list: what the side bar shows of the others, and how it stays fresh.
//!
//! While a page shows the list, or a chat here waits for a result there, one task for each computer
//! holds one connection and waits on it for news. Otherwise nobody is asked. Titles and states of
//! the last time stay in the database, so that the list is there at once after a restart.
use super::answer::work::Mine;
use super::*;
use eva_machines::other_eva::work::{Chats, Done, Work, CAN_CHAT, MAX_WAIT};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;
use tokio::sync::{watch, Notify};

#[cfg(test)]
mod tests;

/// Nobody looked for this long: the connections close.
const NOBODY: Duration = Duration::from_secs(300);
/// How long a page waits for something new.
const PAGE: Duration = Duration::from_secs(25);
/// News of one computer within this time come as one.
const GATHER: Duration = Duration::from_secs(2);
/// How often a page that waits notices what `eva machines` changed.
const GLANCE: Duration = Duration::from_secs(2);
/// An Eva that tells its news is asked for all of its state only now and then.
const WHOLE: Duration = Duration::from_secs(600);
/// The first pause after a computer did not answer, and the longest one.
const SOON: Duration = Duration::from_secs(60);
const RARELY: Duration = Duration::from_secs(3600);
/// Where the order and the folding of the groups are kept.
const SETTING: &str = "hub.groups";
/// Groups and folded parts that are kept, and the length of one name.
const MOST: usize = 200;
const LONGEST: usize = 300;

/// Shared by everybody who has the database of this Eva.
pub(super) struct Hub {
    all: Mutex<All>,
    /// Goes up with everything that the list shows of other computers.
    version: watch::Sender<u64>,
}

#[derive(Default)]
struct All {
    looked: Option<Instant>,
    /// The computers that somebody follows now, and how to wake each.
    followed: HashMap<String, Arc<Notify>>,
    chats: HashMap<String, Chats>,
    read: bool,
    /// When the files of the saved computers last changed, and what they said for the list.
    files: Option<[Option<std::time::SystemTime>; 2]>,
    named: Option<String>,
    /// The check after which Eva looked by herself, by computer.
    tried: HashMap<String, u64>,
}

impl Default for Hub {
    fn default() -> Self {
        // A page may still know a number of the Eva before a restart.
        let start = chrono::Utc::now().timestamp_millis().max(0) as u64;
        Self { all: Mutex::default(), version: watch::Sender::new(start) }
    }
}

impl Hub {
    fn all(&self) -> std::sync::MutexGuard<'_, All> {
        self.all.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn changed(&self) {
        self.version.send_modify(|n| *n += 1);
    }

    pub(super) fn chats(&self, target: &str) -> Option<Chats> {
        self.all().chats.get(target).cloned()
    }

    fn looked_at(&self) -> bool {
        self.all().looked.is_some_and(|at| at.elapsed() < NOBODY)
    }

    /// Ask this computer now, also when it did not answer before.
    pub(super) fn wake(&self, target: &str) {
        if let Some(wake) = self.all().followed.get(target) {
            wake.notify_one();
        }
    }

    pub(super) fn follows(&self, target: &str) -> bool {
        self.all().followed.contains_key(target) && self.all().chats.contains_key(target)
    }

    pub(super) fn forget(&self, target: &str) {
        self.all().chats.remove(target);
        self.wake(target);
        self.changed();
    }
}

pub(super) fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS other_eva_seen (target TEXT PRIMARY KEY, seen TEXT NOT NULL, answered_at TEXT NOT NULL);")
        .map_err(|e| e.to_string())
}

/// What is kept of a computer over a restart.
#[derive(serde::Serialize, Deserialize)]
struct Kept {
    overview: Value,
    chats: Value,
}

impl Computers {
    fn hub(&self) -> &Hub {
        &self.memory.hub
    }

    /// What the last Eva here knew, once. What is known of a computer goes with it.
    fn read_kept(&self, mine: &[MachineSummary]) {
        let saved: HashSet<&String> = mine.iter().map(|m| &m.target).collect();
        let gone: Vec<String> = self.memory.seen.lock().unwrap_or_else(|e| e.into_inner()).iter()
            .filter(|(target, seen)| seen.overview.is_some() && !saved.contains(target)).map(|(target, _)| target.clone()).collect();
        for target in gone {
            self.memory.seen.lock().unwrap_or_else(|e| e.into_inner()).remove(&target);
            self.hub().all().chats.remove(&target);
            self.drop_kept(&target);
        }
        if std::mem::replace(&mut self.hub().all().read, true) {
            return;
        }
        let read = |conn: Connection| -> rusqlite::Result<Vec<(String, String, String)>> {
            let mut q = conn.prepare("SELECT target, seen, answered_at FROM other_eva_seen")?;
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect()
        };
        for (target, kept, at) in self.db.open_conn().ok().and_then(|conn| read(conn).ok()).unwrap_or_default() {
            if !saved.contains(&target) {
                self.drop_kept(&target);
                continue;
            }
            let Ok(Kept { overview, chats }) = serde_json::from_str(&kept) else { continue };
            let Ok(overview) = Overview::read(overview) else { continue };
            let mut seen = self.memory.seen.lock().unwrap_or_else(|e| e.into_inner());
            seen.entry(target.clone()).or_insert_with(|| Seen { overview: Some(overview), answered_at: Some(at), ..Seen::default() });
            drop(seen);
            if let Some(Done::Chats(chats)) = (Work::ChatsList { seen: None, wait: 0 }).read(chats) {
                self.hub().all().chats.entry(target).or_insert(chats);
            }
        }
    }

    /// The saved computers that have answered as an Eva before.
    fn mine(&self) -> Vec<MachineSummary> {
        let saved = machines(&self.db.data_dir());
        let rows = saved.systems();
        let shown = |m: &MachineSummary| rows.get(&m.target).is_some_and(|r| r.eva_seen.is_some() && !r.left_out);
        let mine: Vec<_> = saved.list().into_iter().filter(shown).collect();
        self.read_kept(&mine);
        mine
    }

    /// The computers that the owner left out of the list.
    fn left_out(&self) -> Vec<String> {
        machines(&self.db.data_dir()).systems().into_iter().filter(|(_, r)| r.left_out).map(|(target, _)| target).collect()
    }

    /// Notice what another program changed about the saved computers. The ones that a check has
    /// reached since then, and whose Eva nobody asked for yet.
    fn glance(&self) -> Vec<MachineSummary> {
        let dir = self.db.data_dir();
        let files = ["machines.json", "machine-systems.json"].map(|name| std::fs::metadata(dir.join(name)).and_then(|file| file.modified()).ok());
        if self.hub().all().files.replace(files) == Some(files) {
            return Vec::new();
        }
        let saved = machines(&dir);
        let (list, rows) = (saved.list(), saved.systems());
        let named = json!(list.iter().map(|m| {
            let row = rows.get(&m.target);
            (&m.label, &m.target, row.map(|r| (&r.nicknames, &r.sure_names, r.left_out)))
        }).collect::<Vec<_>>()).to_string();
        let mut all = self.hub().all();
        let other = all.named.replace(named.clone()).is_some_and(|before| before != named);
        let new = |m: &MachineSummary| {
            let Some(row) = rows.get(&m.target).filter(|r| r.eva_seen.is_none() && !r.left_out) else { return false };
            let Some(check) = row.last_check.as_ref().filter(|check| check.reachable) else { return false };
            all.tried.insert(m.target.clone(), check.checked) != Some(check.checked)
        };
        let new = list.into_iter().filter(new).collect();
        if other {
            self.hub().changed();
        }
        new
    }

    /// Titles and states, never a message.
    fn write_kept(&self, target: &str) {
        let seen = self.seen(target);
        let (Some(overview), Some(at)) = (&seen.overview, &seen.answered_at) else { return };
        let kept = json!(Kept { overview: json!(overview), chats: json!(self.hub().chats(target)) }).to_string();
        let sql = "INSERT INTO other_eva_seen (target, seen, answered_at) VALUES (?1, ?2, ?3)
            ON CONFLICT(target) DO UPDATE SET seen=excluded.seen, answered_at=excluded.answered_at";
        if let Err(e) = self.db.open_conn().and_then(|conn| conn.execute(sql, params![target, kept, at]).map_err(|e| e.to_string())) {
            eprintln!("other_evas: the list of another computer could not be saved: {e}");
        }
    }

    pub(super) fn drop_kept(&self, target: &str) {
        if let Ok(conn) = self.db.open_conn() {
            let _ = conn.execute("DELETE FROM other_eva_seen WHERE target=?1", [target]);
        }
    }

    /// Somebody looks at the list now. Must be called on the runtime of the daemon.
    fn somebody_looks(&self) {
        self.hub().all().looked = Some(Instant::now());
    }

    /// Follow each of these computers that nobody follows yet.
    pub(super) fn follow(&self, computers: Vec<MachineSummary>) {
        for m in computers {
            let wake = Arc::new(Notify::new());
            match self.hub().all().followed.entry(m.target.clone()) {
                std::collections::hash_map::Entry::Occupied(_) => continue,
                std::collections::hash_map::Entry::Vacant(free) => free.insert(Arc::clone(&wake)),
            };
            let all = self.clone();
            tokio::spawn(async move {
                all.stay_with(&m, &wake).await;
                let (one, target) = (all.clone(), m.target.clone());
                let _ = tokio::task::spawn_blocking(move || {
                    one.link.close(&target);
                    one.write_kept(&target);
                })
                .await;
                all.hub().all().followed.remove(&m.target);
            });
        }
    }

    /// Whether anybody here still wants to know about this computer, and it is still one of them.
    fn wanted(&self, target: &str) -> bool {
        (self.hub().looked_at() || late::waits_for(&self.db, target)) && machines(&self.db.data_dir()).eva_seen(target).is_some()
    }

    async fn stay_with(&self, m: &MachineSummary, wake: &Notify) {
        let (mut pause, mut again) = (SOON, false);
        loop {
            let (all, target) = (self.clone(), m.target.clone());
            if !tokio::task::spawn_blocking(move || all.wanted(&target)).await.unwrap_or(false) {
                return;
            }
            match self.news_of(m, again).await {
                Ok(rest) => {
                    (pause, again) = (SOON, false);
                    let _ = tokio::time::timeout(rest, wake.notified()).await;
                }
                Err(()) => {
                    // Whoever woke it has asked already.
                    again = !self.rests(pause, wake).await;
                    pause = if again { (pause * 2).min(RARELY) } else { SOON };
                }
            }
        }
    }

    /// Wait before a computer is asked again that did not answer. Ends early, with `true`, when the
    /// owner pressed on it, and when nobody looks any more.
    async fn rests(&self, pause: Duration, wake: &Notify) -> bool {
        let until = tokio::time::Instant::now() + pause;
        while tokio::time::Instant::now() < until && self.hub().looked_at() {
            let step = until.min(tokio::time::Instant::now() + SOON);
            if tokio::time::timeout_at(step, wake.notified()).await.is_ok() {
                return true;
            }
        }
        false
    }

    /// Hear what is new there. Then how long to rest.
    async fn news_of(&self, m: &MachineSummary, again: bool) -> Result<Duration, ()> {
        let told = self.hub().chats(&m.target).is_some() && self.named(m, CAN_CHAT);
        let within = if again { Duration::ZERO } else if told { WHOLE } else { RECENT };
        let seen = self.ask_within(m, within).await;
        if seen.problem.is_some() {
            return Err(());
        }
        if !self.named(m, CAN_CHAT) {
            // An older Eva tells nothing by itself.
            return Ok(RECENT);
        }
        let (link, target) = (Arc::clone(&self.link), m.target.clone());
        let _ = tokio::task::spawn_blocking(move || link.open(&target)).await;
        let before = self.hub().chats(&m.target).map(|chats| chats.mark);
        let ask = Work::ChatsList { wait: if before.is_some() { MAX_WAIT } else { 0 }, seen: before.clone() };
        let Ok(Done::Chats(chats)) = self.work(m, &ask, "eva").await else {
            // Is it away, or only this question?
            let gone = self.ask_within(m, Duration::ZERO).await.problem.is_some();
            return if gone { Err(()) } else { Ok(SOON) };
        };
        if before.as_ref() != Some(&chats.mark) {
            self.hub().all().chats.insert(m.target.clone(), chats);
            self.hub().changed();
            late::look_now(&self.db, &m.target);
        }
        Ok(GATHER)
    }
}

/// The order of the groups and what is folded. `""` is this computer, and every other one has its
/// address. A part inside a group has its own name.
#[derive(Default, serde::Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Groups {
    order: Vec<String>,
    folded: Vec<String>,
}

impl Groups {
    fn ok(&self) -> bool {
        let fits = |all: &[String]| all.len() <= MOST && all.iter().all(|name| name.len() <= LONGEST && !name.contains(char::is_control));
        fits(&self.order) && fits(&self.folded)
    }

    pub(super) fn read(db: &EvaDb) -> Self {
        let kept = db.open_conn().ok().and_then(|conn| {
            conn.query_row("SELECT value FROM settings WHERE key=?1", [SETTING], |r| r.get::<_, String>(0)).optional().ok()?
        });
        kept.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }
}

pub(super) async fn set_groups(State(f): State<Fleet>, headers: HeaderMap, body: Result<Json<Groups>, JsonRejection>) -> Response {
    let actor = match f.owner(&headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    let Some(Json(groups)) = body.ok().filter(|groups| groups.ok()) else {
        return refuse(StatusCode::BAD_REQUEST, "bad_request", BAD);
    };
    let sql = "INSERT INTO settings (key, value, updated_at, updated_by) VALUES (?1, ?2, ?3, ?4)
        ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at, updated_by=excluded.updated_by";
    let written = f.st.db.open_conn().and_then(|conn| {
        conn.execute(sql, params![SETTING, json!(groups).to_string(), now_iso(), actor]).map_err(|e| e.to_string())
    });
    match written {
        Ok(_) => {
            f.computers.hub().changed();
            fresh(json!({"ok": true}))
        }
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "failed", "Eva could not save the order of the computers."),
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Since {
    /// The number of the last answer. Then the page waits until something is new.
    seen: Option<u64>,
    /// The mark of the list of this computer that the page has, or nothing yet. Then the page gets
    /// that list as `here` with the same request: a browser keeps only few of them open.
    mine: Option<String>,
    /// All of that list, not only the newest part.
    every: bool,
}

/// Every saved computer that has answered as an Eva before. A page that names what it has seen shows
/// the list, so the computers are asked for news while it does. Everybody else gets what is known.
pub(super) async fn list(State(f): State<Fleet>, headers: HeaderMap, Query(Since { seen, mine, every }): Query<Since>) -> Response {
    if let Err(e) = f.owner(&headers) {
        return e;
    }
    let hub = f.computers.hub();
    let mut version = hub.version.subscribe();
    let mut here = None;
    if let Some(seen) = seen {
        let until = tokio::time::Instant::now() + PAGE;
        // A page that has nothing yet gets both lists at once.
        let first = mine.as_deref() == Some("");
        let own = own_list(&f, mine, every, until);
        tokio::pin!(own);
        if first {
            here = own.as_mut().await;
        }
        let news = tokio::select! {
            news = computers_news(&f, &mut version, seen, if first { tokio::time::Instant::now() } else { until }) => news,
            found = &mut own, if !first => { here = found; here.is_none() && *version.borrow() != seen }
        };
        f.computers.somebody_looks();
        if !news {
            return fresh(match here {
                Some(here) => json!({"version": seen, "here": here}),
                None => json!({"version": seen}),
            });
        }
    }
    let version = *version.borrow_and_update();
    let read = tokio::task::spawn_blocking(move || {
        let cards: Vec<_> = f.computers.mine().iter().map(|m| f.computers.card(m, &f.computers.seen(&m.target))).collect();
        (cards, Groups::read(&f.st.db), f.computers.left_out())
    });
    match read.await {
        Ok((computers, groups, left_out)) => {
            let mut answer = json!({"computers": computers, "left_out": left_out, "groups": groups, "version": version, "ask_again_seconds": RECENT.as_secs()});
            if let Some(here) = here {
                answer["here"] = json!(here);
            }
            fresh(answer)
        }
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "failed", "Could not read the saved computers."),
    }
}

/// The list of this computer, once it is another one than the page has. Without a page that wants it,
/// or without Work, this never ends before the time is over.
async fn own_list(f: &Fleet, seen: Option<String>, every: bool, until: tokio::time::Instant) -> Option<Mine> {
    if let (Some(seen), Some(here)) = (seen, here::Here::of(&f.st, false)) {
        let first = seen.is_empty();
        let found = Mine::news(here, seen, every, until).await;
        if found.is_some() || first {
            return found;
        }
    }
    tokio::time::sleep_until(until).await;
    None
}

/// Whether there is something new of the other computers before `until`.
async fn computers_news(f: &Fleet, version: &mut watch::Receiver<u64>, seen: u64, until: tokio::time::Instant) -> bool {
    f.computers.somebody_looks();
    let all = f.computers.clone();
    let mine = tokio::task::spawn_blocking(move || all.mine());
    f.computers.follow(mine.await.unwrap_or_default());
    loop {
        let all = f.computers.clone();
        for m in tokio::task::spawn_blocking(move || all.glance()).await.unwrap_or_default() {
            let all = f.computers.clone();
            tokio::spawn(async move { all.ask_within(&m, Duration::ZERO).await });
        }
        let step = until.min(tokio::time::Instant::now() + GLANCE);
        if tokio::time::timeout_at(step, version.wait_for(|now| *now != seen)).await.is_ok() {
            return true;
        }
        if step == until {
            return false;
        }
    }
}

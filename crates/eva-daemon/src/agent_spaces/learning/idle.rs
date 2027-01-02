//! Only a completed Native turn can queue automatic Dream. Persist references, never
//! prompts or credentials. One worker serves all chats and exits when the queue drains.
use super::*;

#[cfg(test)]
mod tests;

const ATTEMPTS: usize = 5;

pub(super) fn init(c: &Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS dream_pending(
           message INTEGER PRIMARY KEY, question INTEGER NOT NULL, dot_id TEXT NOT NULL, thread TEXT NOT NULL,
           project TEXT NOT NULL, revision INTEGER NOT NULL, reason TEXT NOT NULL,
           created INTEGER NOT NULL, attempts INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS pending_by_chat ON dream_pending(thread,message);
         CREATE TRIGGER IF NOT EXISTS dream_forget_pending AFTER DELETE ON messages BEGIN
           DELETE FROM dream_pending WHERE thread=OLD.thread_id AND (question=OLD.id OR message=OLD.id);
         END;
         CREATE TRIGGER IF NOT EXISTS dream_move AFTER UPDATE OF project_id,deleted_at ON threads BEGIN
           DELETE FROM dream_pending WHERE thread=OLD.id;
         END;
         CREATE TRIGGER IF NOT EXISTS dream_revised AFTER UPDATE OF revision ON agent_settings BEGIN
           DELETE FROM dream_pending WHERE dot_id=OLD.dot_id AND revision<>NEW.revision;
         END;
         CREATE TRIGGER IF NOT EXISTS dream_pause_insert AFTER INSERT ON settings
           WHEN NEW.key='skills.learning' AND NEW.value<>'on' BEGIN DELETE FROM dream_pending; END;
         CREATE TRIGGER IF NOT EXISTS dream_pause_update AFTER UPDATE OF value ON settings
           WHEN NEW.key='skills.learning' AND NEW.value<>'on' BEGIN DELETE FROM dream_pending; END;"
    ).map_err(|_| STORE.to_owned())
}

#[derive(Clone)]
pub(super) struct Pending {
    message: i64,
    project: String,
    revision: i64,
    reason: Reason,
    ready: Instant,
    expires: Instant,
}

impl Pending {
    fn load(c: &Connection, chat: &Chat) -> Option<Self> {
        let (message, project, revision, reason, age, since): (i64, String, i64, String, u64, u64) = c.query_row(
            "SELECT message,project,revision,reason,MAX(0,unixepoch()-created),
              MAX(0,unixepoch()-COALESCE((SELECT MAX(created) FROM learning_runs
                WHERE dot_id=?1 AND thread_id=?2 AND through_message>0),0))
             FROM dream_pending WHERE dot_id=?1 AND thread=?2 ORDER BY message DESC LIMIT 1",
            params![chat.0, chat.1], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)),
        ).ok()?;
        let reason: Reason = serde_json::from_str(&reason).ok()?;
        let now = Instant::now();
        let wait = if reason.urgent() { Duration::ZERO } else { SPACING.saturating_sub(Duration::from_secs(since)) };
        Some(Self { message, project, revision, reason, ready: now + wait, expires: now + GIVE_UP.saturating_sub(Duration::from_secs(age)) })
    }

    fn forget(&self, c: &Connection, chat: &Chat) -> Option<()> {
        c.execute("DELETE FROM dream_pending WHERE thread=?1 AND dot_id=?2 AND message<=?3",
            params![chat.1, chat.0, self.message]).ok()?;
        Some(())
    }
}

/// Bind the question to its own saved answer. Do not rediscover candidates by
/// scanning history: old messages, other engines and phone traffic never opt in.
fn remember(db: &EvaDb, chat: &Chat, project: &str, reason: Reason) -> Option<Pending> {
    let (dot, thread) = chat;
    let rev = db.agent.as_ref()?.revision;
    if !(db.direct_chat || db.hub_dream) || db.reviewed_agent_revision != Some(rev) || thread.is_empty() {
        return None;
    }
    let turn = db.turn_id_for(dot, thread);
    if turn.is_empty() { return None }
    let mut c = db.open_conn().ok()?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).ok()?;
    let signal = if reason.urgent() { reason } else {
        Pending::load(&t, chat).filter(|p| p.revision == rev && p.project == project && p.expires > Instant::now() && p.reason.urgent())
            .map_or(reason, |p| p.reason)
    };
    let (question, message): (i64, i64) = t.query_row(
        "SELECT q.id,a.id FROM messages q JOIN messages a ON a.dot_id=q.dot_id AND a.thread_id=q.thread_id AND a.turn_id=q.turn_id
         WHERE q.dot_id=?1 AND q.thread_id=?2 AND q.turn_id=?3 AND q.sender='user' AND q.turn_outcome='done'
           AND q.typed_in_eva='1' AND q.route_engine='harness' AND a.sender='assistant' AND a.id>q.id
           AND NOT EXISTS(SELECT 1 FROM chat_files WHERE dot_id=?1 AND thread_id=?2 AND message_id=q.id)
           AND q.id>COALESCE((SELECT MAX(through_message) FROM learning_runs WHERE dot_id=?1 AND thread_id=?2),0)
         ORDER BY a.id DESC LIMIT 1", params![dot,thread,turn], |r| Ok((r.get(0)?,r.get(1)?)),
    ).ok()?;
    dream::authorized(&t, dot, thread, project, rev, message)?;
    t.execute("INSERT OR IGNORE INTO dream_pending(message,question,dot_id,thread,project,revision,reason,created)
               VALUES(?1,?2,?3,?4,?5,?6,?7,unixepoch())",
        params![message,question,dot,thread,project,rev,serde_json::to_string(&signal).ok()?]).ok()?;
    t.execute("DELETE FROM dream_pending WHERE thread=?1 AND message NOT IN
               (SELECT message FROM dream_pending WHERE thread=?1 ORDER BY message DESC LIMIT 6)", [thread]).ok()?;
    let pending = Pending::load(&t, chat)?;
    t.commit().ok()?;
    Some(pending)
}

pub(super) fn schedule(cfg: &EvaConfig, db: &EvaDb, chat: Chat, project: String, reason: Reason) {
    if let Some(pending) = remember(db, &chat, &project, reason) {
        start(cfg, db, [(chat, pending)]);
    }
}

fn recovered(db: &EvaDb) -> Result<Vec<(Chat, Pending)>, String> {
    let c = db.open_conn()?;
    c.execute("DELETE FROM dream_pending WHERE created<=unixepoch()-?1 OR attempts>=?2", params![GIVE_UP.as_secs(), ATTEMPTS]).map_err(|_| STORE)?;
    let mut q = c.prepare("SELECT DISTINCT dot_id,thread FROM dream_pending").map_err(|_| STORE)?;
    let chats = q.query_map([], |r| Ok((r.get(0)?,r.get(1)?))).map_err(|_| STORE)?;
    let mut pending = Vec::new();
    for row in chats {
        let chat = row.map_err(|_| STORE)?;
        if let Some(job) = Pending::load(&c, &chat) { pending.push((chat, job)); }
    }
    Ok(pending)
}

pub(crate) fn resume(cfg: &EvaConfig, db: &EvaDb) {
    match recovered(db) {
        Ok(pending) => {
            db.learning.state().quiet_since = Instant::now();
            start(cfg, db, pending);
        }
        Err(_) => eprintln!("Dream: could not read pending reviews."),
    }
}

fn start(cfg: &EvaConfig, db: &EvaDb, pending: impl IntoIterator<Item = (Chat, Pending)>) {
    let queue = &db.learning;
    let mut state = queue.state();
    let start = state.dreams.is_empty();
    for (chat, job) in pending {
        if state.dreams.get(&chat).is_none_or(|old| old.message < job.message) {
            state.dreams.insert(chat, job);
        }
    }
    if !start || state.dreams.is_empty() {
        queue.changed.notify_all();
        return;
    }
    let (cfg, db) = (cfg.clone(), db.clone());
    if std::thread::Builder::new().name("eva-dream".into()).spawn(move || {
        run(&db, |job, chat, stop| {
            job.review(&cfg, &db, chat, stop, |lane, purpose, request| {
                pass::ask_lane(&db, &chat.0, (lane, purpose), dream::prompt(), request, Vec::new(), stop)
            })
        })
    }).is_err() {
        state.dreams.clear();
        eprintln!("Dream: could not start the reviewer.");
    }
}

impl State {
    /// A blocked or preempted review does not cost a retry while it is waiting.
    fn next_dream(&self, now: Instant) -> Option<(&Chat, Duration)> {
        let quiet = self.busy.is_empty() && self.running.is_none();
        self.dreams.iter().map(|(chat, job)| {
            let due = if quiet { job.ready.max(self.quiet_since + self.idle).min(job.expires) } else { job.expires };
            (chat, due.saturating_duration_since(now), job.message)
        }).min_by_key(|(_, wait, message)| (*wait, *message)).map(|(chat, wait, _)| (chat, wait))
    }
}

fn run(db: &EvaDb, mut review: impl FnMut(&Pending, &Chat, &AtomicBool) -> Option<()>) {
    let queue = &db.learning;
    let mut state = queue.state();
    // Keep the running item in the map until the result is settled. A new
    // arrival either wakes this worker or finds an empty map and starts one.
    while let Some((chat, wait)) = state.next_dream(Instant::now()) {
        if !wait.is_zero() {
            state = queue.changed.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner()).0;
            continue;
        }
        let chat = chat.clone();
        let job = state.dreams[&chat].clone();
        let expired = job.expires <= Instant::now();
        let stop = Arc::new(AtomicBool::new(false));
        if !expired {
            state.running = Some(Running { chat: chat.clone(), exclusive: true, stop: Arc::clone(&stop) });
        }
        drop(state);
        let completed = !expired && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            review(&job, &chat, &stop)
        })).ok().flatten().is_some();
        let finished = completed || !stop.load(Ordering::Relaxed);
        if finished && !completed {
            if let Ok(c) = db.open_conn() { let _ = job.forget(&c, &chat); }
        }
        state = queue.state();
        if !expired { state.running = None; }
        if finished && state.dreams.get(&chat).is_some_and(|p| p.message == job.message) {
            state.dreams.remove(&chat);
        }
        queue.changed.notify_all();
    }
}

impl Pending {
    fn review(
        &self, cfg: &EvaConfig, db: &EvaDb, chat: &Chat, stop: &AtomicBool,
        ask: impl FnOnce(&Lane, ModelPurpose, &str) -> Option<(String, String)>,
    ) -> Option<()> {
        if stop.load(Ordering::Relaxed) { return None }
        let (dot, thread) = chat;
        let project = crate::projects::project_for_turn(db, thread).ok()?;
        if project.as_ref().map(|p| p.id.as_str()).unwrap_or_default() != self.project { return None }
        let mut c = db.open_conn().ok()?;
        let options = dream::authorized(&c, dot, thread, &self.project, self.revision, self.message)?;
        let mut questions = Vec::new();
        {
            let mut q = c.prepare(
                "SELECT q.content FROM dream_pending p JOIN messages q ON q.id=p.question AND q.dot_id=p.dot_id AND q.thread_id=p.thread
                 WHERE p.dot_id=?1 AND p.thread=?2 AND p.project=?3 AND p.revision=?4 AND p.message<=?5
                   AND p.created>unixepoch()-?6 AND p.attempts<?7 AND q.sender='user' AND q.turn_outcome='done'
                   AND q.id>COALESCE((SELECT MAX(through_message) FROM learning_runs WHERE dot_id=?1 AND thread_id=?2),0)
                   AND NOT EXISTS(SELECT 1 FROM chat_files WHERE dot_id=?1 AND thread_id=?2 AND message_id=q.id)
                 ORDER BY p.message LIMIT 6").ok()?;
            let rows = q.query_map(params![dot,thread,self.project,self.revision,self.message,GIVE_UP.as_secs(),ATTEMPTS], |r| r.get::<_,String>(0)).ok()?;
            for row in rows {
                let request = crate::second_look::own_words(&row.ok()?)?;
                if request.contains("[REDACTED]") || db.secrets_vault.unsafe_for_memory(&request) { return None }
                questions.push(pass::clip(&request));
            }
        }
        if questions.is_empty() || stop.load(Ordering::Relaxed) { return None }
        let (lane, purpose) = dream::reviewer(cfg, db, &options).ok()?;
        let prior = dream::current(db, dot, &self.project).ok()?;
        let request = json!({"signal":self.reason.text(),"current":prior,"requests":questions}).to_string();
        // A zero cursor reserves a call against the daily limit even if stopped
        // or interrupted by a restart. It never advances the reviewed position.
        let t = c.transaction_with_behavior(TransactionBehavior::Immediate).ok()?;
        dream::authorized(&t, dot, thread, &self.project, self.revision, self.message)?;
        if t.execute("UPDATE dream_pending SET attempts=attempts+1 WHERE thread=?1 AND message<=?2 AND attempts<?3
                      AND EXISTS(SELECT 1 FROM dream_pending WHERE message=?2 AND attempts<?3)",
            params![thread,self.message,ATTEMPTS]).ok()? == 0 { return None }
        if t.execute("INSERT INTO learning_runs(dot_id,thread_id,through_message,model,drafts,created)
                      SELECT ?1,?2,0,?3,0,unixepoch() WHERE
                      (SELECT COUNT(*) FROM learning_runs WHERE dot_id=?1 AND created>=unixepoch('now','start of day'))<?4",
            params![dot,thread,lane.id,DAILY_LIMIT]).ok()? != 1 { return None }
        let run = t.last_insert_rowid();
        if stop.load(Ordering::Relaxed) { return None }
        t.commit().ok()?;
        let (reply, model) = ask(&lane, purpose, &request)?;
        let t = c.transaction_with_behavior(TransactionBehavior::Immediate).ok()?;
        if stop.load(Ordering::Relaxed) || !t.query_row("SELECT EXISTS(SELECT 1 FROM dream_pending WHERE message=?1)",
            [self.message], |r| r.get::<_,bool>(0)).ok()? { return None }
        let kept = dream::apply(&t, dot, thread, &self.project, self.message, self.revision, &model, &reply, &prior)?;
        self.forget(&t, chat)?;
        if t.execute("UPDATE learning_runs SET through_message=?2,model=?3,drafts=?4 WHERE id=?1",
            params![run,self.message,model,kept]).ok()? != 1 || stop.load(Ordering::Relaxed) { return None }
        t.commit().ok()?;
        db.append_audit("eva", "learning_pass", &format!("dot={dot} model={model} kept={kept}"));
        Some(())
    }
}

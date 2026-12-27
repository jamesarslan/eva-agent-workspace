//! A ticket makes sure that one request is carried out once, also when the connection broke and
//! the other Eva sends it again. The tickets that started a session also say who started it.
use crate::db::{now_iso, EvaDb};
use crate::other_evas::here::Here;
use eva_machines::other_eva::work::{No, Started};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, Weak};
use tokio::sync::OwnedMutexGuard;

type Turn = tokio::sync::Mutex<()>;

/// The tickets that are worked on now. The same one again waits until the first is done.
#[derive(Default)]
pub(in crate::other_evas) struct Turns(Mutex<HashMap<String, Weak<Turn>>>);

impl Turns {
    pub async fn take(&self, ticket: &str) -> OwnedMutexGuard<()> {
        let turn = {
            let mut all = self.0.lock().unwrap_or_else(|p| p.into_inner());
            all.retain(|_, turn| turn.strong_count() > 0);
            all.get(ticket).and_then(Weak::upgrade).unwrap_or_else(|| {
                let turn = Arc::new(Turn::default());
                all.insert(ticket.into(), Arc::downgrade(&turn));
                turn
            })
        };
        turn.lock_owned().await
    }
}

pub(in crate::other_evas) fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS other_eva_tickets (
            ticket TEXT PRIMARY KEY,
            actor TEXT NOT NULL,
            starts INTEGER NOT NULL,
            session TEXT NOT NULL DEFAULT '',
            number INTEGER NOT NULL DEFAULT 0,
            made_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS other_eva_tickets_session ON other_eva_tickets(session);",
    )
    .map_err(|e| e.to_string())
}

/// Do `work` for this ticket, or give back what it gave the first time. `starts` says that it makes
/// a session.
pub(super) async fn once(
    here: &Here,
    ticket: &str,
    actor: &str,
    starts: bool,
    work: impl Future<Output = Result<Started, No>>,
) -> Result<Started, No> {
    let _turn = here.turns().take(ticket).await;
    match kept(&here.db, ticket) {
        Err(_) => return Err(No::Failed),
        // Eva stopped in the middle of it. Nobody can tell how far it came, so it is not done again.
        Ok(Some(done)) if done.session.is_empty() => return Err(No::Failed),
        Ok(Some(done)) => return Ok(done),
        Ok(None) => {}
    }
    let sql = "INSERT INTO other_eva_tickets (ticket, actor, starts, made_at) VALUES (?1, ?2, ?3, ?4)";
    write(&here.db, sql, params![ticket, actor, starts, now_iso()])?;
    let done = work.await;
    if done.is_err() {
        write(&here.db, "DELETE FROM other_eva_tickets WHERE ticket=?1", params![ticket])?;
    }
    done
}

/// Written down before the message goes out: its agent asks at once who started it, and a message
/// that may have arrived is not sent again.
pub(super) fn made(db: &EvaDb, ticket: &str, done: &Started) -> Result<(), No> {
    let sql = "UPDATE other_eva_tickets SET session=?2, number=?3 WHERE ticket=?1";
    write(db, sql, params![ticket, done.session, done.number as i64])
}

/// Who started this session with a ticket. `None` when that cannot be read.
pub(super) fn started_by(db: &EvaDb, session: &str) -> Option<Option<String>> {
    let sql = "SELECT actor FROM other_eva_tickets WHERE session=?1 AND starts=1 ORDER BY actor LIMIT 1";
    db.open_conn().ok()?.query_row(sql, [session], |r| r.get(0)).optional().ok()
}

fn kept(db: &EvaDb, ticket: &str) -> Result<Option<Started>, String> {
    let row = |r: &rusqlite::Row<'_>| Ok(Started { session: r.get(0)?, number: r.get::<_, i64>(1)?.max(0) as u64 });
    db.open_conn()?
        .query_row("SELECT session, number FROM other_eva_tickets WHERE ticket=?1", [ticket], row)
        .optional()
        .map_err(|e| e.to_string())
}

fn write(db: &EvaDb, sql: &str, values: impl rusqlite::Params) -> Result<(), No> {
    let conn = db.open_conn().map_err(|_| No::Failed)?;
    conn.execute(sql, values).map(drop).map_err(|_| No::Failed)
}

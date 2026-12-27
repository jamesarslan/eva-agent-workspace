//! Work on another computer that goes on without questions. It takes two yeses, each given by the
//! owner at the computer it is about: here for work that starts here, and there for work that
//! arrives there. As long as one is missing, everything asks as usual.
//!
//! A session that was started with both goes on there without questions. When the owner takes the
//! yes back here, that computer has to hear it. So a row says where such sessions may run, and it
//! stays until the Eva there knows.
use super::Computers;
use crate::asking_off::Scope;
use crate::db::EvaDb;
use crate::remote_machines;
use eva_approvals::Boxes;
use eva_machines::other_eva::ASK_AGAIN;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::time::Duration;

/// Seconds until the owner's yes is looked at again, and between two tries to reach a computer. The
/// longer it does not answer, the rarer they get.
const SOON: i64 = 20;
const RARELY: i64 = 3_600;

/// Called whenever a database is opened, so it has to leave an existing one as it is.
pub(super) fn init_schema(conn: &Connection) -> Result<(), String> {
    let table = "CREATE TABLE IF NOT EXISTS works_freely (
        target  TEXT PRIMARY KEY,
        mark    TEXT NOT NULL,
        since   INTEGER,
        next_at INTEGER NOT NULL DEFAULT 0
    );";
    conn.execute_batch(table).map_err(|e| e.to_string())
}

/// The person of work that another Eva started here.
pub(crate) const ANOTHER_EVA: &str = super::answer::ACTOR;

/// The owner lets their other Evas work on this computer without questions.
pub(crate) fn here(db: &EvaDb) -> Option<Boxes> {
    db.everything(&Scope::OtherEvas).map(|yes| yes.boxes)
}

/// Both yeses are there for the computer with this saved address. The other one is what the Eva
/// there said when it last answered.
pub(crate) fn for_computer(db: &EvaDb, target: &str) -> Option<Boxes> {
    let computers = super::machines(&db.data_dir());
    let there = computers.labels().contains_key(target) && computers.eva_told(target).is_some_and(|told| told.free_work);
    db.everything(&scope(db, target)).filter(|_| there).map(|yes| yes.boxes)
}

/// The yes given here is there and counts.
pub(super) fn said_here(db: &EvaDb, target: &str) -> bool {
    db.everything(&scope(db, target)).is_some()
}

/// The same, and as far as this Eva knows the other one is missing.
pub(crate) fn only_here(db: &EvaDb, target: &str) -> bool {
    said_here(db, target) && for_computer(db, target).is_none()
}

/// The yes given here for a saved computer, as long as it is the same computer.
pub(crate) fn scope(db: &EvaDb, target: &str) -> Scope {
    let yes = super::machines(&db.data_dir()).free_work(target).unwrap_or_default();
    Scope::Computer { target: target.into(), yes }
}

/// The same for a yes that is given now.
pub(crate) fn scope_for_yes(db: &EvaDb, target: &str) -> Result<Scope, String> {
    let computers = super::machines(&db.data_dir());
    if computers.free_work(target).is_none() {
        db.forget_computer(target)?;
        computers.set_free_work(target, &uuid::Uuid::new_v4().simple().to_string()).map_err(|e| e.to_string())?;
    }
    Ok(scope(db, target))
}

/// The same for one step of an agent here. Only work on a saved computer has it.
pub(crate) fn for_step(db: &EvaDb, tool: &str, arguments: &Value) -> Option<Boxes> {
    let name = arguments["computer"].as_str().filter(|_| tool == super::tools::WORK)?;
    let computer = remote_machines::folder_machine(&db.data_dir(), name).ok()?;
    for_computer(db, &computer.target)
}

/// Work goes to this computer that nobody is asked about there.
pub(super) fn may_go_on(db: &EvaDb, target: &str) {
    change(db, "INSERT OR REPLACE INTO works_freely (target, mark) VALUES (?1, lower(hex(randomblob(16))))", target);
    db.computers.here.sent().notify_one();
}

fn change(db: &EvaDb, sql: &str, which: &str) {
    if let Err(e) = db.open_conn().and_then(|conn| conn.execute(sql, [which]).map_err(|e| e.to_string())) {
        eprintln!("free_work: could not save where sessions go on without questions: {e}");
    }
}

/// It answers again, so it need not wait for the next try.
pub(super) fn answers(db: &EvaDb, target: &str) {
    let sql = "UPDATE works_freely SET next_at = 0 WHERE target = ?1 AND next_at > 0";
    if db.open_conn().is_ok_and(|conn| conn.execute(sql, [target]).is_ok_and(|rows| rows > 0)) {
        db.computers.here.sent().notify_one();
    }
}

/// A computer where sessions may go on, although the yes here is gone or does not count now.
struct Left {
    target: String,
    /// Another one for each time that work went there.
    mark: String,
    /// It was asked and did not answer.
    missed: bool,
    next_at: i64,
}

fn left_behind(db: &EvaDb) -> Result<Vec<Left>, String> {
    let conn = db.open_conn()?;
    let text = |e: rusqlite::Error| e.to_string();
    let mut rows = conn.prepare("SELECT target, mark, since IS NOT NULL, next_at FROM works_freely").map_err(text)?;
    let rows = rows.query_map([], |r| Ok(Left { target: r.get(0)?, mark: r.get(1)?, missed: r.get(2)?, next_at: r.get(3)? })).map_err(text)?;
    let all = rows.collect::<Result<Vec<_>, _>>().map_err(text)?;
    Ok(all.into_iter().filter(|left| !said_here(db, &left.target)).collect())
}

fn left_on(db: &EvaDb, target: &str) -> Option<Left> {
    left_behind(db).unwrap_or_default().into_iter().find(|left| left.target == target)
}

/// How long until somebody has to look whether the yes is still there. A changed port, a lower level
/// or the terminal can end it without a word. `None` while nothing goes on freely anywhere.
pub(super) fn next_look(db: &EvaDb) -> Option<Duration> {
    let conn = db.open_conn().ok()?;
    let any = conn.query_row("SELECT 1 FROM works_freely LIMIT 1", [], |_| Ok(())).optional().ok()?;
    any.map(|()| Duration::from_secs(SOON as u64))
}

/// Tell every computer that has to know, when its time has come.
pub(super) async fn take_all_back(db: &EvaDb) {
    let now = chrono::Utc::now().timestamp();
    let saved = super::machines(&db.data_dir()).labels();
    for left in left_behind(db).unwrap_or_default().into_iter().filter(|left| left.next_at <= now) {
        match saved.contains_key(&left.target) {
            true => take_back(db, &left.target).await,
            // It was told before it was removed.
            false => change(db, "DELETE FROM works_freely WHERE target = ?1", &left.target),
        }
    }
}

/// The yes for this computer is gone. The sessions that work there without questions ask again as
/// soon as its Eva hears it. Nothing is sent when there can be none.
pub(crate) async fn take_back(db: &EvaDb, target: &str) {
    let Some(left) = left_on(db, target) else { return };
    let (link, to) = (Computers::of(db).link, target.to_string());
    let answer = tokio::task::spawn_blocking(move || link.request(&to, &json!({"do": ASK_AGAIN}))).await;
    if matches!(answer, Ok(Ok(answer)) if answer["ok"] == true) {
        // Not when work went there again in the meantime.
        change(db, "DELETE FROM works_freely WHERE mark = ?1", &left.mark);
        return;
    }
    let now = chrono::Utc::now().timestamp();
    let later = db.open_conn().and_then(|conn| {
        conn.execute(
            "UPDATE works_freely SET since = COALESCE(since, ?2),
             next_at = ?2 + MIN(MAX((?2 - COALESCE(since, ?2)) / 10, ?3), ?4) WHERE target = ?1",
            params![target, now, SOON, RARELY],
        )
        .map_err(|e| e.to_string())
    });
    if let Err(e) = later {
        eprintln!("free_work: could not save when to try again: {e}");
    }
}

/// What the owner has to know as long as a computer did not hear that they took their yes back.
pub(crate) fn not_told(db: &EvaDb, target: &str) -> Option<String> {
    left_on(db, target).filter(|left| left.missed)?;
    let labels = super::machines(&db.data_dir()).labels();
    Some(super::words::not_told(labels.get(target)?))
}

/// The computer is about to be removed, so this is the last time to tell it. Gives what the owner
/// has to know when it did not hear it.
pub(crate) async fn leave(db: &EvaDb, target: &str) -> Option<String> {
    db.ask_again(&scope(db, target));
    take_back(db, target).await;
    let name = super::machines(&db.data_dir()).labels().get(target).cloned()?;
    left_on(db, target).map(|_| super::words::left_alone(&name))
}

/// A computer was removed. Its yes goes with it, so that another one at the same address asks.
pub(crate) fn forget(db: &EvaDb, target: &str) {
    change(db, "DELETE FROM works_freely WHERE target = ?1", target);
    if let Err(e) = db.forget_computer(target) {
        eprintln!("free_work: could not forget the yes for a removed computer: {e}");
    }
}

#[cfg(test)]
pub(crate) mod tests;

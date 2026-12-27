//! Whether an account answered when it was last asked, so that its mark on the Models page tells the
//! truth. Only a message, or a check that a person asked for, writes here. Eva never asks by itself.
use super::*;
use eva_turns::{LaneFailure, TurnError, TurnOutcome};
use rusqlite::params;

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Health {
    /// What went wrong, in Eva's own words.
    pub(super) problem: String,
    /// What repairs it: `key`, `sign_in` or `account`. Empty when only time helps.
    pub(super) fix: String,
    pub(super) checked_at: i64,
}

/// All accounts that did not answer. Each model on this computer has a server of its own, so it is
/// kept as `local/<lane>`.
pub(super) fn all(conn: &rusqlite::Connection) -> Result<BTreeMap<String, Health>, LocalError> {
    let mut stmt = conn.prepare("SELECT account, problem, fix, checked_at FROM model_health").map_err(shared::conflict)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, Health { problem: r.get(1)?, fix: r.get(2)?, checked_at: r.get(3)? })))
        .map_err(shared::conflict)?;
    rows.collect::<Result<_, _>>().map_err(shared::conflict)
}

/// The name under which the health of a model on this computer is kept.
pub(super) fn here(lane: &Lane) -> String {
    format!("{THIS_COMPUTER}/{}", lane.id)
}

/// Whether a person has to repair this account before it answers again.
pub(super) fn broken(db: &EvaDb, account: &str) -> bool {
    let known = |conn: rusqlite::Connection| all(&conn).ok();
    db.open_conn().ok().and_then(known).is_some_and(|all| all.get(account).is_some_and(|health| !health.fix.is_empty()))
}

/// The account did not answer because of `why`. That a key is missing shows without asking.
pub(crate) fn failed(db: &EvaDb, account: &str, why: &str) {
    if crate::model_connections::not_set_up(why) {
        return;
    }
    let (problem, _) = why.split_once(". ").unwrap_or((why, ""));
    let fix = called::repair(account, why).unwrap_or_default();
    let now = chrono::Utc::now().timestamp();
    let keep = |conn: rusqlite::Connection| {
        conn.execute(
            "INSERT OR REPLACE INTO model_health(account, problem, fix, checked_at) VALUES (?1,?2,?3,?4)",
            params![account, format!("{}.", problem.trim_end_matches('.')), fix, now],
        ).map_err(|e| e.to_string())
    };
    // The note is for the page. A message never fails because of it.
    if let Err(error) = db.open_conn().and_then(keep) {
        eprintln!("eva-d: could not note that an account did not answer: {error}");
    }
}

/// The account answered or has a new key, so what went wrong before counts no more.
pub(crate) fn cleared(db: &EvaDb, account: &str) {
    let forget = |conn: rusqlite::Connection| {
        conn.execute("DELETE FROM model_health WHERE account=?1", [account])
            .and_then(|_| conn.execute("UPDATE model_lists SET problem='' WHERE account=?1 AND problem!=''", [account]))
            .map_err(|e| e.to_string())
    };
    if let Err(error) = db.open_conn().and_then(forget) {
        eprintln!("eva-d: could not note that an account works again: {error}");
    }
}

/// Where the health of the account behind a lane is kept.
fn place(db: &EvaDb, lane: &Lane) -> String {
    called::account_id(db, &lane.id).unwrap_or_else(|| match &lane.kind {
        LaneKind::Vertex { .. } => GOOGLE.into(),
        LaneKind::OpenAi { base_url, .. } if crate::model_catalog::address_place(base_url).is_this_computer() => here(lane),
        _ => format!("lane:{}", lane.id),
    })
}

/// Note which of the models that a message asked answered, and which accounts did not. An answer that
/// failed for another reason, such as a long chat, says nothing about the account.
pub(crate) fn after_turn(db: &EvaDb, lanes: &[Lane], turn: &Result<TurnOutcome, TurnError>) {
    let (asked, wrote): (&[LaneFailure], _) = match turn {
        Ok(outcome) => (&outcome.failed, Some(outcome.lane_id.as_str())),
        Err(TurnError::NoUsableLane { attempted, .. }) => (attempted, None),
        Err(_) => (&[], None),
    };
    let lane = |id: &str| lanes.iter().find(|lane| lane.id == id);
    for failure in asked {
        // The relay of an API account knows what the service said.
        let bridge = db.chat_bridge().filter(|bridge| bridge.id() == failure.lane_id);
        let relay = bridge.and_then(|bridge| bridge.reason())
            .or_else(|| db.stand_ins.as_ref()?.reason(&failure.lane_id));
        let own = failure.notice.as_deref().filter(|notice| {
            failure.later == eva_turns::Later::Limit || eva_turns::about_the_account(notice)
        });
        let why = relay.filter(|why| crate::model_connections::cannot_answer(why)).or(own);
        if let (Some(lane), Some(why)) = (lane(&failure.lane_id), why) {
            failed(db, &place(db, lane), why);
        }
    }
    if let Some(lane) = wrote.and_then(lane) {
        cleared(db, &place(db, lane));
    }
}

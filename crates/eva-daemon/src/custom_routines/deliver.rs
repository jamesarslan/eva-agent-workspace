//! The whole answer of a routine in the phone chat of its owner, when they ticked that on the
//! computer that runs Eva.
//!
//! A run is marked before anything leaves, so its answer goes out once at most, also when Eva
//! stops in the middle.

use super::*;
use crate::telegram::{self, Tg};

const SENDING: &str = "Sending to your phone chat";
const SENT: &str = "Sent to your phone chat";
const PART: &str = "Sent in part: Telegram did not take the rest";
const QUIET: &str = "Not sent: quiet hours";
const NO_CHAT: &str = "Not sent: no Telegram chat is connected";
const REFUSED: &str = "Not sent: Telegram refused it";
const NO_ANSWER: &str = "Not sent: Telegram did not answer";
const STOPPED: &str = "Eva stopped while sending, so it may be missing in your phone chat";
const NOT_HERE: &str = "Only you, at the computer that runs Eva, can turn this on.";

/// What an answer read in the person's apps leaves the computer with it, so only they turn this
/// on, there. Everybody who may change the routine can turn it off.
pub(super) fn may_turn_on(input: &RoutineInput, before: bool) -> Result<(), ChangeError> {
    if input.send_result == Some(true) && !before && !input.chosen_here {
        return Err((StatusCode::FORBIDDEN, None, NOT_HERE.into()));
    }
    Ok(())
}

/// The bot and the chat that the person connected: the ones in `eva.toml`, or a bot that was
/// linked under Messaging. The second one rests while the first is on.
pub(super) fn phone_chat(cfg: &EvaConfig, db: &EvaDb) -> Option<(Tg, i64)> {
    if !cfg.telegram.enabled {
        return crate::channels::phone_chat(db);
    }
    let bot = Tg::from_config(cfg).filter(|_| connected(cfg, db))?;
    Some((bot, cfg.telegram.owner_chat_id))
}

/// Whether there is such a chat. This does not open the vault.
pub(super) fn connected(cfg: &EvaConfig, db: &EvaDb) -> bool {
    if cfg.telegram.enabled { routines::brief_delivery_ready(cfg) } else { crate::channels::has_phone_chat(db) }
}

fn mark(db: &EvaDb, run: &str, from: &str, to: &str) -> bool {
    let sql = "UPDATE custom_routine_runs SET phone=?3 WHERE id=?1 AND phone=?2";
    db.open_conn().is_ok_and(|conn| conn.execute(sql, params![run, from, to]).is_ok_and(|n| n == 1))
}

/// Send the answer of a run that started by itself and ended well.
pub(super) fn send(
    cfg: &EvaConfig,
    db: &EvaDb,
    run: &CustomRoutineRun,
    answer: &str,
    now: DateTime<Utc>,
    chat: impl FnOnce() -> Option<(Tg, i64)>,
) {
    // The choice may have changed while the run was going.
    let Some(rec) = get_record(db, &run.routine_id).ok().flatten().filter(|rec| rec.send_result) else { return };
    if chain::nothing_to_hand_on(answer) || !mark(db, &run.id, "", SENDING) {
        return;
    }
    let told = if telegram::is_quiet_hours_at(cfg, now) {
        QUIET
    } else if let Some((bot, to)) = chat() {
        let text = db.secrets_vault.scrub_output(&format!("**{}**\n\n{}", rec.name, answer.trim()));
        let mut arrived = Vec::new();
        let sent = bot.send_parts(to, &text, &mut arrived);
        if !arrived.is_empty() {
            let (length, part) = (text.chars().count(), if sent.is_ok() { "" } else { " sent=in part" });
            db.append_audit("eva-routines", "routine_answer_sent", &format!("routine={} run={} characters={length}{part}", rec.id, run.id));
        }
        match sent {
            Ok(()) => SENT,
            Err(_) if !arrived.is_empty() => PART,
            Err(why) if telegram::was_refused(&why) => REFUSED,
            Err(_) => NO_ANSWER,
        }
    } else {
        NO_CHAT
    };
    mark(db, &run.id, SENDING, told);
}

/// Eva stopped between the mark and the answer of Telegram. Nobody knows whether it arrived, so it
/// is not sent again.
pub(super) fn recover(conn: &Connection) {
    let _ = conn.execute("UPDATE custom_routine_runs SET phone=?2 WHERE phone=?1", params![SENDING, STOPPED]);
}

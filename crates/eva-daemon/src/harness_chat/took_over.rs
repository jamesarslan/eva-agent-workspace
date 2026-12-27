//! The line under an answer that another model than the default wrote: which model did not answer,
//! why, and what repairs its account.
use super::*;
use crate::{chat_route::Absent, local::menu::called};

/// `absent` is the default of the owner when it could not even be asked.
pub(super) fn notice(cfg: &EvaConfig, db: &EvaDb, outcome: &eva_turns::TurnOutcome, absent: Option<&Absent>) -> Option<MessageNotice> {
    let (id, name, why) = match absent {
        Some(absent) => (&absent.id, called::account_model(cfg, db, &absent.id), Some(absent.why.as_str())),
        None => {
            let failed = outcome.failed.first()?;
            let why = db.chat_bridge().and_then(|bridge| bridge.reason()).or(failed.notice.as_deref());
            (&failed.lane_id, failed.label.clone(), why)
        }
    };
    let mut text = format!("{name} did not answer, so {} took over.", outcome.lane_label);
    if let Some(why) = why {
        text.push_str(&format!(" {}.", next_step::first_sentence(why)));
    }
    let repair = called::account_id(db, id).and_then(|account| {
        let fix = called::repair(&account, why?)?;
        Some(json!({"account": account, "fix": fix}))
    });
    Some(MessageNotice { data: repair, ..MessageNotice::new("agent_backup", text) })
}

//! `watch_video` in Chat: the videos of this chat, the usual card for a question that only the
//! person can answer, and a note under the reply that says who watched.
use super::{
    approval_step_key, one_line, ApprovalContext, ApprovalOutcome, ApprovalPrompt, EvaConfig, EvaDb, Tool,
};
use crate::artifacts_api::DeliveredArtifact;
use crate::video::{Asking, Choice, NowLane, Question, Reply, Room, VideoTool, NAME};
use crate::agent_usage::OthersUsage;
use rusqlite::OptionalExtension;
use serde_json::json;
use std::sync::{Arc, Mutex};

pub(super) fn tool(
    cfg: &EvaConfig, db: &EvaDb, approvals: &ApprovalContext, now: &NowLane, usage: OthersUsage,
    delivered: &Arc<Mutex<Vec<DeliveredArtifact>>>,
) -> Option<Box<dyn Tool>> {
    if Choice::load(&db.data_dir()).off {
        return None;
    }
    // Only the owner in front of this computer is asked.
    let asked = db.direct_chat && crate::memory::memory_owner(cfg, &approvals.actor);
    let mut room = Room::new(cfg, db, Arc::clone(now), usage, asked.then(|| asking(approvals)));
    room.own_only = !crate::agent_spaces::may_ask_others(db.agent.as_ref());
    room.chat = Some((approvals.dot_id.clone(), approvals.thread_id.clone()));
    room.notices = Some(Arc::clone(&approvals.notices));
    room.delivered = Some(Arc::clone(delivered));
    Some(Box::new(VideoTool(room)))
}

fn asking(approvals: &ApprovalContext) -> Asking {
    let ctx = approvals.clone();
    Arc::new(move |question: &Question| {
        let step_key = approval_step_key(NAME, &json!({ "question": question.title }));
        let decision = ctx.ask(ApprovalPrompt {
            tool: NAME.into(),
            event_tool_name: NAME.into(),
            summary: one_line(&question.title),
            title: question.title.clone(),
            action_label: question.action.clone(),
            body: question.body.clone(),
            detail: question.body.clone(),
            fingerprint: format!("{NAME}:{}", question.title),
            step_key,
            session_allow: None,
            facts: super::card::Facts::always(question.why),
        });
        match decision {
            ApprovalOutcome::Allow => Reply::Yes { keep: answered_here(&ctx, &question.title) },
            ApprovalOutcome::Declined(_) => Reply::No,
            _ => Reply::Nobody,
        }
    })
}

/// Whether the card was answered in Eva on this computer, and not by a phone or a messaging app.
fn answered_here(ctx: &ApprovalContext, title: &str) -> bool {
    let via: Option<String> = ctx.db.open_conn().ok().and_then(|conn| {
        conn.query_row(
            "SELECT e.decided_via FROM approvals a JOIN approval_exec e ON e.approval_id=a.id
             WHERE a.source_dot=?1 AND a.title=?2 AND json_extract(a.action_payload_json,'$.turn_id')=?3
             ORDER BY a.rowid DESC LIMIT 1",
            [&ctx.dot_id, title, &ctx.turn_id],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
    });
    via.as_deref() == Some("dashboard")
}

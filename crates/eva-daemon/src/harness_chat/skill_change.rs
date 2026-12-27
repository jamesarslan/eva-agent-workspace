//! A skill of the person changes from a chat only after they saw the difference and said yes.
use super::{approval_step_key, push_notice, ApprovalContext, ApprovalOutcome, ApprovalPrompt, EvaConfig, EvaDb, MessageNotice, Tool};
use crate::agent_spaces::own_skills::tool::{Ask, ManageSkill, NAME};
use crate::agent_spaces::own_skills::{By, Learning, Origin, NOTICE};
use serde_json::json;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

/// `manage_skill` for one turn in Chat. A lesson leaves its line under the answer.
#[allow(clippy::too_many_arguments)]
pub(super) fn tool(
    cfg: &EvaConfig, db: &EvaDb, dot: &str, thread: &str, learning: Learning, approvals: &ApprovalContext,
    notices: &Arc<Mutex<Vec<MessageNotice>>>, lane_read_only: &Arc<AtomicBool>, skills: &mut [eva_turns::SkillSource],
) -> Box<dyn Tool> {
    let origin = Origin { place: "chat", thread: thread.into(), turn: db.turn_id(), message: 0 };
    let notices = Arc::clone(notices);
    let kept = Arc::new(move |change: &_| {
        let notice = MessageNotice::new(NOTICE, crate::agent_spaces::own_skills::Change::line(change));
        // One line under the answer names all of them.
        if notices.lock().is_ok_and(|list| list.iter().all(|n| n.kind != NOTICE)) {
            push_notice(&notices, notice);
        }
    });
    let mut tool = ManageSkill::new(db, &cfg.connectors.skills_dirs, dot, By::Work, origin, learning, Some(ask(approvals)), kept);
    tool.lane_read_only = Arc::clone(lane_read_only);
    tool.watch(skills);
    Box::new(tool)
}

fn ask(approvals: &ApprovalContext) -> Ask {
    let approvals = approvals.clone();
    Arc::new(move |q| {
        let mut facts = super::card::Facts::always("This skill is yours, not one that Eva wrote.");
        let (old, new) = q.parts();
        facts.change = eva_approvals::changed_lines([(old.as_str(), new.as_str())]);
        let place = format!("It is in {}. The change counts everywhere the skill is used.", q.whose);
        let args = json!({"name": q.name, "old_text": old, "text": new});
        let prompt = ApprovalPrompt {
            tool: NAME.into(),
            event_tool_name: NAME.into(),
            summary: format!("Change your skill {}", q.name),
            title: format!("Change your skill {}?", q.name),
            action_label: "Change the skill".into(),
            body: place.clone(),
            detail: place,
            fingerprint: approval_step_key(NAME, &args),
            step_key: approval_step_key(NAME, &args),
            session_allow: None,
            facts,
        };
        match approvals.ask(prompt) {
            ApprovalOutcome::Allow => Ok(()),
            no => Err(format!("{}. Leave the skill as it is.", super::card::not_run(&no, NAME).0)),
        }
    })
}

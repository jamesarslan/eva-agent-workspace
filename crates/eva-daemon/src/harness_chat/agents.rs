//! The questions of coding agents of other makers in Chat. They go through the same gate as the
//! steps of Eva's own agent: the mode of the chat, the second look, one card for the person.
use super::{card, ApprovalContext, ApprovalOutcome, ApprovalPrompt, ApprovalTurnState, UiMsg};
use crate::acp_agents::Step;
use crate::agent_spaces::access::Guard;
use crate::config::EvaConfig;
use crate::db::{EvaDb, MessageNotice};
use crate::router::Progress;
use eva_approvals::{decide, reason, Mode, Verdict};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

/// The chat whose person may answer.
pub(crate) struct Place<'a> {
    pub cfg: &'a EvaConfig,
    pub db: &'a EvaDb,
    pub actor: &'a str,
    pub dot: &'a str,
    pub thread: &'a str,
    pub turn: &'a str,
    pub folder: &'a Path,
    pub project: Option<&'a str>,
}

#[derive(Clone)]
pub(crate) struct Gate {
    ctx: ApprovalContext,
    guard: Option<Arc<Guard>>,
    /// The agent as a person knows it.
    who: &'static str,
    only_looks: bool,
}

/// What the page hears while a question stands.
pub(crate) struct Words(mpsc::Receiver<UiMsg>);

impl Words {
    pub(crate) fn pass_on(&self, progress: Progress) {
        while let Ok(UiMsg::Progress(stage, text, model)) = self.0.try_recv() {
            progress(&stage, &text, model.as_deref());
        }
    }
}

impl Gate {
    pub(crate) fn new(place: &Place<'_>, who: &'static str, only_looks: bool) -> Result<(Self, Words), String> {
        let level = place.db.work_level();
        let access = place.db.project_access.limited(place.db.direct_chat, place.db.agent.as_ref(), place.project.unwrap_or(""), level);
        let guard = place.project.map(|project| Guard::new(place.db, place.dot, project, place.folder, access)).transpose()?.map(Arc::new);
        let (ui_tx, words) = mpsc::channel();
        let ctx = ApprovalContext {
            cfg: place.cfg.clone(),
            actor: place.actor.into(),
            db: place.db.clone(),
            dot_id: place.dot.into(),
            thread_id: place.thread.into(),
            turn_id: if place.turn.is_empty() { uuid::Uuid::new_v4().to_string() } else { place.turn.into() },
            workspace_path: place.folder.to_path_buf(),
            wait_timeout: Duration::from_secs(place.cfg.chat.approval_wait_secs.max(1)),
            cancel: Arc::default(),
            ui_tx,
            notices: Arc::default(),
            timed_out: Arc::default(),
            state: Arc::new(Mutex::new(ApprovalTurnState::default())),
            lane_read_only: Arc::default(),
            access,
            #[cfg(test)]
            tg_override: None,
        };
        // Eva cannot tell where the model of this agent runs, so what is said here counts as private,
        // whatever answered in this chat before.
        crate::second_look::answers(place.cfg, place.db, &format!("{}/{}", place.dot, place.thread), None);
        let scope = crate::asking_off::Scope::chat(place.dot, place.thread);
        place.db.chosen_access.forget(&scope);
        // "Allow everything" ends as soon as somebody else than the owner writes in the chat.
        if !crate::memory::memory_owner(place.cfg, place.actor) && place.db.ask_again(&scope) {
            place.db.append_audit(place.actor, "asking_on", &format!("chat {} somebody else wrote", place.thread));
        }
        Ok((Self { ctx, guard, who, only_looks }, Words(words)))
    }

    /// Whether the step may go on. It waits for the person when the mode of the chat asks, and
    /// `gone` ends that wait.
    pub(crate) fn asks(&self, step: &Step, gone: Arc<AtomicBool>) -> bool {
        let (db, folder) = (&self.ctx.db, &self.ctx.workspace_path);
        let starts = step.command.as_deref().is_some_and(|line| eva_trust::git_starts(&db.data_dir(), folder, line));
        let judged = crate::work_policy::judge_request(step.tool, &step.subject, folder)
            .with(crate::secret_values::in_text(db, &step.detail).then_some(reason::SECRET_VALUE))
            .with(starts.then_some(reason::FOLDER_PROGRAMS));
        if self.only_looks {
            return step.subject.read_only && decide(Mode::Changes, &judged) == Verdict::Run;
        }
        let mut facts = card::Facts::new(judged, card::ASKS);
        facts.judged = step.command.clone().filter(|_| step.subject.unclear.is_none());
        facts.folder = self.ctx.workspace_path.display().to_string();
        facts.change = step.change.clone();
        facts.command = step.command.clone().unwrap_or_default();
        let detail = [step.detail.as_str(), step.also.as_str()].iter().filter(|text| !text.is_empty()).copied().collect::<Vec<_>>().join("\n\n");
        let ctx = ApprovalContext { cancel: gone, ..self.ctx.clone() };
        let answer = ctx.ask(ApprovalPrompt {
            tool: step.tool.into(),
            event_tool_name: step.tool.into(),
            title: format!("{}: {}", self.who, step.subject.summary),
            action_label: step.subject.summary.clone(),
            summary: step.subject.summary.clone(),
            body: detail.clone(),
            fingerprint: format!("{}:{detail}", step.tool),
            step_key: format!("{}:{detail}", step.tool),
            detail,
            session_allow: None,
            facts,
        });
        // The folder or the access can have changed while the card stood there.
        matches!(answer, ApprovalOutcome::Allow) && self.guard.as_ref().is_none_or(|guard| guard.check().is_ok())
    }

    pub(crate) fn notices(&self) -> Vec<MessageNotice> { std::mem::take(&mut self.ctx.notices.lock().unwrap_or_else(|p| p.into_inner())) }

    /// Whether the person allowed the last step of this kind by hand.
    pub(crate) fn by_hand(&self, tool: &str) -> bool {
        let mut state = self.ctx.state.lock().unwrap_or_else(|p| p.into_inner());
        let at = state.allowed_by_hand.iter().position(|one| one == tool);
        at.and_then(|at| state.allowed_by_hand.remove(at)).is_some()
    }
}

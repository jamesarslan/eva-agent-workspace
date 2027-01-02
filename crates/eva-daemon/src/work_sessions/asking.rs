//! The mode of a Work session, "Allow everything" in Work, and the answers Eva then gives itself.
//! What runs, asks or is refused is decided in `eva-approvals`.
use super::{assignment, status_is_live, HarnessKind, LiveInner, LiveWorkSession, PendingApproval, WorkSessionError, WorkSessionManager};
use crate::asking_off::{self, Permission, Scope};
use crate::modes;
use crate::work_policy::{self, ApprovalSubject, SessionGrant, WorkGrant};
use eva_approvals::{decide, Boxes, Mode, Step, Verdict};
use eva_worklevel::WorkLevel;
use serde_json::{json, Value};
use std::path::Path;

/// Server-owned snapshot captured when a pending approval is created, so `allow_session`
/// re-verifies the exact original arguments, mode and live folder identity before storing a grant.
#[derive(Clone, Debug)]
pub(super) struct PendingGrantMeta {
    pub(super) mode: Mode,
    pub(super) folder_key: Option<String>,
    pub(super) native_args: Option<Value>,
    pub(super) omp_detail: Option<String>,
}

/// Why Eva answered by itself.
pub(super) const OFF: &str = "You allowed everything in this session.";
pub(super) const MODE: &str = "The mode of this session allows it.";
pub(super) const KIND: &str = "You allowed this kind of step for the session.";
pub(super) const THERE: &str = "You let Eva work freely on that computer.";
const NOT_RUNNING: &str = "This session is not running.";
const TWO_PEOPLE: &str = "Somebody else also wrote in this session, so Eva asks before each step.";
const NEVER_ASKS: &str = "This agent follows its own permission settings and does not ask Eva.";
const READS: &str = "This session only sends messages. It has no tools to ask about.";

/// Why this kind of session has no questions that Eva could answer itself.
fn has_no_questions(harness: HarnessKind, native_tools: bool) -> Option<&'static str> {
    match harness {
        HarnessKind::Eva if !native_tools => Some(READS),
        HarnessKind::Eva | HarnessKind::Omp | HarnessKind::Acp(_) => None,
        HarnessKind::Codex | HarnessKind::Claude | HarnessKind::Freehand => Some(NEVER_ASKS),
    }
}

/// Whether a session that is not made yet may start with asking switched off.
pub(super) fn can_start_without_asking(harness: HarnessKind, native_tools: bool, level: WorkLevel) -> Result<(), String> {
    if level < WorkLevel::Balanced {
        return Err(asking_off::too_safe());
    }
    has_no_questions(harness, native_tools).map_or(Ok(()), |why| Err(why.into()))
}

impl LiveWorkSession {
    /// Live filesystem identity of this session's project folder (`None` if missing or a symlink).
    pub(super) fn folder_key(&self) -> Option<String> {
        crate::directory::Directory::open(&self.cwd).map(|dir| dir.key().to_string())
    }

    /// Revoke every session grant if the effective mode, work level or project folder identity changed.
    pub(super) fn sync_grants(&self, inner: &mut LiveInner) {
        if inner.grant_context.is_none() {
            return;
        }
        let now = self.folder_key().map(|folder| (self.mode_locked(inner), folder));
        if inner.grant_context != now {
            inner.clear_grants();
        }
    }

    /// Revoke every active and pending repeat-approval grant for this session.
    /// Returns `true` if any active grant or pending repeat offer was cleared.
    pub(super) fn revoke_grants(&self) -> bool {
        self.inner.lock().map(|mut inner| inner.clear_grants()).unwrap_or(false)
    }

    /// Check eligibility under the same lock as mode changes and new writers.
    pub(super) fn stop_asking(&self, actor: &str, boxes: Boxes, turbo_only: bool) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(why) = self.cannot_stop_asking_locked(&inner) {
            return Err(why.into());
        }
        self.db.save_permission(&self.scope(), actor, boxes, turbo_only)?;
        inner.clear_grants();
        Ok(())
    }

    /// Somebody writes in this session. Another person than the one who started it ends "Allow
    /// everything" for good.
    pub(super) fn wrote(&self, inner: &mut LiveInner, actor: &str) {
        if actor == crate::other_evas::free::ANOTHER_EVA {
            note_elsewhere(&self.db, &self.id);
        }
        if inner.note_actor(actor) && self.db.ask_again(&self.scope()) {
            self.db.append_audit(actor, "asking_on", &format!("work/{} somebody else wrote", self.id));
        }
    }

    /// Somebody resumed this session.
    pub(super) fn end_everything_of_others(&self, actor: &str) {
        if self.db.everything(&self.scope()).is_some_and(|p| !p.actor.eq_ignore_ascii_case(actor)) {
            self.db.ask_again(&self.scope());
            self.revoke_grants();
        }
    }

    pub(super) fn scope(&self) -> Scope {
        Scope::Work(self.id.clone())
    }

    /// "Allow everything", while it counts, evaluated against an already-locked `inner` snapshot.
    fn everything_locked(&self, inner: &LiveInner) -> Option<Permission> {
        self.cannot_stop_asking_locked(inner)
            .is_none()
            .then(|| self.db.everything(&self.scope()))
            .flatten()
    }

    /// "Allow everything", while it counts. It stops counting as soon as a second person writes in
    /// the session.
    pub(super) fn everything(&self) -> Option<Permission> {
        self.db.everything(&self.scope()).filter(|_| self.cannot_stop_asking().is_none())
    }

    /// The mode that counts for the next step, evaluated against an already-locked `inner` snapshot.
    pub(super) fn mode_locked(&self, inner: &LiveInner) -> Mode {
        self.everything_locked(inner).map_or_else(|| self.chosen_mode(), |p| Mode::Everything(p.boxes))
    }

    /// The mode that counts for the next step. The computer's level is read every time.
    pub(super) fn mode(&self) -> Mode {
        self.everything().map_or_else(|| self.chosen_mode(), |p| Mode::Everything(p.boxes))
    }

    /// The mode without "Allow everything".
    fn chosen_mode(&self) -> Mode {
        self.trust_mode().clamped_to(eva_worklevel::current_level(&self.db.data_dir())).mode()
    }

    /// What the rules say about a step of OMP. `line` is its command.
    pub(super) fn judged(&self, tool: &str, subject: &crate::work_policy::ApprovalSubject, line: Option<&str>) -> Step {
        let starts = line.is_some_and(|line| eva_trust::git_starts(&self.db.data_dir(), &self.cwd, line));
        crate::work_policy::judge_request(tool, subject, &self.cwd).with(starts.then_some(eva_approvals::reason::FOLDER_PROGRAMS))
    }

    /// In Smart the judge looks at a command that the rules cannot tell. What a team was told to do
    /// is not what the person wrote, so there only the rules count.
    pub(super) fn second_look(&self, mode: Mode, step: Step, line: Option<&str>) -> eva_judge::Looked {
        let talk = || crate::second_look::Talk {
            said: if self.assignment.is_some() { Vec::new() } else { self.db.said_in_work(&self.id) },
            began: self.db.work_began(&self.id),
        };
        let working = self.working_model();
        crate::second_look::look(&self.cfg, &self.db, mode, step, line, &self.id, &self.cwd, &working, talk)
    }

    pub(super) fn working_model(&self) -> eva_judge::Working {
        match self.harness {
            HarnessKind::Omp => crate::second_look::working_omp(&self.db, &self.model_connection, &self.agent_model),
            // These programs can use a model at home. Nothing goes to a hosted judge without a yes.
            HarnessKind::Acp(_) => eva_judge::Working::somewhere(true),
            _ => crate::second_look::working_in(&self.id),
        }
    }

    /// Start the agent without what the folder brings, while nobody trusts it. The timeline says it once.
    pub(super) fn leave_out(&self, args: &mut Vec<String>) -> Result<(), String> {
        let Some(found) = crate::folder_trust::leave_out(&self.db.data_dir(), self.harness.as_str(), &self.cwd, args)? else { return Ok(()) };
        self.say_left_out(&found);
        Ok(())
    }

    pub(super) fn say_left_out(&self, found: &eva_trust::Found) {
        if !self.said_about(&found.checksum) {
            self.append_event("status", json!({"state": "warn", "text": eva_trust::left_out(found), "brings": found.checksum}));
        }
    }

    /// Whether this step would have asked, had the person not allowed everything.
    pub(super) fn runs_only_because_everything_does(&self, step: &Step) -> bool {
        self.everything().is_some() && decide(self.chosen_mode(), step) != Verdict::Run
    }

    /// Whether the owner said that work on that computer needs no question, whatever the mode here
    /// is. It counts where "Allow everything" would, and only when all words came from this computer.
    pub(super) fn free_there(&self, tool: &str, arguments: &Value, step: &Step) -> bool {
        let runs = |boxes| decide(Mode::Everything(boxes), step) == Verdict::Run;
        self.cannot_stop_asking().is_none()
            && crate::other_evas::free::for_step(&self.db, tool, arguments).is_some_and(runs)
            && !self.db.wrote_elsewhere(&self.id)
    }

    /// Whether such a step on another computer goes on now without a question.
    pub(super) fn goes_on(&self, tool: &str, arguments: &Value, step: &Step) -> bool {
        decide(self.mode(), step) == Verdict::Run || self.free_there(tool, arguments, step)
    }

    /// "Always allow this tool", for a waiting question about an app. When it cannot be saved, the
    /// question still waits.
    pub(super) fn keep_always(&self, actor: &str, request: &str) -> Result<(), WorkSessionError> {
        let app = {
            let inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            let mine = inner.grant_owner.as_deref().is_some_and(|owner| owner.eq_ignore_ascii_case(actor));
            inner.pending_approvals.iter().find(|a| mine && a.request_id == request).and_then(|a| a.app.clone())
        };
        let refused = |why: String| WorkSessionError::conflict("always_unavailable", why);
        let app = app.ok_or_else(|| refused("This step cannot be allowed for good. Allow it once or deny it.".into()))?;
        crate::harness_chat::always_allow(&self.db.data_dir(), &app).map_err(refused)?;
        self.db.append_audit(actor, "plugin_access", &format!("account={} tools={{\"{}\":\"allow\"}} session={}", app.always, app.tool, self.id));
        Ok(())
    }

    fn cannot_stop_asking_locked(&self, inner: &LiveInner) -> Option<&'static str> {
        if !status_is_live(&inner.status) {
            return Some(NOT_RUNNING);
        }
        if self.trust_mode() == super::TrustMode::ReadOnly {
            return Some(super::native::READ_ONLY_ASKING);
        }
        if self.assignment.is_some() {
            return Some("This job keeps the access you reviewed before starting it.");
        }
        if let Some(why) = has_no_questions(self.harness, self.native_tools) {
            return Some(why);
        }
        inner.grant_owner.is_none().then_some(TWO_PEOPLE)
    }

    fn cannot_stop_asking(&self) -> Option<&'static str> {
        let Ok(inner) = self.inner.lock() else {
            return Some(NOT_RUNNING);
        };
        self.cannot_stop_asking_locked(&inner)
    }

    /// Write down what was allowed without a question, for the timeline and the folded list.
    pub(super) fn note_automatic(&self, tool: &str, what: &str, why: &str) {
        let actor = self.inner.lock().ok().and_then(|inner| inner.grant_owner.clone());
        self.db.note_auto_allowed(&self.scope(), actor.as_deref().unwrap_or("owner"), tool, what);
        self.append_event("status", json!({"state": "auto_allowed", "tool_name": tool, "command": what, "text": why}));
    }

    /// A step that no mode allows. The agent hears the reason too.
    pub(super) fn note_refused(&self, tool: &str, what: &str, why: &str) {
        self.db.append_audit("eva-d", "step_refused", &format!("work/{} tool={tool} {why}", self.id));
        self.append_event("status", json!({"state": "refused", "tool_name": tool, "command": what, "text": why}));
    }

    /// Tell every open window which mode counts.
    pub(super) fn show_asking(&self) {
        let off = self.everything().is_some();
        let text = if off { "Eva allows everything in this session." } else { "Eva asks again in this session." };
        self.append_event("status", json!({"state": "asking", "asking_off": off, "text": text}));
    }
}

/// Whether "Allow everything" runs this step as it is first offered, with both groups still asking.
pub(super) fn everything_runs(step: &Step) -> bool {
    decide(Mode::Everything(Boxes::default()), step) == Verdict::Run
}

/// What "Allow this kind for the session" covers for one of Eva's own commands or file changes.
pub(super) fn native_grant(tool: &str, arguments: &Value, folder: &Path, step: &Step) -> Option<WorkGrant> {
    if step.refused().is_some() || step.irreversible() || step.kind == eva_approvals::Kind::Plugin {
        return None;
    }
    match tool {
        "write_file" | "edit_file" => {
            eva_approvals::scoped_grant(tool, arguments, step, folder, &[]).map(WorkGrant::FolderWrite)
        }
        "run_command" => {
            if let Some(scoped) = eva_approvals::scoped_grant(tool, arguments, step, folder, &[]) {
                return Some(WorkGrant::App(scoped));
            }
            if work_policy::asked_each_time(&step.findings).is_some() {
                return None;
            }
            let subject = ApprovalSubject {
                command: Some(work_policy::judged_line(arguments)),
                ..Default::default()
            };
            let assessment = work_policy::assess(tool, &subject, folder);
            work_policy::session_grant(tool, &subject, &assessment, folder).map(WorkGrant::Other)
        }
        "read_page" | "search_web" => {
            modes::scoped_grant(tool, arguments, step, folder).map(|_| WorkGrant::Other(SessionGrant::Web))
        }
        _ => None,
    }
}

fn with_prior_findings(mut fresh: Step, prior: &Step) -> Step {
    for finding in &prior.findings {
        if !fresh.findings.contains(finding) {
            fresh.findings.push(finding.clone());
        }
    }
    fresh
}

/// The same, read again when the person decides: the mode, folder or target file may have changed
/// since the question was shown.
pub(super) fn current_grant(
    live: &LiveWorkSession,
    inner: &LiveInner,
    pending: &PendingApproval,
    meta: Option<&PendingGrantMeta>,
) -> Option<WorkGrant> {
    if pending.irreversible || pending.cut || !pending.also.is_empty() {
        return None;
    }
    let current_folder = live.folder_key()?;
    if let Some(meta) = meta {
        if meta.mode != live.mode_locked(inner) || meta.folder_key.as_deref() != Some(current_folder.as_str()) {
            return None;
        }
    }
    if !live.native_tools {
        let detail = meta.and_then(|m| m.omp_detail.as_deref()).unwrap_or(&pending.detail);
        let subject = work_policy::parse_approval_detail(&pending.tool_name, detail);
        if pending.tool_name == "bash" && pending.command.as_deref() != subject.command.as_deref() {
            return None;
        }
        let line = pending.command.as_deref().filter(|_| pending.tool_name == "bash");
        let step = with_prior_findings(live.judged(&pending.tool_name, &subject, line), &pending.step);
        return work_policy::work_grant(&pending.tool_name, detail, &subject, &step, &live.cwd);
    }
    if super::native::check_project(live).is_err() {
        return None;
    }
    if pending.app.is_some() {
        return pending.grant.clone();
    }
    let arguments = meta.and_then(|m| m.native_args.as_ref())?;
    let step = with_prior_findings(
        modes::judge(&live.db, &pending.tool_name, arguments, &live.cwd),
        &pending.step,
    );
    native_grant(&pending.tool_name, arguments, &live.cwd, &step)
}

/// The words that say what a request does.
pub(super) fn says(pending: &PendingApproval) -> &str {
    pending.command.as_deref().filter(|text| !text.is_empty()).unwrap_or(&pending.summary)
}

fn note_elsewhere(db: &crate::db::EvaDb, session: &str) {
    if let Err(e) = db.note_elsewhere(session) {
        eprintln!("work_sessions: could not save that a message came from another device: {e}");
    }
}

impl WorkSessionManager {
    pub(crate) fn allow_for_session(&self, actor: &str, id: &str, boxes: Boxes) -> Result<(), String> {
        self.get_live(id).ok_or(NOT_RUNNING)?.stop_asking(actor, boxes, false)
    }

    /// Why "Allow everything" is not on offer in this session, in a sentence.
    pub(crate) fn cannot_stop_asking(&self, id: &str) -> Option<String> {
        match self.get_live(id) {
            Some(live) => live.cannot_stop_asking().map(str::to_string),
            None => Some(NOT_RUNNING.into()),
        }
    }

    /// The mode of a running session, for the terminal. `None` where Eva has no say.
    pub(crate) fn mode_label(&self, id: &str) -> Option<&'static str> {
        let live = self.get_live(id).filter(|live| has_no_questions(live.harness, live.native_tools).is_none())?;
        Some(if live.trust_mode() == super::TrustMode::ReadOnly { "Read only" } else { live.mode().label() })
    }

    pub(crate) fn asks_again(&self, id: &str) -> bool {
        let Some(live) = self.get_live(id) else { return false };
        let revoked = live.revoke_grants();
        live.show_asking();
        revoked
    }

    pub(crate) fn native_owner_session(&self, id: &str) -> bool {
        self.get_live(id).is_some_and(|s| s.harness == HarnessKind::Eva && s.native_tools && s.assignment.is_none())
    }

    /// A message written on a phone or another computer is not followed without questions, just as
    /// in Chat. Eva asks again in this session from before that message is sent.
    pub(crate) fn written_elsewhere(&self, actor: &str, id: &str) {
        note_elsewhere(&self.db, id);
        if let Some(live) = self.get_live(id) {
            live.revoke_grants();
        }
        let scope = Scope::Work(id.into());
        if self.db.ask_again(&scope) {
            self.db.append_audit(actor, "asking_on", &format!("work/{id} written on another device"));
            self.asks_again(id);
        }
    }

    /// Where the next answer to a question of this session comes from.
    pub(crate) fn decided_here(&self, id: &str, here: bool) {
        let Some(live) = self.get_live(id) else { return };
        live.inner.lock().unwrap_or_else(|p| p.into_inner()).decided_here = here;
    }

    /// Answer what already waits and no longer asks: the owner allowed everything, switched one of
    /// its groups off, or chose a mode that asks less.
    pub(crate) async fn answer_waiting(&self, id: &str) {
        let Some(live) = self.get_live(id) else { return };
        live.show_asking();
        let (owner, waiting) = {
            // A question that is being judged right now joins the list before this goes on.
            let _gate = live.approval_gate.lock().await;
            let mut inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            live.sync_grants(&mut inner);
            (inner.grant_owner.clone(), inner.pending_approvals.clone())
        };
        let Some(owner) = owner else { return };
        for pending in waiting {
            if assignment::check_omp(&live).is_err() {
                return;
            }
            // Read again for each question: the person may change the mode meanwhile.
            let why = if live.runs_only_because_everything_does(&pending.step) { OFF } else { MODE };
            if decide(live.mode(), &pending.step) != Verdict::Run {
                continue;
            }
            if self.answer_by_mode(&owner, id, &pending.request_id).await.is_ok() {
                live.note_automatic(&pending.tool_name, says(&pending), why);
            }
        }
    }
}

//! A question that stays open while a goal goes on. The agent does its other tasks. When the person
//! answers, the agent hears it with the next round, and a yes lets exactly this step run once.
use super::*;

pub(in crate::work_sessions) struct Parked {
    id: String,
    /// The step in a few words, for the agent and the report of the goal.
    pub(in crate::work_sessions) what: String,
    /// The tool, all that it was given, and for an app its account and the tool as it was.
    call: (String, Value, String),
    step: Step,
    yes: bool,
    /// The call that the yes is for has begun and can ask once more.
    begun: bool,
}

/// What the agent hears when it sends such a step again.
pub(super) enum Said {
    Yes,
    NotYet,
}

impl Parked {
    pub(super) fn new(id: &str, what: String, req: &ApprovalRequest, app: Option<&AppCall>, step: &Step) -> Self {
        Self { id: id.into(), what, call: call(req, app), step: step.clone(), yes: false, begun: false }
    }
}

fn call(req: &ApprovalRequest, app: Option<&AppCall>) -> (String, Value, String) {
    (req.tool_name.clone(), req.arguments.clone(), app.map(|app| app.which.clone()).unwrap_or_default())
}

impl crate::work_sessions::LiveInner {
    pub(in crate::work_sessions) fn is_parked(&self, id: &str) -> bool {
        self.parked.iter().any(|parked| parked.id == id)
    }

    /// What the person said meanwhile about exactly this step. Their yes is used up by it.
    ///
    /// Work on another computer can ask twice in one call: before it goes there, and for what that
    /// computer says about it. The second question has the reasons of the first one too, so a yes to
    /// it also lets the call begin, and stays for the second one until the call is over.
    pub(super) fn said_meanwhile(&mut self, req: &ApprovalRequest, app: Option<&AppCall>, step: &Step) -> Option<Said> {
        let call = call(req, app);
        let at = self.parked.iter().position(|parked| parked.call == call)?;
        let parked = &mut self.parked[at];
        if !parked.yes {
            return Some(Said::NotYet);
        }
        let all_in = |some: &Step, step: &Step| some.kind == step.kind && some.findings.iter().all(|f| step.findings.contains(f));
        let (covered, same) = (all_in(step, &parked.step), all_in(&parked.step, step));
        if covered && !same && req.tool_name == there::WORK && !std::mem::replace(&mut parked.begun, true) {
            return Some(Said::Yes);
        }
        self.parked.remove(at);
        // Something about the step is different now, so the person sees it again.
        (covered && same).then_some(Said::Yes)
    }

    /// The person answered it. Returns the step in a few words. The yes of a mode is not kept: the
    /// mode itself decides when the step comes again.
    pub(in crate::work_sessions) fn answer_parked(&mut self, id: &str, yes: bool, by_mode: bool) -> Option<String> {
        let at = self.parked.iter().position(|parked| parked.id == id)?;
        if yes && !by_mode {
            self.parked[at].yes = true;
            return Some(self.parked[at].what.clone());
        }
        Some(self.parked.remove(at).what)
    }
}

impl LiveWorkSession {
    /// A yes that let a call begin ends with it, also when no second question came.
    pub(super) fn call_is_over(&self) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).parked.retain(|parked| !parked.begun);
    }
}

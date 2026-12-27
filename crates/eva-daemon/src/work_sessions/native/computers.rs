//! The owner's other computers in a Work session with Eva Native. Only in a session that the owner
//! started here and writes in alone, not in a step of a Work plan.
use super::*;
use crate::agent_spaces::{other_computers, OtherComputers, Preferences};
use crate::other_evas::tools;

/// Who wrote here, and what the agent may do on other computers for them.
fn allowed(live: &LiveWorkSession, cfg: &EvaConfig, dot: &str, agent: Option<&Preferences>) -> Option<(String, OtherComputers)> {
    let writer = live.inner.lock().ok().and_then(|inner| inner.grant_owner.clone())?;
    let owner = live.assignment.is_none() && crate::memory::memory_owner(cfg, &writer);
    owner.then(|| (writer, other_computers(agent, dot)))
}

/// For a goal: nobody has to ask again and again whether an agent there is done.
const GOAL: &str = "\n\nEva herself looks after an agent there that you started or wrote to. When nothing else is left to do before it is done, end your turn with one sentence: the next one begins when it is done or waits for somebody.";

pub(super) fn prompt(live: &LiveWorkSession, cfg: &EvaConfig, dot: &str, agent: Option<&Preferences>) -> String {
    let Some((_, access)) = allowed(live, cfg, dot, agent) else { return String::new() };
    let works_there = access == OtherComputers::Work && tools::has_somewhere(&live.db, &live.id);
    if works_there && live.running_goal().is_some() { GOAL.into() } else { String::new() }
}

pub(super) fn tools(
    live: &Arc<LiveWorkSession>,
    cfg: &EvaConfig,
    dot: &str,
    agent: Option<&Preferences>,
    limit: Duration,
    cancel: &Arc<AtomicBool>,
) -> Vec<Box<dyn eva_harness::Tool>> {
    let Some((actor, access)) = allowed(live, cfg, dot, agent) else { return Vec::new() };
    let (asks, stop, runs) = (Arc::clone(live), Arc::clone(cancel), Arc::clone(live));
    tools::offer(tools::Place {
        db: live.db.clone(),
        actor,
        access,
        origin: tools::Origin::Work { session: live.id.clone() },
        ask: Arc::new(move |request, step| told_shortly(approve_call(&asks, request, Judged::There(step), limit, &stop))),
        goes_on: Arc::new(move |request, step| runs.goes_on(&request.tool_name, &request.arguments, step)),
    })
}

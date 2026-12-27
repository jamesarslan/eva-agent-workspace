//! What Eva Native keeps from a Work session. The skills are the ones of the same agent in Chat.
//! A lesson shows as one quiet line in the session, also when it comes after the answer.
use super::*;
use crate::agent_spaces::learning::{self, Busy};
use crate::agent_spaces::own_skills::tool::{Ask, ManageSkill, NAME, PROMPT, SHORT};
use crate::agent_spaces::own_skills::{self, By, Change, Learning, Origin};
use crate::agent_spaces::Preferences;
use crate::db::EvaDb;
use eva_harness::Tool;
use eva_router::Lane;

pub(super) struct Lessons {
    live: Arc<LiveWorkSession>,
    /// With a trace for this turn alone.
    db: EvaDb,
    agent: String,
    /// The one person who writes here. `None` when somebody else could teach something.
    person: Option<String>,
    learning: Learning,
    lane_read_only: Arc<AtomicBool>,
    _busy: Busy,
}

impl Lessons {
    pub(super) fn of(live: &Arc<LiveWorkSession>, cfg: &EvaConfig, agent: &str, prefs: Option<&Preferences>, role: ToolRole, cap: crate::policy::CapabilityLevel) -> Self {
        let person = live.inner.lock().unwrap_or_else(|p| p.into_inner()).grant_owner.clone();
        let person = person.filter(|actor| crate::memory::memory_owner(cfg, actor));
        let may = person.is_some() && role != ToolRole::ReadOnly && cap.allows(crate::policy::ActionKind::WriteSpace).is_ok();
        let mut db = live.db.clone();
        db.trace = Arc::default();
        Self {
            _busy: db.learning.work_started(agent, &live.id),
            learning: if may { Learning::of(&db, prefs) } else { Learning::Off },
            live: Arc::clone(live), db, agent: agent.into(), person, lane_read_only: Arc::default(),
        }
    }

    /// For the counters of this turn.
    pub(super) fn db(&self) -> &EvaDb {
        &self.db
    }

    pub(super) fn say(&self, words: &mut Words) {
        if self.learning != Learning::Off {
            words.about("manage_skill", PROMPT);
            words.say_or("", SHORT);
        }
    }

    /// Add the agent's own skills, and the tool that keeps them.
    pub(super) fn tool(&self, cfg: &EvaConfig, prefs: Option<&Preferences>, skills: &mut Vec<eva_turns::SkillSource>, limit: Duration, cancel: &Arc<AtomicBool>) -> Option<Box<dyn Tool>> {
        if self.person.is_some() {
            own_skills::offer(&self.db, &self.agent, prefs, None, skills);
        }
        self.db.trace.offered(skills);
        if self.learning == Learning::Off {
            return None;
        }
        let origin = Origin { place: "work", thread: self.live.id.clone(), ..Default::default() };
        let mut tool = ManageSkill::new(&self.db, &cfg.connectors.skills_dirs, &self.agent, By::Work, origin, self.learning,
            Some(ask(&self.live, limit, cancel)), tell(&self.live));
        tool.lane_read_only = Arc::clone(&self.lane_read_only);
        tool.watch(skills);
        Some(Box::new(tool))
    }

    pub(super) fn saw(&self, event: &TurnEvent) {
        match event {
            TurnEvent::Lane(LaneEvent::LaneStarted { read_only, .. }) => self.lane_read_only.store(*read_only, Ordering::Relaxed),
            TurnEvent::Harness(HarnessEvent::ToolFinished { name, .. }) => self.db.trace.tool(name),
            _ => {}
        }
    }

    /// The answer is there. A look back may follow once the session is quiet.
    pub(super) fn finish(self, cfg: &EvaConfig, added: &[Message], lane: Option<&Lane>, purpose: ModelPurpose) {
        let Some(person) = self.person.as_deref() else { return };
        if let Some(lane) = lane.filter(|_| self.learning != Learning::Off) {
            self.db.trace.answered(lane.clone(), purpose, false);
        }
        self.db.trace.ran(added);
        let asked = question(&self.db, &self.live.id).unwrap_or_default();
        learning::after_work(cfg, &self.db, &self.agent, &self.live.id, person, &asked, "done", tell(&self.live));
    }
}

/// The last message as the person wrote it.
fn question(db: &EvaDb, session: &str) -> Option<String> {
    let raw: String = db.open_conn().ok()?.query_row(
        "SELECT payload_json FROM work_session_events WHERE session_id=?1 AND kind='user_message' ORDER BY seq DESC LIMIT 1", [session], |r| r.get(0),
    ).ok()?;
    Some(serde_json::from_str::<Value>(&raw).ok()?["message"].as_str()?.to_owned())
}

fn tell(live: &Arc<LiveWorkSession>) -> Arc<dyn Fn(&Change) + Send + Sync> {
    let live = Arc::clone(live);
    Arc::new(move |change| {
        let line = json!({"state": "learned", "text": change.line(), "change": change.id});
        if live.is_live() {
            live.append_event("status", line);
        } else if let Ok(c) = live.db.open_conn() {
            let _ = super::super::db_append_event(&c, &live.id, "status", &line);
        }
    })
}

/// A skill of the person changes only after a yes to the difference, in every mode.
fn ask(live: &Arc<LiveWorkSession>, limit: Duration, cancel: &Arc<AtomicBool>) -> Ask {
    let (live, cancel) = (Arc::clone(live), Arc::clone(cancel));
    Arc::new(move |q| {
        let (old_text, new_text) = q.parts();
        let request = ApprovalRequest {
            tool_name: NAME.into(),
            kind: ToolKind::FileWrite,
            summary: format!("Change {} in {}", q.name, q.whose),
            arguments: json!({"old_text": old_text, "new_text": new_text}),
        };
        match approve(&live, &request, limit, &cancel) {
            ApprovalDecision::Allow => Ok(()),
            ApprovalDecision::Deny(why) => Err(why.unwrap_or_else(|| "The person said no. Leave the skill as it is.".into())),
        }
    })
}

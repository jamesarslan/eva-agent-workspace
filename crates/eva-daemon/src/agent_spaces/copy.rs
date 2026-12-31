//! One agent on its way to another Eva: the text a template holds, the skills it uses and its
//! routines. Chats, notes, keys, sign-ins, accounts, folders, models and extra permissions are
//! not in the type, so they cannot be sent. The Eva that receives a copy decides what changes,
//! and checks everything again before it changes anything.
use super::*;
use crate::custom_routines::{self as routines, CustomRoutineRecord as Record, RoutineClock, RoutineSchedule, ScheduleKind};
use crate::evidence_gate::find_secret_spans;
use crate::market::copy::{self as skills, SkillCopy, SkillMark, Standing};
use eva_machines::other_eva::{id_ok, plain};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Mutex;

const FORMAT: &str = "eva-agent-copy-1";
const TEMPLATE: &str = "eva-agent-1";
const MAX_SKILLS: usize = 64;
const MAX_ROUTINES: usize = 50;

/// The part that a downloaded agent template holds too.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Template {
    format: String,
    pub name: String,
    role: String,
    instructions: String,
    style: Style,
    avatar: String,
    color: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoutineCopy {
    name: String,
    pub prompt: String,
    pub schedule: RoutineSchedule,
    /// It uses connected accounts or sites, which stay behind.
    uses_accounts: bool,
    uses_sites: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    free_search: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    apps_only: bool,
}

/// What the agent has at home that stays there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StaysBehind {
    model: bool,
    accounts: bool,
    project: bool,
    screen: bool,
    other_skills: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bundle {
    format: String,
    pub id: String,
    pub agent: Template,
    /// Limits travel, so that a copy never may do more than the original.
    read_only: bool,
    ask_changes: bool,
    #[serde(default = "on", skip_serializing_if = "super::is_true")]
    internet: bool,
    starters: Vec<String>,
    pub skills: Vec<SkillCopy>,
    pub routines: Vec<RoutineCopy>,
    stays_behind: StaysBehind,
}

/// A copy from an older Eva does not speak of the internet: its agent could use it.
fn on() -> bool {
    true
}

/// The names in a copy and a fingerprint of every text. This is all that another Eva gets to
/// compare before the owner has confirmed the copy.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outline {
    format: String,
    id: String,
    name: String,
    role: String,
    instructions: String,
    look: String,
    read_only: bool,
    ask_changes: bool,
    #[serde(default = "on", skip_serializing_if = "super::is_true")]
    internet: bool,
    starters: Vec<String>,
    skills: Vec<SkillMark>,
    routines: Vec<RoutineMark>,
    stays_behind: StaysBehind,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RoutineMark {
    name: String,
    prompt: String,
    schedule: RoutineSchedule,
    uses_accounts: bool,
    uses_sites: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    free_search: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    apps_only: bool,
}

impl RoutineMark {
    fn says(&self, r: &Record) -> bool {
        (!self.free_search || r.free_search) && (!self.apps_only || r.apps_only) && mark(&r.prompt) == self.prompt && portable(&r.schedule) == self.schedule
    }
}

/// Why nothing was copied, or why one part stays out. Only these words cross between computers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum No {
    Gone,
    Archived,
    Secret,
    TooLarge,
    Unreadable,
    NameTaken,
    Busy,
    Changed,
    AlreadyRunning,
    NotAllowed,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Change {
    New,
    Changed,
    Same,
    /// This part is not copied. `why` says the reason.
    Skipped,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Why {
    StarterName,
    DatePassed,
    NoRoom,
    RoutinesOff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Part {
    Name,
    Role,
    Instructions,
    Look,
    Skills,
}

/// What the owner still has to choose on the computer that received the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Todo {
    Model,
    Accounts,
    Project,
    Screen,
    OtherSkills,
    SelectSkills,
    RoutineAccounts,
    RoutineSites,
    TurnOnRoutines,
    ReadOnly,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SkillPlan {
    pub name: String,
    pub change: Change,
    pub why: Option<Why>,
    /// Agents there that use the text that will be replaced.
    pub used_by: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoutinePlan {
    pub name: String,
    pub change: Change,
    pub why: Option<Why>,
    /// It is on there now and this copy switches it off.
    pub switches_off: bool,
    pub now: Option<RoutineCopy>,
}

/// What a copy would do on the computer that receives it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Plan {
    pub agent: Change,
    /// The agent there that changes. A new one gets its id when it is saved.
    pub id: Option<String>,
    pub parts: Vec<Part>,
    pub now: Option<Template>,
    pub skills: Vec<SkillPlan>,
    pub routines: Vec<RoutinePlan>,
    pub todo: Vec<Todo>,
    /// Names exactly this copy and exactly what it was compared with.
    pub stamp: String,
}

impl Plan {
    pub fn nothing_to_do(&self) -> bool {
        let settled = |c: Change| matches!(c, Change::Same | Change::Skipped);
        self.agent == Change::Same
            && self.skills.iter().all(|s| settled(s.change))
            && self.routines.iter().all(|r| settled(r.change))
    }

    /// Read a plan that another Eva made.
    pub fn read(answer: Value) -> Result<Self, No> {
        let plan: Self = serde_json::from_value(answer).map_err(|_| No::Unreadable)?;
        let good = plan.id.as_deref().is_none_or(id_ok)
            && mark_ok(&plan.stamp)
            && plan.parts.len() <= 5
            && plan.todo.len() <= 10
            && plan.now.as_ref().is_none_or(Template::good)
            && plan.skills.len() <= MAX_SKILLS
            && plan.skills.iter().all(|s| {
                plain(&s.name, 100) && s.used_by.len() <= 256 && s.used_by.iter().all(|a| line_ok(a, 120))
            })
            && plan.routines.len() <= MAX_ROUTINES
            && plan.routines.iter().all(|r| {
                line_ok(&r.name, routines::MAX_NAME_CHARS * 4) && r.now.as_ref().is_none_or(RoutineCopy::good)
            });
        good.then_some(plan).ok_or(No::Unreadable)
    }

    /// Whether it speaks about the same skills and routines, in the same order.
    pub fn covers(&self, outline: &Outline) -> bool {
        self.skills.iter().map(|s| &s.name).eq(outline.skills.iter().map(|s| &s.name))
            && self.routines.iter().map(|r| &r.name).eq(outline.routines.iter().map(|r| &r.name))
    }
}

/// Text without control characters or marks that turn its direction, as for a skill.
fn text_ok(text: &str, most: usize) -> bool {
    text.len() <= most
        && !text.chars().any(|c| {
            c.is_control() && !matches!(c, '\n' | '\r' | '\t')
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn line_ok(text: &str, most: usize) -> bool {
    text_ok(text, most) && !text.contains(['\n', '\r', '\t'])
}

/// A fingerprint, so that two computers can compare a text without sending it.
fn mark(text: &str) -> String {
    format!("{:x}", Sha256::digest(text))
}

fn mark_ok(mark: &str) -> bool {
    mark.len() == 64 && mark.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Template {
    fn of(dot: &db::DotProfile, options: &Options) -> Self {
        Self {
            format: TEMPLATE.into(),
            name: dot.name.clone(),
            role: dot.role.clone(),
            instructions: dot.instructions.clone(),
            style: options.style,
            avatar: options.avatar.clone(),
            color: options.color.clone(),
        }
    }

    fn good(&self) -> bool {
        self.format == TEMPLATE
            && !self.name.trim().is_empty()
            && line_ok(&self.name, 100)
            && line_ok(&self.role, 260)
            && text_ok(&self.instructions, 16_000)
            && plain(&self.avatar, 20)
            && plain(&self.color, 7)
    }

    /// The look is a few fixed words, but one mark is easier to compare than three.
    fn look(&self) -> String {
        mark(&json!([self.style, self.avatar, self.color]).to_string())
    }
}

impl RoutineCopy {
    fn of(r: &Record) -> Self {
        Self {
            name: r.name.clone(),
            prompt: r.prompt.clone(),
            schedule: portable(&r.schedule),
            uses_accounts: !r.plugins.is_empty(),
            uses_sites: !r.sites.is_empty(),
            free_search: r.free_search,
            apps_only: r.apps_only,
        }
    }

    fn good(&self) -> bool {
        !self.name.trim().is_empty()
            && line_ok(&self.name, routines::MAX_NAME_CHARS * 4)
            && text_ok(&self.prompt, routines::MAX_PROMPT_CHARS * 4)
            && schedule_ok(&self.schedule)
    }

    fn mark(&self) -> RoutineMark {
        RoutineMark {
            name: self.name.clone(),
            prompt: mark(&self.prompt),
            schedule: self.schedule.clone(),
            uses_accounts: self.uses_accounts,
            uses_sites: self.uses_sites,
            free_search: self.free_search,
            apps_only: self.apps_only,
        }
    }
}

/// A routine that waits for another one, or for a folder of this computer, starts by hand elsewhere.
fn portable(schedule: &RoutineSchedule) -> RoutineSchedule {
    match schedule.kind {
        ScheduleKind::AfterRoutine | ScheduleKind::NewFiles => {
            RoutineSchedule { kind: ScheduleKind::Manual, time: None, hours: None, when: None, on: None }
        }
        _ => schedule.clone(),
    }
}

fn schedule_ok(schedule: &RoutineSchedule) -> bool {
    schedule == &portable(schedule)
        && schedule.time.as_deref().is_none_or(|t| plain(t, 160))
        && schedule.on.as_deref().is_none_or(|on| plain(on, 500))
}

impl Bundle {
    /// Everything about one agent of this Eva that may leave this computer.
    pub fn pack(db: &EvaDb, id: &str) -> Result<Self, No> {
        let dot = db.get_dot(id).map_err(|_| No::Failed)?.ok_or(No::Gone)?;
        let saved = load(db, id).map_err(|_| No::Failed)?;
        if saved.as_ref().is_some_and(|p| p.archived) {
            return Err(No::Archived);
        }
        let options = saved.map(|p| p.options).unwrap_or_default();
        let all = skills::starter_names();
        let (starters, chosen) = match &options.tools {
            None => (all, Vec::new()),
            Some(tools) => tools.skills.iter().cloned().partition(|key| all.contains(key)),
        };
        let carried = skills::carry(db, &chosen).map_err(|_| No::Failed)?;
        let bundle = Self {
            format: FORMAT.into(),
            id: dot.id.clone(),
            agent: Template::of(&dot, &options),
            read_only: dot.capability == "read_only",
            ask_changes: options.ask_changes,
            internet: options.internet,
            stays_behind: StaysBehind {
                model: !options.model.is_default(),
                // Without a selection it could use every account.
                accounts: options.tools.as_ref().is_none_or(|t| !t.accounts.is_empty() || !t.servers.is_empty()),
                project: !options.project.is_empty(),
                screen: options.screen != Screen::Off,
                other_skills: carried.len() < chosen.len(),
            },
            starters,
            skills: carried,
            routines: routines::list_records(db)
                .map_err(|_| No::Failed)?
                .iter()
                .filter(|r| r.agent == id)
                .map(RoutineCopy::of)
                .collect(),
        };
        bundle.check(db)?;
        Ok(bundle)
    }

    /// Read a copy that came from another Eva.
    pub fn read(db: &EvaDb, answer: Value) -> Result<Self, No> {
        let bundle: Self = serde_json::from_value(answer).map_err(|_| No::Unreadable)?;
        bundle.check(db)?;
        Ok(bundle)
    }

    /// Both sides check the same things, before sending and before using.
    fn check(&self, db: &EvaDb) -> Result<(), No> {
        if self.skills.len() > MAX_SKILLS || self.routines.len() > MAX_ROUTINES {
            return Err(No::TooLarge);
        }
        if self.format != FORMAT
            || !id_ok(&self.id)
            || !self.agent.good()
            || self.starters.len() > 100
            || !self.starters.iter().all(|s| plain(s, 100))
            || self.skills.iter().any(|s| s.mark().is_err())
            || !self.routines.iter().all(RoutineCopy::good)
        {
            return Err(No::Unreadable);
        }
        let own = [&self.agent.name, &self.agent.role, &self.agent.instructions];
        let secret = own
            .into_iter()
            .chain(self.skills.iter().flat_map(|s| s.files().values()))
            .chain(self.routines.iter().flat_map(|r| [&r.name, &r.prompt]))
            .any(|text| !find_secret_spans(text).is_empty() || db.secrets_vault.unsafe_for_memory(text));
        if secret {
            return Err(No::Secret);
        }
        if serde_json::to_vec(self).map_or(true, |v| v.len() > eva_machines::other_eva::MAX_COPY - 1024) {
            return Err(No::TooLarge);
        }
        Ok(())
    }

    pub fn outline(&self) -> Result<Outline, No> {
        Ok(Outline {
            format: FORMAT.into(),
            id: self.id.clone(),
            name: self.agent.name.clone(),
            role: mark(&self.agent.role),
            instructions: mark(&self.agent.instructions),
            look: self.agent.look(),
            read_only: self.read_only,
            ask_changes: self.ask_changes,
            internet: self.internet,
            starters: self.starters.clone(),
            skills: self.skills.iter().map(SkillCopy::mark).collect::<Result<_, _>>().map_err(|_| No::Unreadable)?,
            routines: self.routines.iter().map(RoutineCopy::mark).collect(),
            stays_behind: self.stays_behind,
        })
    }

    /// Compare with this Eva. Changes nothing.
    pub fn plan(&self, cfg: &EvaConfig, db: &EvaDb, clock: &dyn RoutineClock) -> Result<Plan, No> {
        self.outline()?.plan(cfg, db, clock)
    }

    /// Do what `plan` said, if that is still what would happen. Each part is saved on its own, so
    /// after a failure the same copy can be sent again and only the rest is left to do.
    pub fn receive(&self, cfg: &EvaConfig, db: &EvaDb, clock: &dyn RoutineClock, stamp: &str) -> Result<Received, No> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let outline = self.outline()?;
        let plan = outline.plan(cfg, db, clock)?;
        if plan.stamp != stamp {
            return Err(No::Changed);
        }
        if plan.id.as_deref().is_some_and(|id| busy(db, id)) {
            return Err(No::Busy);
        }
        let records = routines::list_records(db).map_err(|_| No::Failed)?;
        let mut unfinished = Vec::new();
        let mut keys = Vec::new();
        for (skill, _) in self.skills.iter().zip(&plan.skills).filter(|(_, p)| p.change != Change::Skipped) {
            match skills::receive(db, skill) {
                Ok(key) => keys.push(key),
                Err(_) => unfinished.push(Unfinished::Skill(skill.mark().map(|m| m.name).unwrap_or_default())),
            }
        }
        let Ok(id) = self.save_agent(db, &plan, keys) else {
            // Without the agent there is nothing its routines could run with.
            unfinished.push(Unfinished::Agent(self.agent.name.clone()));
            return Ok(Received { id: plan.id.clone(), plan, unfinished });
        };
        db.screens.invalidate(&id);
        let changed = self.routines.iter().zip(outline.pairs(&records, plan.id.as_deref())).zip(&plan.routines);
        for ((copy, have), _) in changed.filter(|(_, p)| matches!(p.change, Change::New | Change::Changed)) {
            if copy.save(db, &id, have, clock).is_err() {
                unfinished.push(Unfinished::Routine(copy.name.clone()));
            }
        }
        Ok(Received { id: Some(id), plan, unfinished })
    }

    fn save_agent(&self, db: &EvaDb, plan: &Plan, keys: Vec<String>) -> Result<String, String> {
        let saved = plan.id.as_deref().map(|id| load(db, id)).transpose()?.flatten();
        let revision = saved.as_ref().map_or(0, |p| p.revision);
        let mut options = saved.map(|p| p.options).unwrap_or_default();
        let read_only = match &plan.id {
            Some(id) if plan.agent == Change::Same => return Ok(id.clone()),
            Some(id) => db.get_dot(id)?.is_some_and(|d| d.capability == "read_only"),
            None => {
                options.ask_changes = self.ask_changes;
                options.internet = self.internet;
                // Without a selection an agent may use every connected account of this computer.
                let mine = skills::starter_names();
                options.tools = Some(NativeScope {
                    accounts: Vec::new(),
                    servers: Vec::new(),
                    skills: self.starters.iter().filter(|s| mine.contains(s)).cloned().collect(),
                });
                arrives_read_only(db, self.read_only)
            }
        };
        if let Some(tools) = &mut options.tools {
            for key in keys {
                if !tools.skills.contains(&key) {
                    tools.skills.push(key);
                }
            }
        }
        options.style = self.agent.style;
        options.avatar = self.agent.avatar.clone();
        options.color = self.agent.color.clone();
        apply(
            db,
            Edit {
                id: plan.id.clone().unwrap_or_default(),
                revision,
                name: self.agent.name.clone(),
                role: self.agent.role.clone(),
                instructions: self.agent.instructions.clone(),
                archived: false,
                options,
                confirm_full: false,
                read_only,
                memory: None,
            },
        )
    }
}

impl Outline {
    /// Read the outline of a copy that another Eva wants to send.
    pub fn read(sent: Value) -> Result<Self, No> {
        let outline: Self = serde_json::from_value(sent).map_err(|_| No::Unreadable)?;
        let good = outline.format == FORMAT
            && id_ok(&outline.id)
            && !outline.name.trim().is_empty()
            && line_ok(&outline.name, 100)
            && [&outline.role, &outline.instructions, &outline.look].into_iter().all(|m| mark_ok(m))
            && outline.starters.len() <= 100
            && outline.starters.iter().all(|s| plain(s, 100))
            && outline.skills.len() <= MAX_SKILLS
            && outline.skills.iter().all(|s| plain(&s.name, 100) && mark_ok(&s.digest))
            && outline.routines.len() <= MAX_ROUTINES
            && outline.routines.iter().all(|r| {
                line_ok(&r.name, routines::MAX_NAME_CHARS * 4) && mark_ok(&r.prompt) && schedule_ok(&r.schedule)
            });
        good.then_some(outline).ok_or(No::Unreadable)
    }

    fn differs(&self, now: &Template) -> Vec<Part> {
        [
            (Part::Name, self.name == now.name),
            (Part::Role, self.role == mark(&now.role)),
            (Part::Instructions, self.instructions == mark(&now.instructions)),
            (Part::Look, self.look == now.look()),
        ]
        .into_iter()
        .filter(|(_, same)| !same)
        .map(|(part, _)| part)
        .collect()
    }

    /// The agent here that this copy would change: the one with its name, or with its id.
    fn counterpart(&self, dots: &[db::DotProfile]) -> Result<Option<db::DotProfile>, No> {
        let named = dots.iter().find(|d| d.name.eq_ignore_ascii_case(&self.name));
        let same_id = dots.iter().find(|d| d.id == self.id);
        match (named, same_id) {
            (Some(a), Some(b)) if a.id != b.id => Err(No::NameTaken),
            (found, other) => Ok(found.or(other).cloned()),
        }
    }

    /// The routine here that each copied one stands for. Several routines of an agent can have the
    /// same name, so each one here is used once, and first for the copy that is equal to it.
    fn pairs<'a>(&self, records: &'a [Record], agent: Option<&str>) -> Vec<Option<&'a Record>> {
        let mut free: Vec<_> = records.iter().filter(|r| Some(r.agent.as_str()) == agent).collect();
        let mut take = |copy: &RoutineMark, equal: bool| {
            let at = free.iter().position(|r| r.name.eq_ignore_ascii_case(&copy.name) && (!equal || copy.says(r)))?;
            Some(free.remove(at))
        };
        let equal: Vec<_> = self.routines.iter().map(|copy| take(copy, true)).collect();
        equal.into_iter().zip(&self.routines).map(|(have, copy)| have.or_else(|| take(copy, false))).collect()
    }

    /// Compare with this Eva. Changes nothing.
    pub fn plan(&self, cfg: &EvaConfig, db: &EvaDb, clock: &dyn RoutineClock) -> Result<Plan, No> {
        let failed = |_: String| No::Failed;
        let mine = self.counterpart(&db.list_dots().map_err(failed)?)?;
        let id = mine.as_ref().map(|d| d.id.clone());
        let saved = id.as_deref().map(|id| load(db, id)).transpose().map_err(failed)?.flatten();
        if saved.as_ref().is_some_and(|p| p.archived) || mine.as_ref().is_some_and(|d| !d.enabled) {
            return Err(No::Archived);
        }
        // The new agent's handle can belong to one that was renamed.
        if mine.is_none() && db.get_dot(&create_id(&self.name)).map_err(failed)?.is_some() {
            return Err(No::NameTaken);
        }
        let options = saved.map(|p| p.options).unwrap_or_default();
        let now = mine.as_ref().map(|d| Template::of(d, &options));
        let selected = options.tools.as_ref().map(|t| &t.skills);

        let mut found = Vec::new();
        let mut replaced = Vec::new();
        let (mut unselected, mut adds) = (false, false);
        for skill in &self.skills {
            let (change, why, key, used_by) = match skills::standing(db, skill).map_err(failed)? {
                Standing::New => (Change::New, None, None, Vec::new()),
                Standing::Same(key) => (Change::Same, None, Some(key), Vec::new()),
                Standing::Differs { key, digest, agents, .. } => {
                    replaced.push(digest);
                    (Change::Changed, None, Some(key), agents)
                }
                Standing::Starter => (Change::Skipped, Some(Why::StarterName), None, Vec::new()),
            };
            if change != Change::Skipped {
                unselected |= mine.is_some() && selected.is_none();
                adds |= selected.is_some_and(|keys| !key.is_some_and(|key| keys.contains(&key)));
            }
            found.push(SkillPlan { name: skill.name.clone(), change, why, used_by });
        }

        let records = routines::list_records(db).map_err(failed)?;
        let mut room = cfg.routines.max_custom.saturating_sub(records.len());
        let mut timed = Vec::new();
        for (copy, have) in self.routines.iter().zip(self.pairs(&records, id.as_deref())) {
            let same = have.is_some_and(|r| copy.says(r));
            let late = copy.schedule.kind == ScheduleKind::Once
                && routines::days::still_ahead(&copy.schedule, clock).is_err();
            let (change, why) = match have {
                Some(_) if same => (Change::Same, None),
                _ if !cfg.routines.custom_enabled => (Change::Skipped, Some(Why::RoutinesOff)),
                _ if late => (Change::Skipped, Some(Why::DatePassed)),
                Some(_) => (Change::Changed, None),
                None if room == 0 => (Change::Skipped, Some(Why::NoRoom)),
                None => {
                    room -= 1;
                    (Change::New, None)
                }
            };
            timed.push(RoutinePlan {
                name: copy.name.clone(),
                change,
                why,
                switches_off: change == Change::Changed && have.is_some_and(|r| r.enabled),
                now: have.filter(|_| change == Change::Changed).map(RoutineCopy::of),
            });
        }

        let mut parts = now.as_ref().map(|n| self.differs(n)).unwrap_or_default();
        if adds {
            parts.push(Part::Skills);
        }
        let agent = match &now {
            None => Change::New,
            Some(_) if parts.is_empty() => Change::Same,
            Some(_) => Change::Changed,
        };
        let new = agent == Change::New;
        let arrives = |uses: fn(&RoutineMark) -> bool| {
            self.routines.iter().zip(&timed).any(|(r, p)| p.change == Change::New && uses(r))
        };
        let behind = self.stays_behind;
        let todo = [
            (Todo::ReadOnly, new && !self.read_only && arrives_read_only(db, self.read_only)),
            (Todo::Model, new && behind.model),
            (Todo::Accounts, new && behind.accounts),
            (Todo::Project, new && behind.project),
            (Todo::Screen, new && behind.screen),
            (Todo::OtherSkills, new && behind.other_skills),
            (Todo::SelectSkills, unselected),
            (Todo::RoutineAccounts, arrives(|r| r.uses_accounts)),
            (Todo::RoutineSites, arrives(|r| r.uses_sites)),
            (Todo::TurnOnRoutines, timed.iter().any(|p| matches!(p.change, Change::New | Change::Changed))),
        ];
        let mut plan = Plan {
            agent,
            id,
            parts,
            now: now.filter(|_| agent == Change::Changed),
            skills: found,
            routines: timed,
            todo: todo.into_iter().filter(|(_, wanted)| *wanted).map(|(todo, _)| todo).collect(),
            stamp: String::new(),
        };
        let seen = serde_json::to_vec(&(self, &plan, replaced)).map_err(|_| No::Failed)?;
        plan.stamp = format!("{:x}", Sha256::digest(seen));
        Ok(plan)
    }

    pub fn digest(&self) -> Result<String, No> {
        Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(self).map_err(|_| No::Failed)?)))
    }
}

/// On a computer set to Safe a new agent can only be read-only.
fn arrives_read_only(db: &EvaDb, read_only: bool) -> bool {
    read_only || eva_worklevel::current_level(&db.data_dir()) == WorkLevel::Safe
}

fn busy(db: &EvaDb, id: &str) -> bool {
    db.open_conn().is_ok_and(|c| {
        c.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE dot_id=?1 AND turn_outcome='running')",
            [id],
            |r| r.get(0),
        )
        .unwrap_or(false)
    })
}

impl RoutineCopy {
    /// A copied routine is always saved switched off, and its answers stay in Eva. One that is here
    /// already keeps the accounts and sites that were chosen for it here.
    fn save(&self, db: &EvaDb, agent: &str, have: Option<&Record>, clock: &dyn RoutineClock) -> Result<(), String> {
        let mut input = routines::RoutineInput::of(&self.name, &self.prompt, agent, &self.schedule);
        input.enabled = Some(false);
        // A copy must honor both computers’ restrictions. Old receivers deny
        // unknown fields, so they cannot silently drop a true restriction.
        input.apps_only = Some(self.apps_only || have.is_some_and(|r| r.apps_only));
        input.free_search = Some(self.free_search || have.is_some_and(|r| r.free_search));
        let mut checked = routines::validate_input(db, &input, None).map_err(|e| e.message)?;
        match have {
            Some(have) => {
                checked.plugins = have.plugins.clone();
                checked.sites = have.sites.clone();
                checked.browser = have.browser;
                checked.send_result = Some(false);
                routines::update_routine(db, have, checked, clock)
            }
            None => routines::create_routine(db, checked, clock),
        }
        .map(|_| ())
    }
}

/// What a receiving Eva did.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Received {
    pub id: Option<String>,
    pub plan: Plan,
    /// Parts that could not be saved. Everything else was.
    pub unfinished: Vec<Unfinished>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Unfinished {
    Agent(String),
    Skill(String),
    Routine(String),
}

impl Unfinished {
    fn name(&self) -> &str {
        let (Self::Agent(name) | Self::Skill(name) | Self::Routine(name)) = self;
        name
    }
}

impl Received {
    pub fn read(answer: Value) -> Result<Self, No> {
        let mut got: Self = serde_json::from_value(answer).map_err(|_| No::Unreadable)?;
        got.plan = Plan::read(json!(got.plan))?;
        let good = got.id.as_deref().is_none_or(id_ok)
            && got.unfinished.len() <= MAX_SKILLS + MAX_ROUTINES + 1
            && got.unfinished.iter().all(|u| line_ok(u.name(), 400));
        good.then_some(got).ok_or(No::Unreadable)
    }
}

#[cfg(test)]
mod tests;

//! "Set up an agent that writes my brief every morning." The model describes
//! the agent, its screen and its schedule in one call. Nothing changes until
//! the owner presses Set it up under the reply. Then Eva creates everything
//! together through the same checks as the Agents and Routines pages.
use super::model_words::Models;
use super::setup_args::{self, LastWrong, Wrong};
use super::suggestions::Pending;
use super::*;
use crate::custom_routines::{
    self, can_start, days, site_host, spoken, watch, Browser, CustomRoutineRecord, CustomRoutineView, RawScheduleInput, RoutineClock,
    RoutineInput, RoutineSchedule, ScheduleKind,
};
use crate::harness_chat::PluginLoader;
use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex};

mod team;
pub(crate) use team::{init, settle};
pub(super) use team::{members, MADE};

/// An agent to create, or an existing one named by `name`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct AgentPlan {
    name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    role: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    instructions: String,
    screen: Screen,
    /// The model of its chats, as `lane:<id>[:<level>]`. Empty keeps what it has.
    #[serde(skip_serializing_if = "String::is_empty")]
    model: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct RoutinePlan {
    /// ID or name of a saved routine to change instead of adding one.
    #[serde(skip_serializing_if = "String::is_empty")]
    change: String,
    name: String,
    request: String,
    schedule: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    time: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hours: Option<u32>,
    #[serde(skip_serializing_if = "String::is_empty")]
    when: String,
    /// Days for a weekly schedule, the date of a one-time one, or what else starts it: another
    /// routine, a page or a folder. `team:0` is the first member of the same team.
    #[serde(skip_serializing_if = "String::is_empty")]
    on: String,
    /// For a change, `None` keeps what is saved and an empty list removes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    sites: Option<Vec<String>>,
    /// Whose browser it reads the sites in. `None` when nobody said so. The card then offers what
    /// fits this computer, and pressing the button on it sends the choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    browser: Option<Browser>,
    #[serde(skip_serializing_if = "Option::is_none")]
    apps: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    paused: Option<bool>,
    /// The one model that answers, as `lane:<id>[:<level>]`. `None` keeps what is saved.
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Setup {
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<AgentPlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    routine: Option<RoutinePlan>,
    /// Sites where the owner signs in by hand, in the agent's own browser. One list with the
    /// sites of the routine: `None` means all of those, and each of these is read as well.
    #[serde(skip_serializing_if = "Option::is_none")]
    sign_in: Option<Vec<String>>,
    /// Agents that work together, each with its own agent, routine and sign-ins. Then the fields
    /// above are empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    team: Vec<Setup>,
}

type Loader = Option<Arc<dyn PluginLoader>>;

/// Agents and routines whose saved text the model has read during this turn.
pub(super) type Read = Arc<Mutex<BTreeSet<String>>>;

fn same(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

fn find_agent(db: &EvaDb, name: &str) -> Option<crate::db::DotProfile> {
    let dots = db.list_dots().ok()?;
    dots.into_iter()
        .filter(|d| d.enabled)
        .find(|d| same(&d.id, name) || same(&d.name, name))
}

fn agent_name(db: &EvaDb, id: &str) -> String {
    db.get_dot(id).ok().flatten().map_or_else(|| id.to_owned(), |dot| dot.name)
}

fn find_routine(db: &EvaDb, name: &str) -> Option<CustomRoutineRecord> {
    let rows = custom_routines::list_records(db).ok()?;
    rows.into_iter()
        .find(|r| same(&r.id, name) || same(&r.name, name))
}

/// The ID of a routine by its own name, or by the name of an agent that has only this one.
fn named_routine(db: &EvaDb, name: &str) -> Option<String> {
    let of_agent = || {
        let agent = find_agent(db, name)?;
        let mut rows = custom_routines::list_records(db).ok()?.into_iter().filter(|r| r.agent == agent.id);
        rows.next().filter(|_| rows.next().is_none())
    };
    find_routine(db, name).or_else(of_agent).map(|r| r.id)
}

/// Accounts the plan names, and names that are not connected yet.
fn accounts(loader: &Loader, wanted: &[String]) -> (Vec<(String, String)>, Vec<String>) {
    let saved = loader
        .as_ref()
        .map(|l| l.every_account())
        .unwrap_or_default();
    let (mut found, mut missing) = (Vec::new(), Vec::new());
    for name in wanted {
        match saved.iter().find(|c| {
            same(&c.account_id, name) || same(&c.key, name) || same(&c.plugin_name, name)
        }) {
            Some(c) => {
                let item = (c.account_id.clone(), c.plugin_name.clone());
                if !found.contains(&item) {
                    found.push(item);
                }
            }
            None => missing.push(name.clone()),
        }
    }
    (found, missing)
}

/// The account behind an app name, once it is connected.
pub(super) fn connected(loader: &dyn PluginLoader, app: &str) -> Option<String> {
    let saved = loader.every_account();
    saved.into_iter().find(|c| same(&c.key, app) || same(&c.plugin_name, app)).map(|c| c.account_id)
}

/// Turn on a browser that keeps sign-ins, as pressing Sign in asks for.
pub(super) fn allow_sign_in(db: &EvaDb, agent: &str) -> Result<Edit, String> {
    let name = agent_name(db, agent);
    AgentPlan { name, screen: Screen::Browser, ..Default::default() }.edit(db, true, false)
}

/// Turn on a private browser of this computer and nothing else. It keeps no sign-ins on a Mac.
pub(super) fn turn_on_browser(db: &EvaDb, agent: &str) -> Result<Edit, String> {
    let name = agent_name(db, agent);
    let mut edit = AgentPlan { name, screen: Screen::Browser, ..Default::default() }.edit(db, false, false)?;
    // Another agent can have the ID of this one as its name.
    if edit.id != agent {
        return Err(STALE.into());
    }
    edit.options.machine.clear();
    Ok(edit)
}

/// Whether a changed routine still starts after the same routine, page or folder.
fn kept_start(db: &EvaDb, r: &RoutinePlan) -> bool {
    !r.on.is_empty() && find_routine(db, &r.change).is_some_and(|old| old.schedule.on.as_ref() == Some(&r.on))
}

const SITES: &str = r#""sites":["mail.google.com"]"#;

/// Reduce site names to hosts, in place.
fn hosts(field: &'static str, sites: &mut Vec<String>) -> Result<(), Wrong> {
    if sites.iter().any(|s| s.len() > 200) {
        return Err(Wrong::new(field, "A site name is too long.", SITES));
    }
    for site in sites.iter_mut() {
        *site = site_host(site).ok_or_else(|| {
            Wrong::new(field, format!("'{site}' is not a public https site name."), SITES)
        })?;
    }
    Ok(())
}

impl Setup {
    /// The sites a routine reads and the sites the person signs in to are one list. What one of
    /// them leaves out comes from the other. `saved` are the sites a changed routine had: for
    /// those the person was asked before.
    fn one_list(&mut self, saved: &[String]) -> Result<(), Wrong> {
        if let Some(sign_in) = &mut self.sign_in {
            hosts("sign_in", sign_in)?;
        }
        let Some(r) = &mut self.routine else {
            let all = self.sign_in.take().unwrap_or_default();
            self.sign_in = Some(steps::sign_ins(&all));
            return Ok(());
        };
        let sites = r.sites.get_or_insert_default();
        hosts("routine.sites", sites)?;
        let known = steps::sign_ins(saved);
        let sign_in = self.sign_in.take().unwrap_or_else(|| {
            sites.iter().filter(|s| !known.contains(&steps::sign_ins(std::slice::from_ref(s))[0])).cloned().collect()
        });
        sites.extend(sign_in.iter().cloned());
        steps::whole_sites(sites);
        if sites.len() > custom_routines::MAX_SITES {
            return Err(Wrong::new("routine.sites", "Name up to 8 sites, with the ones to sign in to.", SITES));
        }
        self.sign_in = Some(steps::sign_ins(&sign_in));
        Ok(())
    }
    fn signs_in(&self) -> &[String] {
        self.sign_in.as_deref().unwrap_or_default()
    }

    /// Whether the routine reads in the person's Chrome, so the agent's browser has no part in it.
    fn in_my_chrome(&self) -> bool {
        self.routine.as_ref().is_some_and(|r| r.browser == Some(Browser::MyChrome) && !r.sites().is_empty())
    }

    /// A routine with the name of a saved one of the same agent is that one, so nothing is made
    /// twice. The name of another agent makes it a new routine.
    fn aim_at_saved(&mut self, db: &EvaDb, current: &str) {
        let Some(r) = self.routine.as_mut().filter(|r| r.change.is_empty()) else { return };
        let Some(old) = find_routine(db, &r.name).filter(|_| !r.name.trim().is_empty()) else { return };
        let owner = self.agent.as_ref().map_or_else(|| Some(current.to_owned()), |a| find_agent(db, &a.name).map(|d| d.id));
        if owner.as_ref() == Some(&old.agent) || self.agent.is_none() {
            r.change = old.id;
        }
    }

    /// In a chat that is about one saved routine or agent, "make it 7:30" changes that one. The
    /// answer goes back to the model once when it clearly planned a second one.
    pub(super) fn aim_here(&mut self, db: &EvaDb, dot: &str, thread: &str, read: &Read) -> Option<String> {
        if self.is_team() {
            return None;
        }
        let (agent, routine) = steps::attached(db, dot, thread)?;
        let mut mine = custom_routines::list_records(db).ok()?;
        mine.retain(|r| if routine.is_empty() { r.agent == agent } else { r.id == routine });
        if let Some(a) = self.agent.as_mut().filter(|a| a.name.trim().is_empty()) {
            a.name = agent_name(db, &agent);
        }
        let r = self.routine.as_mut().filter(|r| r.change.is_empty() && find_routine(db, &r.name).is_none())?;
        let [rec] = &mine[..] else { return None };
        if same(&r.name, &rec.name) || r.name.is_empty() || r.request.is_empty() || r.schedule.is_empty() {
            r.change = rec.id.clone();
            return None;
        }
        let first = read.lock().ok()?.insert(format!("second:{}", rec.id));
        first.then(|| {
            format!(
                "Nothing is prepared yet. This chat is about the saved routine \"{0}\". To change it, call set_up again with routine.change set to \"{0}\" and only the fields that change. Only when the person asked for another routine next to it, send the same call again.",
                rec.name
            )
        })
    }

    /// Check a plan and fill in what it implies.
    pub(super) fn normalize(mut self, db: &EvaDb, current: &str) -> Result<Self, Wrong> {
        if self.is_team() {
            return self.normalize_team(db, current);
        }
        if self.agent.is_none() && self.routine.is_none() {
            return Err(Wrong::new("", "Give an agent, a routine, or both.", setup_args::EXAMPLE));
        }
        self.meets_saved(db)?;
        let apps = self.routine.as_ref().and_then(|r| r.apps.as_ref());
        if apps.is_some_and(|l| l.len() > custom_routines::MAX_SITES || l.iter().any(|s| s.len() > 200)) {
            return Err(Wrong::new("routine.apps", "Name up to 8 apps.", r#""apps":["Google Calendar"]"#));
        }
        self.aim_at_saved(db, current);
        if self.routine.iter().filter_map(|r| r.apps.as_ref()).flatten().any(|app| eva_plugins::my_chrome::is_named(app)) {
            return Err(eva_plugins::my_chrome::NOT_AN_ACCOUNT.into());
        }
        let mut saved = Vec::new();
        if let Some(r) = &mut self.routine {
            if !r.change.is_empty() {
                let old = find_routine(db, &r.change).ok_or_else(|| {
                    Wrong::new("routine.change", format!("There is no routine named '{}'. Call show_setup.", r.change), "")
                })?;
                r.keep_from(&old)?;
                saved = old.sites;
            }
            if r.schedule.is_empty() {
                return Err(Wrong::new("routine.schedule", "Give the routine a schedule.", r#""schedule":"weekdays","time":"07:30""#));
            }
            // Small models often fill every field. Keep the ones that apply.
            if !matches!(r.schedule.as_str(), "weekly" | "monthly" | "once" | "after_routine" | "page_changes" | "new_files") {
                r.on.clear();
            }
            // What a change leaves as it was needs no second look.
            if !kept_start(db, r) {
                r.find_start(db)?;
            }
            if r.model.as_deref() == Some("default") {
                r.model = (!r.change.is_empty()).then(String::new);
            }
            match r.schedule.as_str() {
                "daily" | "weekdays" | "weekly" | "monthly" | "once" => {
                    r.hours = None;
                    r.when.clear();
                    if r.time.is_empty() {
                        r.time = "08:00".into();
                    }
                    // "A weekly note": the card shows the day, and one word in the chat moves it.
                    if r.on.is_empty() {
                        r.on = match r.schedule.as_str() {
                            "weekly" => "mon".into(),
                            "monthly" => "1".into(),
                            _ => String::new(),
                        };
                    }
                }
                "every_hours" => {
                    r.time.clear();
                    r.when.clear();
                }
                "after_run" => {
                    r.time.clear();
                    r.hours = None;
                }
                "page_changes" => {
                    r.time.clear();
                    r.when.clear();
                }
                _ => {
                    r.time.clear();
                    r.hours = None;
                    r.when.clear();
                }
            }
        }
        self.one_list(&saved)?;
        let in_my_chrome = self.in_my_chrome();
        let browsing = !in_my_chrome
            && (!self.signs_in().is_empty() || self.routine.as_ref().is_some_and(|r| !r.sites().is_empty()));
        if self.agent.is_none() && browsing {
            // Reading sites needs a screen. Turn it on for the agent in use.
            let owner = self
                .routine
                .as_ref()
                .and_then(|r| find_routine(db, &r.change))
                .map_or(current.to_owned(), |old| old.agent);
            let dot = find_agent(db, &owner).ok_or("Choose an active agent.")?;
            self.agent = Some(AgentPlan {
                name: dot.name,
                ..Default::default()
            });
        }
        if let Some(a) = &mut self.agent {
            a.name = a.name.trim().to_owned();
            if a.name.is_empty() {
                return Err(Wrong::new("agent.name", "Give the agent a short name.", r#""agent":{"name":"Brief writer"}"#));
            }
            if a.screen == Screen::Desktop && !cfg!(target_os = "linux") {
                a.screen = Screen::Browser;
            }
            if browsing && a.screen == Screen::Off {
                a.screen = Screen::Browser;
            }
            let known = find_agent(db, &a.name);
            if known.is_none() {
                // A new agent answers in its chat with the model of its routine.
                let own = Some(std::mem::take(&mut a.model)).filter(|m| !m.is_empty() && m != "default");
                a.model = own.or_else(|| self.routine.as_ref()?.model.clone()).unwrap_or_default();
            }
            if let Some(dot) = known {
                // Leave only what really changes, so the card can show exactly that.
                for (new, old) in [(&mut a.role, &dot.role), (&mut a.instructions, &dot.instructions)] {
                    if new.trim() == old.trim() {
                        new.clear();
                    }
                }
                if in_my_chrome {
                    // The plan turned it on for the sites, before the person chose their Chrome.
                    a.screen = Screen::Off;
                }
            }
            let keep = !in_my_chrome && self.sign_in.as_ref().is_some_and(|sites| !sites.is_empty());
            validate(db, &a.edit(db, keep, false)?)?;
        }
        if let Some(r) = &mut self.routine {
            // The agent may not exist yet, so check the rest with this one.
            let mut probe = r.input(current, Vec::new());
            (probe.sites, probe.browser) = (None, None);
            let mut checked = custom_routines::validate_input(db, &probe, None).map_err(|e| r.wrong(e))?;
            let old = find_routine(db, &r.change).filter(|_| !r.change.is_empty());
            if old.as_ref().is_none_or(|old| old.prompt.trim() != r.request.trim()) {
                if let Some(rule) = spoken::hidden_rule(&r.request, &checked.schedule) {
                    return Err(hidden(&rule));
                }
            }
            if r.schedule == "once" && (r.change.is_empty() || !r.paused()) {
                days::still_ahead(&checked.schedule, &custom_routines::SystemLocalClock).map_err(|_| r.passed())?;
            }
            days::settle(&mut checked.schedule, old.as_ref().map(|old| &old.schedule), &custom_routines::SystemLocalClock);
            if !kept_start(db, r) && r.schedule == "after_routine" && !r.on.starts_with(team::MEMBER) {
                let own = Some(r.change.as_str()).filter(|id| !id.is_empty());
                custom_routines::chain::check(db, own, &r.on).map_err(|text| Wrong::new("routine.after", text, ""))?;
            }
            r.time = checked.schedule.time.unwrap_or_default();
            r.on = checked.schedule.on.unwrap_or_default();
            r.hours = checked.schedule.hours;
        }
        Ok(self)
    }

    /// Whether the routine has nothing to work with but the web.
    fn needs_web(&self) -> bool {
        self.routine.as_ref().is_some_and(|r| r.sites().is_empty() && r.apps().is_empty() && r.schedule != "new_files")
    }

    /// The saved agent this plan edits, if there is one.
    pub(super) fn known_agent(&self, db: &EvaDb) -> Option<crate::db::DotProfile> {
        find_agent(db, &self.agent.as_ref()?.name)
    }

    /// Whether the card changes something saved instead of adding something.
    pub(super) fn changes_saved(&self, db: &EvaDb) -> bool {
        if self.is_team() {
            return self.team.iter().all(|m| m.changes_saved(db));
        }
        match &self.routine {
            Some(r) => !r.change.is_empty(),
            None => self.known_agent(db).is_some(),
        }
    }

    /// The saved text and settings that this plan replaces, exactly as they are now. The card
    /// shows them, and `apply` refuses when they are no longer what the card showed.
    pub(super) fn replaces(&self, db: &EvaDb, loader: &Loader) -> Map<String, Value> {
        let mut out = Map::new();
        for (at, member) in self.team.iter().enumerate() {
            let was = member.replaces(db, loader);
            if !was.is_empty() {
                out.insert(at.to_string(), Value::Object(was));
            }
        }
        if let (Some(new), Some(dot)) = (&self.agent, self.known_agent(db)) {
            for (key, new, old) in [
                ("role", &new.role, dot.role),
                ("instructions", &new.instructions, dot.instructions),
            ] {
                if !new.trim().is_empty() && new.trim() != old.trim() {
                    out.insert(key.into(), json!(old));
                }
            }
            let saved = load(db, &dot.id).ok().flatten().map(|p| p.options.model.selector()).unwrap_or_default();
            if !new.model.is_empty() && new.model.trim_start_matches("default") != saved {
                out.insert("agent_model".into(), json!(saved));
            }
        }
        let routine = self.routine.as_ref().filter(|r| !r.change.is_empty());
        if let Some((new, old)) = routine.and_then(|r| Some((r, find_routine(db, &r.change)?))) {
            if self.known_agent(db).is_none_or(|dot| dot.id != old.agent) && self.agent.is_some() {
                out.insert("agent".into(), json!(agent_name(db, &old.agent)));
            }
            let saved = RoutinePlan::of(&old);
            let timing = |r: &RoutinePlan| {
                let mut timing = json!({"schedule":r.schedule,"time":r.time,"hours":r.hours,"when":r.when,"on":r.on,"paused":r.paused()});
                if let Some(place) = r.place(db) {
                    timing["place"] = json!(place);
                }
                if let Some(words) = r.clock_schedule().and_then(|s| days::words(&s)) {
                    timing["words"] = json!(words);
                }
                timing
            };
            if new.name.trim() != saved.name.trim() {
                out.insert("name".into(), json!(saved.name));
            }
            if new.request.trim() != saved.request.trim() {
                out.insert("request".into(), json!(saved.request));
            }
            if new.browser.is_some_and(|browser| browser != old.browser) {
                out.insert("browser".into(), json!(old.browser));
            }
            if new.model.as_ref().is_some_and(|model| *model != old.model) {
                out.insert("model".into(), json!(old.model));
            }
            if timing(new) != timing(&saved) {
                out.insert("timing".into(), timing(&saved));
            }
            let (kept, _) = accounts(loader, new.apps());
            let (had, _) = accounts(loader, saved.apps());
            let gone = (saved.sites().iter().filter(|s| !new.sites().contains(s)).cloned())
                .chain(had.into_iter().filter(|a| !kept.contains(a)).map(|(_, name)| name));
            let gone: Vec<String> = gone.collect();
            if !gone.is_empty() {
                out.insert("reads".into(), json!(gone));
            }
        }
        out
    }

    /// Saved text this plan would replace although the model has not read it in this turn. It
    /// goes back to the model once, so a small request does not drop the rules already there.
    pub(super) fn unread(&self, db: &EvaDb, read: &Read) -> Option<String> {
        if self.is_team() {
            let all: Vec<String> = self.team.iter().filter_map(|m| m.unread(db, read)).collect();
            return (!all.is_empty()).then(|| all.join("\n\n"));
        }
        let was = self.replaces(db, &None);
        let text = |key: &str| was.get(key).and_then(Value::as_str).filter(|t| !t.trim().is_empty());
        let agent = self.known_agent(db).zip(text("instructions"));
        let agent = agent.map(|(dot, old)| (dot.id, format!("the instructions of {}", dot.name), old));
        let routine = self.routine.as_ref().zip(text("request"));
        let routine = routine.map(|(r, old)| (r.change.clone(), format!("the request of {}", r.name), old));
        let mut read = read.lock().ok()?;
        let new: Vec<String> = [agent, routine]
            .into_iter()
            .flatten()
            .filter(|(id, ..)| read.insert(id.clone()))
            .map(|(_, what, old)| format!("This would replace {what}. They are now:\n{old}"))
            .collect();
        (!new.is_empty()).then(|| {
            format!(
                "Nothing is prepared yet. Keep every rule the person did not ask to change, add what they asked for, and call set_up again with the full text.\n\n{}",
                new.join("\n\n")
            )
        })
    }

    pub(super) fn valid(&self, plain: impl Fn(&str, usize, bool) -> bool + Copy) -> bool {
        if self.is_team() {
            return self.team.len() <= team::MOST
                && self.agent.is_none()
                && self.routine.is_none()
                && self.team.iter().all(|m| !m.is_team() && m.valid(plain));
        }
        let agent = self.agent.as_ref().is_none_or(|a| {
            plain(&a.name, 100, false)
                && plain(&a.role, 260, false)
                && plain(&a.model, 200, false)
                && plain(&a.instructions, 16000, true)
        });
        let routine = self.routine.as_ref().is_none_or(|r| {
            [&r.change, &r.name, &r.schedule, &r.time, &r.when]
                .iter()
                .all(|v| plain(v, 160, false))
                && plain(&r.on, 1_000, false)
                && plain(r.model.as_deref().unwrap_or_default(), 200, false)
                && plain(&r.request, custom_routines::MAX_PROMPT_CHARS * 4, true)
                && r.sites().iter().chain(r.apps()).all(|v| plain(v, 253, false))
        });
        (self.agent.is_some() || self.routine.is_some())
            && agent
            && routine
            && self.signs_in().iter().all(|v| plain(v, 200, false))
    }

    /// What the card shows beyond the plan itself.
    #[cfg(test)]
    pub(super) fn preview(&self, db: &EvaDb, current: &str, loader: &Loader) -> Value {
        self.preview_with_cfg(None, db, current, loader)
    }

    pub(super) fn preview_with_cfg(
        &self,
        cfg: Option<&EvaConfig>,
        db: &EvaDb,
        current: &str,
        loader: &Loader,
    ) -> Value {
        if self.is_team() {
            return self.preview_team_with_cfg(cfg, db, current, loader);
        }
        let known = self.known_agent(db);
        let changed = self.routine.as_ref().and_then(|r| find_routine(db, &r.change));
        let owner_id = known
            .as_ref()
            .map(|d| d.id.as_str())
            .or_else(|| changed.as_ref().map(|old| old.agent.as_str()))
            .unwrap_or(current);
        let owner = known
            .as_ref()
            .map(|d| d.name.clone())
            .or_else(|| self.agent.as_ref().map(|a| a.name.clone()))
            .unwrap_or_else(|| agent_name(db, owner_id));
        let (apps, missing) = self
            .routine
            .as_ref()
            .map(|r| accounts(loader, r.apps()))
            .unwrap_or_default();
        let chrome = loader.as_ref().is_some_and(|l| l.has_chrome());
        let browser = self.routine.as_ref().filter(|r| !r.sites().is_empty()).map(|r| match r.browser {
            Some(browser) if browser != Browser::MyChrome || chrome => browser,
            // Nobody named one. This card is only shown on the computer that runs Eva.
            None if chrome => Browser::MyChrome,
            _ => Browser::Own,
        });
        let new_agent = self.agent.is_some() && known.is_none();
        let no_internet = new_agent && only_reads(db) && !self.needs_web();
        let keeps_signins = cfg!(target_os = "macos") && !self.signs_in().is_empty();
        let app_ids: Vec<String> = apps.iter().map(|(id, _)| id.clone()).collect();
        let capabilities = self.routine.as_ref().map(|r| {
            let schedule_kind = ScheduleKind::parse(&r.schedule).unwrap_or(ScheduleKind::Manual);
            let schedule_on = (!r.on.trim().is_empty()).then_some(r.on.as_str());
            custom_routines::describe_capabilities(
                cfg,
                db,
                &custom_routines::RoutineScope {
                    agent: if new_agent { "" } else { owner_id },
                    prompt: &r.request,
                    schedule_kind,
                    schedule_on,
                    plugins: &app_ids,
                    sites: r.sites(),
                    browser: browser.unwrap_or_default(),
                    new_agent_internet: new_agent.then_some(!no_internet),
                    new_agent_keeps_signins: new_agent.then_some(keeps_signins),
                },
                loader.as_deref(),
            )
        });
        json!({
            "browser": browser,
            "has_chrome": chrome,
            "agent": owner,
            "new_agent": new_agent,
            "no_internet": no_internet,
            "apps": apps.into_iter().map(|(_, name)| name).collect::<Vec<_>>(),
            "connect": missing,
            "keeps_signins": keeps_signins,
            "changes": self.changes_saved(db),
            "was": self.replaces(db, loader),
            // The routine before it, or the folder it watches, in words.
            "place": self.routine.as_ref().and_then(|r| r.place(db)),
            // The press on the card also lets Eva look into this folder.
            "new_folder": self.routine.as_ref().and_then(|r| r.new_folder(db)),
            // When it runs, in the words that Eva uses everywhere, and the next three times.
            "words": self.routine.as_ref().and_then(|r| days::words(&r.clock_schedule()?)),
            "next": self.routine.as_ref().map(|r| r.next_times(db)).unwrap_or_default(),
            "capabilities": capabilities,
        })
    }

    /// The same for the model, so its reply and the card say one thing.
    pub(super) fn timing(&self, db: &EvaDb) -> String {
        let all = if self.is_team() { &self.team[..] } else { std::slice::from_ref(self) };
        let lines = all.iter().filter_map(|m| {
            let r = m.routine.as_ref()?;
            let words = days::words(&r.clock_schedule()?)?;
            let next: Vec<String> = r.next_times(db).iter().filter_map(|at| chrono::DateTime::parse_from_rfc3339(at).ok()).map(|at| at.format("%a %Y-%m-%d %H:%M").to_string()).collect();
            let next = if next.is_empty() { "It is paused".into() } else { format!("Next: {}", next.join(", ")) };
            Some(format!(" {}: {words}. {next}.", r.name))
        });
        let lines: String = lines.collect();
        if lines.is_empty() { lines } else { format!(" The card says when it runs, so say the same:{lines}") }
    }

    pub(super) fn apply(
        &self,
        db: &EvaDb,
        current: &str,
        loader: &Loader,
        limit: usize,
        clock: &dyn RoutineClock,
    ) -> Result<Value, String> {
        if self.is_team() {
            return self.apply_team(db, current, loader, limit, clock);
        }
        let plan = self.clone().normalize(db, current)?;
        let aim = |setup: &Self| setup.routine.as_ref().map(|r| (r.change.is_empty(), r.name.clone()));
        if let (Some((true, name)), Some((false, _))) = (aim(self), aim(&plan)) {
            return Err(format!("You already have a routine named {name}. Ask Eva in this chat to change it."));
        }
        let changing = plan
            .routine
            .as_ref()
            .and_then(|r| find_routine(db, &r.change));
        if plan.routine.is_some()
            && changing.is_none()
            && custom_routines::count_records(db)? >= limit
        {
            return Err(format!(
                "You already have {limit} routines, which is the limit."
            ));
        }
        let (apps, missing) = plan
            .routine
            .as_ref()
            .map(|r| accounts(loader, r.apps()))
            .unwrap_or_default();
        // The person pressed the button on the card, and the card named the browser and the sites.
        let input = |r: &RoutinePlan, agent: &str| RoutineInput {
            chosen_here: true,
            ..r.input(agent, apps.iter().map(|(id, _)| id.clone()).collect())
        };
        // Find what stops the routine before a saved agent changes. Its screen may only turn on now.
        if let Some((r, dot)) = plan.routine.as_ref().zip(plan.known_agent(db)) {
            let probe = RoutineInput { sites: None, browser: None, ..input(r, &dot.id) };
            custom_routines::validate_input(db, &probe, loader.as_deref()).map_err(|e| e.message)?;
        }
        let folder = plan.routine.as_ref().and_then(|r| r.new_folder(db));
        let folder = folder.map(|folder| add_folder(db, &folder)).transpose()?;
        let in_my_chrome = plan.in_my_chrome();
        let mut created = None;
        let agent = match &plan.agent {
            Some(a) => {
                let new = find_agent(db, &a.name).is_none();
                let id = super::apply(db, a.edit(db, !in_my_chrome && !plan.signs_in().is_empty(), plan.needs_web())?)?;
                db.screens.invalidate(&id);
                if new {
                    created = Some(id.clone());
                }
                id
            }
            None => changing
                .as_ref()
                .map_or(current.to_owned(), |old| old.agent.clone()),
        };
        // Before the routine exists, so its schedule never runs ahead of the sign-in.
        let own_sign_ins = if in_my_chrome { &[] } else { plan.signs_in() };
        let asked = steps::need(db, &agent, "", "sign_in", own_sign_ins)?;
        let saved = plan
            .routine
            .as_ref()
            .map(|r| {
                let mut ready = custom_routines::validate_input(db, &input(r, &agent), loader.as_deref())
                    .map_err(|e| e.message)?;
                if changing.as_ref().is_none_or(|old| old.schedule != ready.schedule) {
                    can_start(db, changing.as_ref().map(|old| old.id.as_str()), &mut ready.schedule, clock)?;
                }
                match &changing {
                    Some(old) => custom_routines::update_routine(db, old, ready, clock),
                    None => custom_routines::create_routine(db, ready, clock),
                }
            })
            .transpose();
        let routine = match saved {
            Ok(view) => view,
            Err(e) => {
                // Leave nothing half made.
                steps::take_back(db, &agent, &asked);
                if let Some(project) = &folder {
                    let _ = crate::projects::remove_project(db, project);
                }
                if let Some(id) = &created {
                    remove_new(db, id)?;
                }
                return Err(e);
            }
        };
        if let Some(r) = &routine {
            steps::need(db, &agent, &r.id, "connect", &missing)?;
            if in_my_chrome {
                steps::need(db, &agent, &r.id, "chrome_site", plan.signs_in())?;
            }
        }
        let routine = routine.map(|r| custom_routines::settled(db, loader.as_deref(), r, clock));
        plan.result(db, &agent, created.is_some(), routine.map(|r| (r, changing.is_some())), missing)
    }

    /// What the finished card shows.
    fn result(
        &self,
        db: &EvaDb,
        agent: &str,
        new: bool,
        routine: Option<(CustomRoutineView, bool)>,
        connect: Vec<String>,
    ) -> Result<Value, String> {
        let dot = db.get_dot(agent)?.ok_or(STALE)?;
        let revision = load(db, agent)?.map_or(0, |p| p.revision);
        Ok(json!({
            "agent": {"id": dot.id, "name": dot.name, "new": new,
                "screen": self.agent.as_ref().map(|a| a.screen), "revision": revision},
            "routine": routine.map(|(r, changed)| json!({"id": r.id, "name": r.name,
                "next_run_at": r.next_run_at, "enabled": r.enabled, "changed": changed})),
            "sign_in": self.signs_in(),
            "browser": self.routine.as_ref().and_then(|r| r.browser),
            "connect": connect,
        }))
    }

    /// The result of a setup that Eva finished creating but could not record, because it stopped.
    /// The routine is made last. Everything else can be pressed again without a second copy.
    pub(super) fn created_since(&self, db: &EvaDb, since: i64, loader: &Loader) -> Option<Value> {
        if self.is_team() {
            return self.team_since(db, since, loader);
        }
        let plan = self.routine.as_ref().filter(|r| r.change.is_empty())?;
        let made = custom_routines::list_records(db).ok()?.into_iter().find(|r| {
            r.name == plan.name.trim()
                && r.prompt == plan.request.trim()
                && chrono::DateTime::parse_from_rfc3339(&r.created_at).is_ok_and(|at| at.timestamp() >= since)
        })?;
        let view = custom_routines::build_view(db, &made, &custom_routines::SystemLocalClock);
        let (_, missing) = accounts(loader, plan.apps());
        self.result(db, &made.agent, false, Some((view, false)), missing).ok()
    }
}

/// A rule about when that stands in the request. The card would show one time and the routine
/// would keep another.
fn hidden(rule: &str) -> Wrong {
    let text = format!("The request says when it runs: '{rule}'. Eva starts a routine by its schedule alone, so say it in schedule, on and time and leave it out of the request. When no schedule keeps it, prepare nothing. Say that Eva cannot do it and offer the closest schedule. When these words are about what it reads, say them in another way.");
    Wrong::new("routine.request", text, r#""on":"first mon","schedule":"monthly","time":"09:00""#)
}

/// What starts a saved routine, in the words that `set_up` takes.
pub(super) fn starts(db: &EvaDb, saved: &CustomRoutineRecord) -> Value {
    let r = RoutinePlan::of(saved);
    match r.schedule.as_str() {
        "after_routine" => json!({"schedule":"after_routine","starts_after":r.place(db)}),
        "page_changes" => json!({"schedule":"page_changes","watch_page":r.on,"hours":r.hours}),
        "new_files" => json!({"schedule":"new_files","watch_folder":r.place(db)}),
        "after_run" => json!({"schedule":"after_work_run","when":r.when}),
        "every_hours" => json!({"schedule":"every_hours","hours":r.hours}),
        "weekly" | "monthly" | "once" => json!({"schedule":r.schedule,"on":r.on,"time":r.time}),
        "manual" => json!({"schedule":"manual"}),
        kind => json!({"schedule":kind,"time":r.time}),
    }
}

/// Add the folder that the card named to the projects. Returns the new project.
fn add_folder(db: &EvaDb, folder: &str) -> Result<String, String> {
    use crate::projects::{self, AddOutcome};
    let place = watch::can_be_project(db, folder)?;
    let (AddOutcome::Added(project) | AddOutcome::AlreadyAdded(project)) = projects::add_project(db, &place, None)?;
    if !project.shown {
        return Err(format!("The project {} is switched off. Switch it on in Work first.", project.name));
    }
    db.append_audit("local-owner", "project_add", &format!("project={} folder={}", project.id, project.folder));
    Ok(project.id)
}

/// Remove an agent created a moment ago whose routine could not be saved.
fn remove_new(db: &EvaDb, id: &str) -> Result<(), String> {
    let mut c = db.open_conn()?;
    let t = c.transaction().map_err(|_| STORE)?;
    for sql in [
        "DELETE FROM agent_settings WHERE dot_id=?1 AND revision=1 AND custom=1",
        "DELETE FROM dots WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM agent_settings WHERE dot_id=?1)",
    ] {
        t.execute(sql, [id]).map_err(|_| STORE)?;
    }
    t.commit().map_err(|_| STORE.to_owned())
}

/// A computer set to Safe only takes read-only agents.
fn only_reads(db: &EvaDb) -> bool {
    let level = eva_worklevel::current_level(&db.data_dir());
    eva_worklevel::check_ceiling(level, eva_worklevel::needs_for_capability("orchestrator"), "This agent").is_err()
}

impl AgentPlan {
    /// `web` says that its work needs the web. A new agent that may only read gets it only then.
    fn edit(&self, db: &EvaDb, sign_in: bool, web: bool) -> Result<Edit, String> {
        let old = find_agent(db, &self.name);
        let prefs = match &old {
            Some(dot) => load(db, &dot.id)?,
            None => None,
        };
        let mut options = prefs
            .as_ref()
            .map(|p| p.options.clone())
            .unwrap_or_else(|| old.as_ref().map_or_else(Options::default, |d| Options::unsaved(&d.id, &d.name)));
        if self.screen != Screen::Off && options.screen == Screen::Off {
            options.screen = self.screen;
        }
        options.keep_signins |= sign_in;
        let read_only = old.as_ref().map_or_else(|| only_reads(db), |d| d.capability == "read_only");
        if old.is_none() {
            options.internet = !read_only || web;
        }
        if self.model == "default" {
            options.model = Model::default();
        } else if !self.model.is_empty() {
            let at = self.model.rfind(':').filter(|at| *at > "lane:".len()).unwrap_or(self.model.len());
            options.model = Model {
                engine: "harness".into(),
                model: self.model[..at].into(),
                effort: self.model[at..].trim_start_matches(':').into(),
                ..Default::default()
            };
        }
        let keep = |new: &str, old: Option<&String>| {
            if new.trim().is_empty() {
                old.cloned().unwrap_or_default()
            } else {
                new.trim().to_owned()
            }
        };
        Ok(Edit {
            id: old.as_ref().map(|d| d.id.clone()).unwrap_or_default(),
            revision: prefs.as_ref().map_or(0, |p| p.revision),
            name: old.as_ref().map_or(self.name.clone(), |d| d.name.clone()),
            role: keep(&self.role, old.as_ref().map(|d| &d.role)),
            instructions: keep(&self.instructions, old.as_ref().map(|d| &d.instructions)),
            archived: false,
            options,
            confirm_full: false,
            read_only,
            memory: None,
        })
    }
}

impl RoutinePlan {
    fn sites(&self) -> &[String] {
        self.sites.as_deref().unwrap_or_default()
    }
    fn apps(&self) -> &[String] {
        self.apps.as_deref().unwrap_or_default()
    }
    fn paused(&self) -> bool {
        self.paused.unwrap_or(false)
    }
    /// A saved routine in the words of a plan.
    fn of(saved: &CustomRoutineRecord) -> Self {
        let schedule = &saved.schedule;
        Self {
            change: saved.id.clone(),
            name: saved.name.clone(),
            request: saved.prompt.clone(),
            schedule: schedule.kind.as_str().into(),
            time: schedule.time.clone().unwrap_or_default(),
            hours: schedule.hours,
            when: schedule.when.map_or("", |w| w.as_str()).into(),
            on: schedule.on.clone().unwrap_or_default(),
            sites: Some(saved.sites.clone()),
            browser: Some(saved.browser).filter(|b| *b != Browser::Ended),
            apps: Some(saved.plugins.clone()),
            paused: Some(!saved.enabled),
            model: None,
        }
    }
    /// The schedule, when it follows the clock.
    fn clock_schedule(&self) -> Option<RoutineSchedule> {
        let text = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        let schedule = RoutineSchedule {
            kind: ScheduleKind::parse(&self.schedule)?,
            time: text(&self.time),
            hours: self.hours,
            when: None,
            on: text(&self.on),
        };
        days::words(&schedule).is_some().then_some(schedule)
    }
    /// The next three times. A paused routine has none.
    fn next_times(&self, db: &EvaDb) -> Vec<String> {
        let Some(schedule) = self.clock_schedule().filter(|_| !self.paused()) else { return Vec::new() };
        let old = find_routine(db, &self.change).filter(|old| !self.change.is_empty() && old.schedule == schedule);
        let last = old.and_then(|old| custom_routines::last_start(db, &old));
        days::upcoming(&schedule, last, &custom_routines::SystemLocalClock)
    }
    /// The words for what starts it, when that is not a time.
    fn place(&self, db: &EvaDb) -> Option<String> {
        match self.schedule.as_str() {
            "after_routine" => custom_routines::get_record(db, &self.on).ok().flatten().map(|r| r.name),
            "new_files" => Some(watch::place(&self.on)),
            _ => None,
        }
    }
    /// The folder to watch when it is no project yet.
    fn new_folder(&self, db: &EvaDb) -> Option<String> {
        (self.schedule == "new_files" && watch::folder(db, &self.on).is_err()).then(|| self.on.clone())
    }
    /// Turn the words for another routine or a folder into what is saved.
    fn find_start(&mut self, db: &EvaDb) -> Result<(), Wrong> {
        match self.schedule.as_str() {
            "after_routine" if !self.on.starts_with(team::MEMBER) => {
                if self.on.is_empty() {
                    return Err(Wrong::new("routine.after", "Say which routine comes before this one.", setup_args::AFTER));
                }
                self.on = named_routine(db, &self.on).ok_or_else(|| {
                    let saved = custom_routines::list_records(db).unwrap_or_default();
                    let names: Vec<String> = saved.into_iter().map(|r| r.name).take(20).collect();
                    let known = if names.is_empty() { "There are none yet".into() } else { format!("There are: {}", names.join(", ")) };
                    let text = format!("There is no routine named '{}'. {known}. When both are new, send them in one call as a team.", self.on);
                    Wrong::new("routine.after", text, setup_args::TEAM)
                })?;
            }
            "new_files" => {
                if let Some(folder) = crate::projects::named_folder(db, &self.on) {
                    self.on = folder;
                }
                let folder = watch::folder(db, &self.on).or_else(|_| watch::can_be_project(db, &self.on));
                let folder = folder.map_err(|why| {
                    Wrong::new("routine.watch_folder", format!("Eva cannot watch '{}': {why}", self.on), r#""schedule":"new_files","watch_folder":"~/inbox""#)
                })?;
                self.on = folder.to_string_lossy().into_owned();
            }
            _ => {}
        }
        Ok(())
    }
    /// Fill in what a change leaves out, one setting at a time.
    fn keep_from(&mut self, old: &CustomRoutineRecord) -> Result<(), Wrong> {
        let saved = Self::of(old);
        if self.schedule.is_empty() {
            let kind = saved.schedule.as_str();
            let fits = (self.time.is_empty() || !saved.time.is_empty())
                && (self.hours.is_none() || matches!(kind, "every_hours" | "page_changes"))
                && (self.when.is_empty() || kind == "after_run")
                && (self.on.is_empty() || matches!(kind, "weekly" | "monthly" | "once" | "after_routine" | "page_changes" | "new_files"));
            if !fits {
                let text = format!("The schedule of '{}' is {kind}. Give the new schedule as well, for example daily with a time.", old.name);
                return Err(Wrong::new("routine.schedule", text, r#""schedule":"daily","time":"07:30""#));
            }
            self.schedule = saved.schedule.clone();
        }
        let keep = |new: &mut String, old: String| {
            if new.is_empty() {
                *new = old;
            }
        };
        if self.schedule == saved.schedule {
            keep(&mut self.when, saved.when);
            keep(&mut self.on, saved.on);
            self.hours = self.hours.or(saved.hours);
        }
        keep(&mut self.time, saved.time);
        keep(&mut self.name, saved.name);
        keep(&mut self.request, saved.request);
        self.change = saved.change;
        self.sites = self.sites.take().or(saved.sites);
        self.browser = self.browser.or(saved.browser);
        self.apps = self.apps.take().or(saved.apps);
        self.paused = self.paused.or(saved.paused);
        Ok(())
    }
    /// A refusal of the Routines page under the name that the field has here.
    fn wrong(&self, e: custom_routines::ValidationError) -> Wrong {
        let clock = |on: &str| !on.is_empty() || !matches!(self.schedule.as_str(), "weekly" | "monthly" | "once");
        let (field, example) = match e.field {
            "name" => ("routine.name", r#""name":"Morning brief""#),
            "prompt" => ("routine.request", r#""request":"Read my mail and list what needs an answer.""#),
            "plugins" => ("routine.apps", r#""apps":["Google Calendar"]"#),
            "sites" => ("routine.sites", SITES),
            "browser" => ("routine.browser", r#""browser":"own""#),
            "schedule.when" => ("routine.when", r#""schedule":"after_work_run","when":"failed""#),
            "schedule" if self.schedule == "page_changes" => {
                ("routine.watch_page", r#""hours":3,"schedule":"page_changes","watch_page":"https://example.com/tenders""#)
            }
            "schedule" if self.schedule == "every_hours" => ("routine.hours", r#""hours":4,"schedule":"every_hours""#),
            "schedule" if self.schedule == "weekly" && days::weekly(&self.on).is_none() => {
                ("routine.on", r#""on":"mon,thu","schedule":"weekly","time":"07:30""#)
            }
            "schedule" if self.schedule == "monthly" && days::monthly(&self.on).is_none() => {
                ("routine.on", r#""on":"first mon","schedule":"monthly","time":"09:00""#)
            }
            "schedule" if self.schedule == "once" && days::date(&self.on).is_none() => {
                ("routine.on", r#""on":"2026-12-24","schedule":"once","time":"15:00""#)
            }
            "schedule" if clock(&self.on) => ("routine.time", r#""time":"07:30""#),
            _ => ("routine.schedule", r#""schedule":"weekdays","time":"07:30""#),
        };
        Wrong::new(field, e.message, example)
    }
    fn passed(&self) -> Wrong {
        let now = custom_routines::SystemLocalClock.now_local().format("%Y-%m-%d %H:%M");
        let text = format!("{} at {} has passed. It is {now} now. Choose a date and time that has not passed yet.", self.on, self.time);
        Wrong { example: "To try a saved routine right now, call setup_action with op run instead.", ..Wrong::new("routine.on", text, "") }
    }
    fn input(&self, agent: &str, plugins: Vec<String>) -> RoutineInput {
        let text = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        RoutineInput {
            name: self.name.clone(),
            prompt: self.request.clone(),
            agent: Some(agent.to_owned()),
            schedule: Some(RawScheduleInput {
                kind: self.schedule.clone(),
                time: text(&self.time),
                hours: self.hours,
                when: text(&self.when),
                on: text(&self.on),
            }),
            enabled: Some(!self.paused()),
            plugins: Some(plugins),
            sites: Some(self.sites().to_vec()),
            model: self.model.clone(),
            browser: Some(self.browser.unwrap_or_default()),
            // Only the person turns this on, in the routine itself.
            send_result: None,
            free_search: None,
            apps_only: None,
            chosen_here: false,
        }
    }
}

/// The same for a small window, where the tools below wait. The whole text comes with them.
pub(crate) const SHORT: &str = "\n\n<eva_setup>\nYou run inside Eva on this person's computer and can set Eva up for them. Most of what you can do waits behind load_tools: when a request needs a tool that is not there, load it in this turn and call it. Never say that you cannot do something before you looked there. set_up, open_folder, connect_app and find_skill only show a card, which the person checks and starts, so choose sensible defaults instead of asking for details. Never ask for a password, and never claim that you see their Chrome or that you turned something on.\n</eva_setup>";
/// Added to the system prompt whenever the tools below are available.
pub(crate) const INSTRUCTION: &str = "\n\n<eva_setup>\nYou run inside Eva on this person's computer and can set Eva up for them. When they ask for an agent, a bot, a schedule, a daily brief, a screen, or something that works with one of their accounts, call set_up in this turn with sensible defaults. Do not say you cannot, do not list menus to click, and do not ask for details you can choose yourself. set_up only prepares a card under your reply. The person starts it with one click and can edit it first.\nWhen a task cannot be done without an app, a search, a browser or a skill you do not have, call the tool that shows its card in this turn: connect_app, find_skill, or set_up for a browser of your own. Then say in one sentence what is missing. Offer nothing a task can do without.\nFor something that has no connected app, such as Slack or a web mail, name its site in routine.sites. It reads them either in the person's own Chrome, where they are signed in already, or in the agent's own browser, where they sign in once by hand. The card offers both and they choose there, so name routine.browser only when they said which one they want. Its schedule starts once the browser is ready. Never ask for a password, and never claim that you see their Chrome now or that you turned it on. A routine reads pages and connected apps with nobody watching, then shows a notification on this computer. Its whole answer can also go to their Telegram chat. Only they can turn that on, in Routines after Edit, with the tick Also send the answer to my phone chat, so name it as a step for them when they ask for it. It cannot click, type, send or buy, so put those steps in chat instead. It also cannot open project folders, files on this computer or Git history. When they ask for a schedule that needs those, say so plainly, do not prepare a routine that promises it, and offer a Work session for that project whenever they want it. A routine that only reminds them is fine.\nFor two to five agents that work together, make ONE set_up call with team, one member for each agent. A member with starts_after starts by itself when the member before it has a result, and it is given that result. When the one before it finds nothing new, it does not start. So give only the first one a time. after_work_run is something else: it follows coding runs in Work and never another agent.\nTo act only when something changed, use schedule page_changes with watch_page, a public https page that Eva looks at every few hours, or new_files with watch_folder. Eva looks itself, without a model, and starts the routine with what is new. The files of new_files are the only ones a routine ever gets.\nTo test a saved routine now, open its sign-in, see what is missing, pause, resume or delete it, call setup_action right away. Never change a schedule for a test.\nUse schedule once for a reminder or a single run, weekly for chosen days or every few weeks, and monthly for days of a month. Every three hours between 9 and 18 is daily with several times. The schedule alone decides when a routine runs, so never write a rule about its day or time into request. When no schedule keeps what they ask, such as every 90 minutes or not on holidays, prepare nothing. Say that Eva cannot do that and offer the closest schedule. Call show_setup first when they want to change, pause or list something that exists, or when you need the current time, as in \"in two hours\". When you change an agent's instructions or a routine's request, write the full new text and keep every rule they did not ask to change. After set_up, say in two short sentences what will happen and the one thing they still have to do. The buttons for that are on the card.\n</eva_setup>";

const USAGE: &str = r#"schedule is one of daily, weekdays, weekly, monthly, once, every_hours, after_routine, page_changes, new_files, after_work_run and manual. For several agents send team, a list of members with name, request, role and schedule or starts_after. Example: {"title":"Morning brief","routine":{"name":"Morning brief","request":"Read my mail and list what needs an answer.","schedule":"weekdays","time":"07:30","sites":["mail.google.com"]}}"#;

pub(super) struct SetUp {
    pub db: EvaDb,
    pub pending: Pending,
    pub current: String,
    pub thread: String,
    pub read: Read,
    pub wrong: LastWrong,
    pub models: Models,
}
impl Tool for SetUp {
    fn name(&self) -> &str {
        "set_up"
    }
    fn description(&self) -> &str {
        "Prepare an agent, a routine, or a team of up to five agents, for the person to start with one click. Use it whenever they ask for a new agent or bot, something to happen every day or week or when a page or folder changes, agents that work one after another, a browser for an agent, or work with one of their signed-in sites. For one agent use agent and routine. For several use team, in one call. To change a saved routine, set routine.change to its name. Leave out agent to use the current one."
    }
    fn parameters_schema(&self) -> Value {
        setup_args::schema()
    }
    fn usage_hint(&self) -> Option<&str> {
        Some(USAGE)
    }
    // This only produces a draft in memory, like a structured reply.
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn summarize(&self, args: &Value) -> String {
        match args["title"].as_str().filter(|t| t.len() <= 140) {
            Some(title) => format!("Prepare: {title}"),
            None => "Prepare a setup".into(),
        }
    }
    fn run(&self, mut args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        if !self.db.direct_chat || ctx.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return ToolOutput::err("Setup is available in a chat on the computer running Eva.");
        }
        let summary = self.summarize(&args);
        let team = ["team", "agents", "members"].iter().any(|key| args.get(key).is_some());
        let form = if team { setup_args::TEAM } else { setup_args::EXAMPLE };
        if let Err(wrong) = self.models.name_in(&mut args) {
            return ToolOutput::err(self.wrong.told(wrong, form));
        }
        match self.pending.stage_setup(&self.db, &self.current, &self.thread, args, &self.read) {
            Ok(Staged::Ready { button, team, timing }) => ToolOutput::ok(
                format!("The card is ready{team}. It stands below your reply, so say \"the card below\". Nothing has changed yet. The person presses the button {button} on it.{timing}"),
                summary,
            ),
            Ok(Staged::ReadFirst(text)) => ToolOutput::ok(text, "Read what is saved before changing it"),
            Err(wrong) => ToolOutput::err(self.wrong.told(wrong, form)),
        }
    }
}

pub(super) enum Staged {
    /// The card is ready, with this button and these times.
    Ready { button: &'static str, team: String, timing: String },
    /// The model has to see this text before it can replace it.
    ReadFirst(String),
}

/// Characters of saved text in one list. Longer text comes back from `set_up` when it matters.
const LISTED_TEXT: usize = 6000;

pub(super) struct ShowSetup {
    pub db: EvaDb,
    pub read: Read,
    pub models: Models,
}
impl Tool for ShowSetup {
    fn name(&self) -> &str {
        "show_setup"
    }
    fn description(&self) -> &str {
        "List the agents, routines, models, project folders and connected apps in this Eva, with their instructions, requests, schedules, what is still missing, the last result and the current time. Use it before changing something that exists or when asked what is running."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{},"additionalProperties":false})
    }
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn summarize(&self, _: &Value) -> String {
        "Look at agents and routines".into()
    }
    fn run(&self, _: Value, _: &ToolContext<'_>) -> ToolOutput {
        let read = || -> Result<Value, String> {
            let settings = overview(&self.db)?;
            let clock = custom_routines::SystemLocalClock;
            let mut room = LISTED_TEXT;
            // All of a text or none of it, so the model never writes back a shortened one.
            let mut text = |id: &str, saved: &str| {
                if saved.len() > room {
                    return Value::Null;
                }
                room -= saved.len();
                if let Ok(mut read) = self.read.lock() {
                    read.insert(id.to_owned());
                }
                json!(saved)
            };
            let agents: Vec<Value> = self
                .db
                .list_dots()?
                .into_iter()
                .filter(|d| d.enabled)
                .take(40)
                .map(|d| {
                    let p = settings.get(&d.id);
                    json!({"name":d.name,"role":d.role,"instructions":text(&d.id, &d.instructions),
                        "screen":p.map_or(Screen::Off, |p| p.options.screen)})
                })
                .collect();
            let routines: Vec<Value> = custom_routines::list_records(&self.db)?
                .iter()
                .take(40)
                .map(|r| {
                    let v = custom_routines::build_view(&self.db, r, &clock);
                    json!({"name":v.name,"agent":v.agent,"request":text(&r.id, &r.prompt),
                        "starts":starts(&self.db, r),"model":r.model,"paused":!v.enabled,"sites":v.sites,"browser":v.browser,"next":v.next_run_at,"answer_goes_to_telegram":v.send_result,
                        "missing":steps::missing(&steps::of_routine(&self.db, r)),
                        "last":v.last_run.map(|run| json!({"outcome":run.outcome,"at":run.started_at}))})
                })
                .collect();
            let apps: Vec<String> = eva_plugins::PluginStore::open_default(self.db.data_dir())
                .and_then(|store| store.list_accounts(None))
                .unwrap_or_default()
                .into_iter()
                // No routine can use the person's own Chrome as an app, so a plan must not name it.
                .filter(|a| a.service != eva_plugins::my_chrome::SERVICE)
                .map(|a| if a.enabled.paused { format!("{} (switched off)", a.service_label) } else { a.service_label })
                .collect();
            let folders: Vec<String> = crate::projects::list_projects(&self.db)?.into_iter().map(|p| p.name).collect();
            Ok(json!({"now":clock.now_local().format("%A %Y-%m-%d %H:%M").to_string(),"agents":agents,"routines":routines,
                "models":self.models.labels(),"project_folders":folders,"connected_apps":apps}))
        };
        match read() {
            Ok(value) => ToolOutput::ok(value.to_string(), "Checked agents and routines"),
            Err(e) => ToolOutput::err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use custom_routines::SystemLocalClock;

    fn open() -> (tempfile::TempDir, EvaDb) {
        let home = tempfile::tempdir().unwrap();
        let db = EvaDb::open(home.path().join("eva.db")).unwrap();
        (home, db)
    }
    fn plan(value: Value) -> Setup {
        serde_json::from_value(value).unwrap()
    }
    fn brief() -> Value {
        json!({"agent":{"name":"Morning desk","role":"Writes the brief"},
            "routine":{"name":"Morning brief","request":"Read the news and my mail. Write five lines.",
                "schedule":"weekdays","time":"7:30","hours":4,"sites":["https://news.example.com/top"]},
            "sign_in":["mail.example.com"]})
    }

    #[test]
    fn one_plan_creates_an_agent_with_a_browser_and_its_schedule() {
        let (_home, db) = open();
        let setup = plan(brief()).normalize(&db, "eva").unwrap();
        assert_eq!(setup.agent.as_ref().unwrap().screen, Screen::Browser);
        assert_eq!(setup.preview(&db, "eva", &None)["new_agent"], true);
        assert!(find_agent(&db, "Morning desk").is_none());
        let done = setup
            .apply(&db, "eva", &None, 10, &SystemLocalClock)
            .unwrap();
        let id = done["agent"]["id"].as_str().unwrap();
        let prefs = load(&db, id).unwrap().unwrap();
        assert!(prefs.options.screen == Screen::Browser && prefs.options.keep_signins);
        assert!(!prefs.options.full && prefs.options.full_projects.is_empty());
        // A new computer is set to Safe, so the agent starts read-only.
        assert_eq!(db.get_dot(id).unwrap().unwrap().capability, "read_only");
        let routine = &custom_routines::list_records(&db).unwrap()[0];
        assert_eq!(routine.agent, id);
        // The routine reads the site the person signs in to, also when the model names it only once.
        assert_eq!(routine.sites, ["news.example.com", "mail.example.com"]);
        assert_eq!(routine.schedule.time.as_deref(), Some("07:30"));
        assert_eq!(done["sign_in"], json!(["mail.example.com"]));
        assert!(done["routine"]["next_run_at"].is_null(), "it waits for the sign-in: {done}");
    }

    #[test]
    fn the_card_and_the_reply_say_one_schedule_with_its_next_three_times() {
        let (_home, db) = open();
        let read = |routine: Value| setup_args::read(json!({"routine":routine})).unwrap().normalize(&db, "eva");
        let wishes = [
            (json!({"schedule":"monthly","on":"first monday","time":"9:00"}), "On the first Monday of each month at 09:00"),
            (json!({"schedule":"monthly","days":["1st","15th"],"time":"08:00"}), "On the 1st and 15th of each month at 08:00"),
            (json!({"schedule":"monthly"}), "On the 1st of each month at 08:00"),
            (json!({"schedule":"weekly","on":"fri every 2 weeks","time":"09:00"}), "Every 2 weeks on Friday at 09:00"),
            (json!({"schedule":"every_hours","hours":3,"time":"09:00-18:00"}), "Every day, every 3 hours from 09:00 to 18:00"),
            (json!({"schedule":"every_hours","hours":4}), "Every 4 hours"),
        ];
        for (mut routine, words) in wishes {
            routine["name"] = json!("Report");
            routine["request"] = json!("List the open invoices.");
            let setup = read(routine).unwrap();
            let shown = setup.preview(&db, "eva", &None);
            assert_eq!(shown["words"], words);
            let next: Vec<&str> = shown["next"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
            assert_eq!(next.len(), 3, "{shown}");
            let told = setup.timing(&db);
            assert!(told.contains(&format!("Report: {words}. Next: ")), "{told}");
            assert!(next.iter().all(|at| told.contains(&at[..16].replace('T', " "))), "{told} {next:?}");
        }
        // Saved with the same days that the card showed, and read back in the words of `set_up`.
        let setup = read(json!({"name":"Report","request":"List the open invoices.","schedule":"weekly","on":"fri every 2 weeks","time":"09:00"})).unwrap();
        let first = setup.preview(&db, "eva", &None)["next"][0].clone();
        let done = setup.apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
        assert_eq!(done["routine"]["next_run_at"], first);
        let saved = custom_routines::list_records(&db).unwrap().remove(0);
        assert_eq!(starts(&db, &saved)["on"], json!(saved.schedule.on));
        // Another time keeps the same weeks, and a paused one names no dates.
        let setup = read(json!({"change":"Report","time":"10:00"})).unwrap();
        assert_eq!(setup.routine.as_ref().unwrap().on, saved.schedule.on.clone().unwrap());
        assert_eq!(setup.replaces(&db, &None)["timing"]["words"], "Every 2 weeks on Friday at 09:00");
        let setup = read(json!({"change":"Report","paused":true})).unwrap();
        assert_eq!(setup.preview(&db, "eva", &None)["next"], json!([]));
        assert!(setup.timing(&db).ends_with("Report: Every 2 weeks on Friday at 09:00. It is paused."));
    }

    #[test]
    fn a_rule_about_the_day_goes_back_to_the_model_and_never_into_the_request() {
        let (_home, db) = open();
        let read = |routine: Value| setup_args::read(json!({"routine":routine})).unwrap().normalize(&db, "eva");
        let hidden = json!({"name":"Report","schedule":"weekly","on":"mon","time":"09:00",
            "request":"If today is not the first Monday of the month, write nothing. List the open invoices."});
        let told = read(hidden.clone()).unwrap_err().for_model();
        assert!(told.starts_with("routine.request: The request says when it runs: 'If today is not the first Monday"), "{told}");
        assert!(told.contains("prepare nothing") && told.contains(r#""schedule":"monthly""#), "{told}");
        // One that was saved like this before can still be paused or moved.
        plan(brief()).apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
        db.open_conn().unwrap().execute("UPDATE custom_routines SET prompt=?1", [hidden["request"].as_str().unwrap()]).unwrap();
        assert!(read(json!({"change":"Morning brief","time":"10:00"})).is_ok());
        for (wrong, field) in [(json!({"schedule":"monthly","on":"often"}), "routine.on: "), (json!({"schedule":"monthly","on":"1","time":"late"}), "routine.time: ")] {
            let mut routine = json!({"name":"Report","request":"List the open invoices."});
            routine.as_object_mut().unwrap().extend(wrong.as_object().unwrap().clone());
            let told = read(routine).unwrap_err().for_model();
            assert!(told.starts_with(field), "{told}");
        }
    }

    #[test]
    fn a_new_agent_that_may_only_read_starts_without_the_internet_unless_its_routine_needs_it() {
        let made = |level: eva_worklevel::WorkLevel, mut value: Value| {
            let (_home, db) = open();
            eva_worklevel::set(&db.data_dir(), level, eva_worklevel::SetFrom::Computer).unwrap();
            value["agent"] = json!({"name": "Desk", "role": "Writes"});
            let setup = plan(value).normalize(&db, "eva").unwrap();
            let shown = setup.preview(&db, "eva", &None)["no_internet"] == true;
            let done = setup.apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
            let on = load(&db, done["agent"]["id"].as_str().unwrap()).unwrap().unwrap().options.internet;
            assert_ne!(on, shown, "the card says it");
            on
        };
        let news = json!({"routine": {"name": "News", "request": "Tell me the news.", "schedule": "daily", "time": "8:00"}});
        let mut mail = news.clone();
        mail["routine"]["sites"] = json!(["mail.example.com"]);
        use eva_worklevel::WorkLevel::{Balanced, Safe};
        assert!(!made(Safe, json!({})) && !made(Safe, mail.clone()));
        assert!(made(Safe, news) && made(Balanced, json!({})) && made(Balanced, mail));
    }

    #[test]
    fn a_failed_routine_leaves_no_agent_behind() {
        let (_home, db) = open();
        let mut value = brief();
        value["routine"]["schedule"] = json!("daily");
        let setup = plan(value).normalize(&db, "eva").unwrap();
        assert!(setup
            .apply(&db, "eva", &None, 0, &SystemLocalClock)
            .is_err());
        assert!(find_agent(&db, "Morning desk").is_none());
        // The same name works once the problem is gone.
        assert!(setup.apply(&db, "eva", &None, 1, &SystemLocalClock).is_ok());
        let id = create_id("Second");
        super::super::apply(
            &db,
            AgentPlan {
                name: "Second".into(),
                ..Default::default()
            }
            .edit(&db, false, false)
            .unwrap(),
        )
        .unwrap();
        remove_new(&db, &id).unwrap();
        assert!(find_agent(&db, "Second").is_none());
    }

    #[test]
    fn a_saved_routine_can_be_paused_without_losing_its_settings() {
        let (_home, db) = open();
        plan(brief())
            .apply(&db, "eva", &None, 10, &SystemLocalClock)
            .unwrap();
        let before = custom_routines::list_records(&db).unwrap().remove(0);
        let done = plan(json!({"routine":{"change":"morning BRIEF","paused":true}}))
            .apply(&db, "eva", &None, 10, &SystemLocalClock)
            .unwrap();
        assert_eq!(done["routine"]["changed"], true);
        let after = custom_routines::list_records(&db).unwrap();
        assert_eq!(after.len(), 1);
        assert!(!after[0].enabled);
        assert_eq!(after[0].prompt, before.prompt);
        assert_eq!(after[0].agent, before.agent);
        assert_eq!(after[0].sites, before.sites);
        assert_eq!(after[0].schedule, before.schedule);
    }

    #[test]
    fn a_change_keeps_everything_it_does_not_mention() {
        let (_home, db) = open();
        plan(brief()).apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
        let saved = || custom_routines::list_records(&db).unwrap().remove(0);
        let change = |mut value: Value| {
            value["change"] = json!("Morning brief");
            plan(json!({"routine":value})).normalize(&db, "eva")
        };
        // Through storage as well, because a card is saved between the answer and the click.
        let save = |value: Value| {
            let stored = serde_json::to_string(&change(value).unwrap()).unwrap();
            let setup: Setup = serde_json::from_str(&stored).unwrap();
            let was = setup.replaces(&db, &None);
            setup.apply(&db, "eva", &None, 10, &SystemLocalClock).unwrap();
            was
        };
        let was = save(json!({"time":"10:00"}));
        assert_eq!(was["timing"]["time"], "07:30");
        assert_eq!(was.len(), 1, "{was:?}");
        assert_eq!(saved().schedule.time.as_deref(), Some("10:00"));
        assert_eq!(saved().schedule.kind.as_str(), "weekdays");
        assert_eq!(saved().sites, ["news.example.com", "mail.example.com"]);
        assert!(!saved().send_result);
        db.open_conn().unwrap().execute("UPDATE custom_routines SET send_result=1", []).unwrap();

        save(json!({"schedule":"weekly","on":"thu,mon"}));
        assert!(saved().send_result);
        assert_eq!(saved().schedule.time.as_deref(), Some("10:00"));
        save(json!({"time":"11:15"}));
        assert_eq!(saved().schedule.on.as_deref(), Some("mon,thu"));
        // "Once a week" says no day, so it is Monday until they say another one.
        save(json!({"schedule":"daily"}));
        save(json!({"schedule":"weekly"}));
        assert_eq!(saved().schedule.on.as_deref(), Some("mon"));

        // Pausing survives another change, and only an empty list removes the sites.
        save(json!({"paused":true}));
        save(json!({"request":"Write three lines."}));
        assert!(!saved().enabled);
        assert_eq!(save(json!({"sites":[]}))["reads"], json!(["news.example.com", "mail.example.com"]));
        assert!(saved().sites.is_empty());
        assert_eq!(saved().prompt, "Write three lines.");

        // A setting that the saved schedule cannot use is refused, not dropped.
        assert!(change(json!({"hours":4})).unwrap_err().text.contains("Give the new schedule as well"));
        save(json!({"schedule":"every_hours","hours":4}));
        assert!(change(json!({"time":"09:00"})).unwrap_err().text.contains("is every_hours"));
        assert_eq!(change(json!({"hours":6})).unwrap().routine.unwrap().hours, Some(6));
    }

    #[test]
    fn the_same_wrong_setup_twice_gets_a_form_to_copy() {
        let (_home, mut db) = open();
        db.direct_chat = true;
        let tool = SetUp { db, pending: Pending::default(), current: "eva".into(), thread: String::new(), read: Read::default(), wrong: LastWrong::default(), models: Models::default() };
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let folder = tempfile::tempdir().unwrap();
        let workspace = eva_harness::Workspace::new(folder.path()).unwrap();
        let ctx = ToolContext { output_limit: 0, ..ToolContext::new(&workspace, &cancel) };
        let say = |args: Value| tool.run(args, &ctx).content;
        let wrong = json!({"title":"Brief","routine":{"name":"Brief","schedule":"daily","time":"07:30"}});
        let (first, second) = (say(wrong.clone()), say(wrong));
        assert!(first.starts_with("routine.request: ") && first.contains("Example: {"), "{first}");
        assert!(second.contains("Do not send it a third time. Copy this form") && second.contains(setup_args::EXAMPLE), "{second}");
        // Another mistake is told on its own.
        let other = say(json!({"title":"Brief","routine":{"name":"Brief","plugins":["x"]}}));
        assert!(!other.contains("third time"), "{other}");
    }

    #[test]
    fn eva_is_told_what_a_routine_cannot_reach_and_to_keep_saved_rules() {
        let (_home, db) = open();
        let tool = SetUp { db: db.clone(), pending: Pending::default(), current: "eva".into(), thread: String::new(), read: Read::default(), wrong: LastWrong::default(), models: Models::default() };
        let request = tool.parameters_schema()["properties"]["routine"]["properties"]["request"]["description"].to_string();
        for text in [INSTRUCTION, &request] {
            for part in ["project folders", "files on this computer", "Git history"] {
                assert!(text.contains(part), "{part}: {text}");
            }
        }
        assert!(INSTRUCTION.contains("offer a Work session") && INSTRUCTION.contains("keep every rule"));

        // The list carries whole texts only. One that does not fit is left out, never cut.
        let list = || {
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let folder = tempfile::tempdir().unwrap();
            let workspace = eva_harness::Workspace::new(folder.path()).unwrap();
            let read = Read::default();
            let ctx = ToolContext { output_limit: 0, ..ToolContext::new(&workspace, &cancel) };
            let out = ShowSetup { db: db.clone(), read: read.clone(), models: Models::default() }.run(json!({}), &ctx);
            let ids = read.lock().unwrap().clone();
            (serde_json::from_str::<Value>(&out.content).unwrap(), ids)
        };
        for (text, listed) in [("Write in Dutch.".to_owned(), true), ("x".repeat(LISTED_TEXT + 1), false)] {
            db.open_conn().unwrap().execute("UPDATE dots SET instructions=?1 WHERE id='eva'", [&text]).unwrap();
            let (seen, ids) = list();
            let eva = seen["agents"].as_array().unwrap().iter().find(|a| a["name"] == "Eva").unwrap();
            assert_eq!(eva["instructions"] == json!(text), listed);
            assert_eq!(eva["instructions"].is_null(), !listed);
            assert_eq!(ids.contains("eva"), listed);
        }
    }

    #[test]
    fn plans_cannot_grant_access_or_reach_private_addresses() {
        let (_home, db) = open();
        for (path, value) in [
            ("/agent/full", json!(true)),
            ("/agent/options", json!({"full":true})),
            ("/routine/plugins", json!(["x"])),
        ] {
            let mut bad = brief();
            let (parent, key) = path.rsplit_once('/').unwrap();
            bad.pointer_mut(parent).unwrap()[key] = value;
            assert!(serde_json::from_value::<Setup>(bad).is_err(), "{path}");
        }
        for site in [
            "192.0.2.10",
            "localhost",
            "router.lan",
            "http://news.example.com",
            "https://user@news.example.com",
            "https://news.example.com:8443",
        ] {
            let mut bad = brief();
            bad["routine"]["sites"] = json!([site]);
            assert!(plan(bad).normalize(&db, "eva").is_err(), "{site}");
        }
        assert!(plan(json!({})).normalize(&db, "eva").is_err());
    }

    #[test]
    fn a_plan_never_takes_the_persons_own_chrome_for_an_app() {
        let (home, db) = open();
        let store = eva_plugins::PluginStore::with_default_catalog(home.path(), eva_plugins::MemoryVault::new()).unwrap();
        for service in ["my-chrome", "playwright"] {
            store.save_unassigned_account(service, "Mine", &Default::default(), &Default::default()).unwrap();
        }
        let workspace = eva_harness::Workspace::new(home.path()).unwrap();
        let shown = ShowSetup { db: db.clone(), read: Read::default(), models: Models::default() }.run(json!({}), &ToolContext { output_limit: 0, ..ToolContext::new(&workspace, &std::sync::atomic::AtomicBool::new(false)) });
        let shown: Value = serde_json::from_str(&shown.content).unwrap();
        assert_eq!(shown["connected_apps"], json!(["Playwright browser"]));

        // No card appears, so there is no button that has to fail.
        let pending = Pending::default();
        for app in ["My Chrome (signed in)", "my-chrome"] {
            let args = json!({"title":"Morning mail","routine":{"name":"Morning mail",
                "request":"Read my mail.","schedule":"daily","apps":[app]}});
            assert_eq!(pending.stage_setup(&db, "eva", "", args, &Read::default()).err().as_deref(), Some(eva_plugins::my_chrome::NOT_AN_ACCOUNT));
        }
    }

    /// A computer with a Chrome that Eva can connect to.
    struct WithChrome;
    impl PluginLoader for WithChrome {
        fn list_candidates(&self, _: &crate::config::PluginSelection) -> Vec<crate::harness_chat::PluginCandidate> {
            Vec::new()
        }
        fn build_mcp_config(&self, _: &str) -> Result<eva_mcp::PluginConfig, eva_plugins::Error> {
            unreachable!("a setup connects to nothing")
        }
        fn has_chrome(&self) -> bool {
            true
        }
    }

    #[test]
    fn the_card_offers_the_persons_chrome_first_and_only_their_click_chooses_it() {
        let (_home, db) = open();
        let here: Loader = Some(Arc::new(WithChrome));
        let mail = |browser: Value| {
            let mut value = json!({"routine":{"name":"Mail","request":"Read my mail.","schedule":"daily","time":"07:30","sites":["mail.example.com"]}});
            if !browser.is_null() {
                value["routine"]["browser"] = browser;
            }
            plan(value).normalize(&db, "eva").unwrap()
        };
        let offered = |browser: Value, loader: &Loader| mail(browser).preview(&db, "eva", loader)["browser"].clone();
        assert_eq!(offered(Value::Null, &here), "my_chrome");
        assert_eq!(offered(json!("own"), &here), "own", "the person named one");
        assert_eq!(offered(json!("my_chrome"), &None), "own", "it cannot work here");
        let news = plan(json!({"routine":{"name":"News","request":"Say what is new.","schedule":"daily"}}));
        assert!(news.preview(&db, "eva", &here)["browser"].is_null(), "it reads no website");

        // Without the choice of the card nothing reads in Chrome.
        let done = mail(Value::Null).apply(&db, "eva", &here, 10, &SystemLocalClock).unwrap();
        let record = |done: &Value| custom_routines::get_record(&db, done["routine"]["id"].as_str().unwrap()).unwrap().unwrap();
        assert_eq!(record(&done).browser, Browser::Own);
        custom_routines::delete_routine(&db, &record(&done).id).unwrap();

        let (_home, db) = open();
        let done = mail(json!("my_chrome")).apply(&db, "eva", &here, 10, &SystemLocalClock).unwrap();
        let rec = custom_routines::get_record(&db, done["routine"]["id"].as_str().unwrap()).unwrap().unwrap();
        assert_eq!((rec.browser, &done["browser"]), (Browser::MyChrome, &json!("my_chrome")));
        // The agent gets no browser and no sign-in of its own for that.
        assert!(load(&db, "eva").unwrap().is_none_or(|p| p.options.screen == Screen::Off && !p.options.keep_signins));
        assert!(steps::of_agent(&db, "eva").is_empty());
        let waits = custom_routines::build_view(&db, &rec, &SystemLocalClock).waits;
        // The first step is the one that is missing here, before anything was pressed.
        assert_eq!(waits, "Waits for My Chrome to be shared with Eva and for the sign-in to mail.example.com");
        // A change keeps the choice, and another website needs the click on its own card again.
        let change = json!({"routine":{"change":"Mail","sites":["mail.example.com","chat.example.com"]}});
        let next = plan(change).normalize(&db, "eva").unwrap();
        assert_eq!(next.preview(&db, "eva", &here)["browser"], "my_chrome");
        next.apply(&db, "eva", &here, 10, &SystemLocalClock).unwrap();
        let rec = custom_routines::get_record(&db, &rec.id).unwrap().unwrap();
        assert_eq!((rec.browser, rec.sites.len()), (Browser::MyChrome, 2));
    }

    #[test]
    fn reading_sites_turns_on_a_browser_for_the_current_agent_only() {
        let (_home, db) = open();
        let setup = plan(json!({"routine":{"name":"News","request":"Read the front page.",
            "schedule":"daily","sites":["news.example.com"]},"sign_in":[]}))
        .normalize(&db, "eva")
        .unwrap();
        assert_eq!(setup.preview(&db, "eva", &None)["new_agent"], false);
        let before = db.get_dot("eva").unwrap().unwrap();
        setup
            .apply(&db, "eva", &None, 5, &SystemLocalClock)
            .unwrap();
        let after = db.get_dot("eva").unwrap().unwrap();
        assert_eq!(before.instructions, after.instructions);
        assert_eq!(before.capability, after.capability);
        let prefs = load(&db, "eva").unwrap().unwrap();
        assert!(prefs.options.screen == Screen::Browser && !prefs.options.keep_signins);
    }
}

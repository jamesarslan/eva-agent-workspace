//! A team: several agents with their routines, on one card and with one press. All of it is made,
//! or nothing is.
use super::*;

/// Most agents in one team.
pub(super) const MOST: usize = 5;
/// In front of the place of a member that another member starts after.
pub(super) const MEMBER: &str = "team:";

pub(crate) fn init(c: &Connection) -> Result<(), String> {
    // What Eva is making for a team right now. It is empty again as soon as everything is there.
    c.execute_batch("CREATE TABLE IF NOT EXISTS setup_making(kind TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY(kind,id));")
        .map_err(|_| STORE.to_owned())
}

/// Remove what was made for a team when Eva stopped before it was complete.
pub(crate) fn settle(db: &EvaDb) -> Result<(), String> {
    let c = db.open_conn()?;
    let mut q = c.prepare("SELECT kind,id FROM setup_making ORDER BY kind DESC").map_err(|_| STORE)?;
    let made: Vec<(String, String)> =
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|_| STORE)?.flatten().collect();
    if made.is_empty() {
        return Ok(());
    }
    let of = |wanted: &'static str| made.iter().filter(move |(kind, _)| kind == wanted).map(|(_, id)| id.as_str());
    let agents: Vec<&str> = of("agent").collect();
    for rec in custom_routines::list_records(db)? {
        if agents.contains(&rec.agent.as_str()) || of("routine").any(|id| id == rec.id) {
            custom_routines::delete_routine(db, &rec.id)?;
        }
    }
    for id in agents {
        take_agent_back(db, id)?;
    }
    for id in of("project") {
        crate::projects::remove_project(db, id)?;
    }
    c.execute("DELETE FROM setup_making", []).map(|_| ()).map_err(|_| STORE.into())
}

fn take_agent_back(db: &EvaDb, id: &str) -> Result<(), String> {
    remove_new(db, id)?;
    db.open_conn()?.execute("DELETE FROM setup_steps WHERE agent=?1", [id]).map(|_| ()).map_err(|_| STORE.into())
}

impl Setup {
    pub(in crate::agent_spaces) fn is_team(&self) -> bool {
        !self.team.is_empty()
    }

    /// Its members, or itself.
    fn all(&self) -> Vec<Setup> {
        if self.is_team() { self.team.clone() } else { vec![self.clone()] }
    }

    /// The models that this plan names.
    pub(in crate::agent_spaces) fn models(&self) -> Vec<String> {
        let own = |m: &Setup| {
            let routine = m.routine.as_ref().and_then(|r| r.model.clone());
            m.agent.as_ref().map(|a| a.model.clone()).into_iter().chain(routine).filter(|m| !m.is_empty()).collect::<Vec<_>>()
        };
        self.all().iter().flat_map(own).collect()
    }

    /// The name of a member: its agent, or its routine when it uses a saved agent.
    fn title(&self) -> String {
        let agent = self.agent.as_ref().map(|a| a.name.trim()).filter(|n| !n.is_empty());
        agent.or_else(|| self.routine.as_ref().map(|r| r.name.trim())).unwrap_or_default().to_owned()
    }

    /// `Scout and Analyst`, for the card.
    pub(in crate::agent_spaces) fn titles(&self) -> String {
        let names: Vec<String> = self.all().iter().map(Setup::title).collect();
        match names.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => names.concat(),
        }
    }

    /// This plan in the words of `set_up`, for a change before it is started.
    pub(in crate::agent_spaces) fn said(&self, db: &EvaDb) -> Value {
        let one = |at: usize, m: &Setup| {
            let mut out = Map::new();
            let mut put = |key: &str, value: Value| {
                if !value.is_null() && value != "" && value != json!([]) {
                    out.insert(key.into(), value);
                }
            };
            put("name", json!(m.title()));
            if let Some(a) = &m.agent {
                put("role", json!(a.role));
                put("instructions", json!(a.instructions));
                put("use_model", json!(a.model));
            }
            if let Some(r) = &m.routine {
                put("request", json!(r.request));
                let place = self.before(at).map(|b| self.team[b].title()).or_else(|| r.place(db)).unwrap_or_else(|| r.on.clone());
                match r.schedule.as_str() {
                    "after_routine" => put("starts_after", json!(place)),
                    "page_changes" => put("watch_page", json!(r.on)),
                    "new_files" => put("watch_folder", json!(place)),
                    kind => {
                        put("schedule", json!(if kind == "after_run" { "after_work_run" } else { kind }));
                        put("on", json!(r.on));
                    }
                }
                put("time", json!(r.time));
                put("when", json!(r.when));
                put("hours", json!(r.hours));
                put("sites", json!(r.sites()));
                put("apps", json!(r.apps()));
                put("use_model", json!(r.model));
            }
            Value::Object(out)
        };
        if self.is_team() {
            return json!({"team": self.team.iter().enumerate().map(|(at, m)| one(at, m)).collect::<Vec<_>>()});
        }
        let mut flat = one(0, self);
        let known = self.agent.as_ref().map(|a| a.name.clone());
        let mut agent = Map::new();
        for key in ["role", "instructions"] {
            if let Some(value) = flat.as_object_mut().and_then(|m| m.remove(key)) {
                agent.insert(key.into(), value);
            }
        }
        if let Some(name) = known {
            agent.insert("name".into(), json!(name));
        }
        if let Some(r) = &self.routine {
            flat["name"] = json!(r.name);
        }
        let mut out = Map::new();
        if !agent.is_empty() {
            out.insert("agent".into(), Value::Object(agent));
        }
        if self.routine.is_some() {
            out.insert("routine".into(), flat);
        }
        Value::Object(out)
    }

    /// Whether a card with this plan takes the place of one with `old` that nobody pressed.
    pub(in crate::agent_spaces) fn takes_over(&self, db: &EvaDb, old: &Setup) -> bool {
        let names = |s: &Setup| s.all().iter().map(|m| m.title().to_lowercase()).collect::<Vec<_>>();
        let old = names(old);
        !self.changes_saved(db) && names(self).iter().any(|name| old.contains(name))
    }

    /// Whether a second plan of the same answer belongs on the card of the first: it brings
    /// another agent, or one that is corrected.
    pub(in crate::agent_spaces) fn joins(&self, first: &Setup) -> bool {
        let named = |s: &Setup| s.all().iter().all(|m| m.agent.as_ref().is_some_and(|a| !a.name.trim().is_empty()));
        let has = |s: &Setup, name: &str| s.all().iter().any(|m| same(&m.title(), name));
        let other = self.all().iter().any(|m| !has(first, &m.title()));
        named(self) && named(first) && (other || first.is_team())
    }

    /// One team of both. A member with the same name replaces the earlier one.
    pub(in crate::agent_spaces) fn with(&self, more: Setup) -> Setup {
        let mut team = self.all();
        // Nobody changes places, because a member can be named by its place.
        for member in &mut team {
            if let Some(new) = more.all().into_iter().find(|m| same(&m.title(), &member.title())) {
                *member = new;
            }
        }
        for new in more.all() {
            if !team.iter().any(|m| same(&m.title(), &new.title())) {
                team.push(new);
            }
        }
        Setup { team, ..Default::default() }
    }

    /// Give a member that is there already the names of what it changes.
    pub(super) fn meets_saved(&mut self, db: &EvaDb) -> Result<(), Wrong> {
        let Some(r) = &mut self.routine else { return Ok(()) };
        let agent = self.agent.as_ref().map(|a| a.name.trim().to_owned()).unwrap_or_default();
        if r.change.is_empty() && r.name.trim().is_empty() {
            if let Some(dot) = find_agent(db, &agent) {
                let mut own = custom_routines::list_records(db).unwrap_or_default();
                own.retain(|rec| rec.agent == dot.id);
                match &own[..] {
                    [one] => r.change = one.id.clone(),
                    [] => {}
                    several => {
                        let names: Vec<&str> = several.iter().map(|rec| rec.name.as_str()).collect();
                        let text = format!("{agent} has several routines: {}. Set change to the one you mean.", names.join(", "));
                        return Err(Wrong::new("team", text, ""));
                    }
                }
            }
            if r.change.is_empty() {
                r.name = agent;
            }
        }
        Ok(())
    }

    /// The place of the member with this name, of its agent or of its routine.
    fn place_of(team: &[Setup], name: &str) -> Option<usize> {
        if let Some(at) = name.strip_prefix(MEMBER).and_then(|at| at.parse::<usize>().ok()) {
            return (at < team.len()).then_some(at);
        }
        let agent = |m: &Setup| m.agent.as_ref().is_some_and(|a| same(&a.name, name));
        let routine = |m: &Setup| m.routine.as_ref().is_some_and(|r| same(&r.name, name) || same(&r.change, name));
        team.iter().position(agent).or_else(|| team.iter().position(routine))
    }

    pub(super) fn normalize_team(mut self, db: &EvaDb, current: &str) -> Result<Self, Wrong> {
        if self.agent.is_some() || self.routine.is_some() || self.team.len() > MOST || self.team.iter().any(Setup::is_team) {
            return Err(Wrong::new("team", format!("A team has two to {MOST} members."), setup_args::TEAM));
        }
        for member in &mut self.team {
            member.meets_saved(db)?;
        }
        // Everything that is missing is said at once, so it takes one more call and not three.
        let mut missing = Vec::new();
        let mut seen: Vec<(String, String)> = Vec::new();
        let count = self.team.len();
        for at in 0..count {
            let name = self.team[at].title();
            let who = if name.is_empty() { format!("Member {}", at + 1) } else { name.clone() };
            if name.is_empty() {
                missing.push(format!("{who} needs a name"));
            }
            let id = create_id(&name);
            if !name.is_empty() && seen.iter().any(|(n, i)| same(n, &name) || *i == id) {
                return Err(Wrong::new("team", format!("Two members are named {name}. Give each its own name."), ""));
            }
            seen.push((name, id));
            let before = (at > 0).then(|| self.team[at - 1].title());
            let saved = self.team[at].agent.as_ref().is_some_and(|a| find_agent(db, &a.name).is_some());
            let Some(r) = self.team[at].routine.as_mut().filter(|r| r.change.is_empty()) else {
                if !saved && self.team[at].routine.is_none() {
                    missing.push(format!("{who} needs request, what it does on every run, and schedule"));
                }
                continue;
            };
            if r.request.trim().is_empty() {
                missing.push(format!("{who} needs request, what it does on every run"));
            }
            if r.schedule == "after_routine" && r.on.is_empty() {
                // "It works after the others" without a name means the one before it.
                match &before {
                    Some(name) => r.on = name.clone(),
                    None => missing.push(format!("{who} needs starts_after, the name of the member before it")),
                }
            }
            if r.schedule.is_empty() {
                missing.push(match &before {
                    Some(name) => format!("{who} needs schedule with time, or \"starts_after\":\"{name}\" to work on what {name} finds"),
                    None => format!("{who} needs schedule, such as weekdays with time"),
                });
            }
        }
        if !missing.is_empty() {
            return Err(Wrong::new("team", format!("{}.", missing.join(". ")), setup_args::TEAM));
        }
        for at in 0..count {
            let Some(r) = &self.team[at].routine else { continue };
            if r.schedule != "after_routine" {
                continue;
            }
            if let Some(place) = Self::place_of(&self.team, &r.on) {
                let name = self.team[at].title();
                if place == at {
                    return Err(Wrong::new("team", format!("{name} cannot start after itself."), ""));
                }
                if self.team[place].routine.is_none() {
                    let text = format!("{name} starts after {}, which has no request and schedule of its own.", self.team[place].title());
                    return Err(Wrong::new("team", text, ""));
                }
                if let Some(r) = self.team[at].routine.as_mut() {
                    r.on = format!("{MEMBER}{place}");
                }
            }
        }
        self.order()?;
        let mut team = Vec::new();
        for member in std::mem::take(&mut self.team) {
            let name = member.title();
            let member = member.normalize(db, current);
            team.push(member.map_err(|w| Wrong { text: format!("{name}: {}", w.text), ..w })?);
        }
        self.team = team;
        for at in 0..count {
            // One that exists already is named by its ID.
            let id = self.before(at).and_then(|b| self.team[b].routine.as_ref()).map(|r| r.change.clone());
            if let Some((id, r)) = id.filter(|id| !id.is_empty()).zip(self.team[at].routine.as_mut()) {
                r.on = id;
            }
        }
        // A saved link and a new one can close a circle together.
        for at in 0..count {
            self.saved_circle(db, at)?;
        }
        Ok(self)
    }

    /// The place of the member that this one starts after.
    fn before(&self, at: usize) -> Option<usize> {
        let r = self.team.get(at)?.routine.as_ref().filter(|r| r.schedule == "after_routine")?;
        match r.on.strip_prefix(MEMBER) {
            Some(at) => at.parse().ok().filter(|at| *at < self.team.len()),
            None => self.team.iter().position(|m| m.routine.as_ref().is_some_and(|other| !other.change.is_empty() && other.change == r.on)),
        }
    }

    /// The members with everyone after the one they wait for.
    fn order(&self) -> Result<Vec<usize>, Wrong> {
        let mut order: Vec<usize> = Vec::new();
        while order.len() < self.team.len() {
            let ready = |at: &usize| !order.contains(at) && self.before(*at).is_none_or(|b| order.contains(&b));
            let Some(next) = (0..self.team.len()).find(ready) else {
                return Err(Wrong::new("team", "These agents wait for each other in a circle. Give the first one a schedule with a time.", ""));
            };
            order.push(next);
        }
        Ok(order)
    }

    /// Whether the saved routines behind this member lead back to it.
    fn saved_circle(&self, db: &EvaDb, at: usize) -> Result<(), Wrong> {
        let id = |at: usize| self.team[at].routine.as_ref().map(|r| r.change.clone()).filter(|id| !id.is_empty());
        let (Some(own), mut next) = (id(at), self.before(at)) else { return Ok(()) };
        for _ in 0..=self.team.len() {
            let Some(place) = next else { return Ok(()) };
            next = self.before(place);
            if let (None, Some(r)) = (next, &self.team[place].routine) {
                if r.schedule == "after_routine" {
                    let name = self.team[at].title();
                    return custom_routines::chain::check(db, Some(&own), &r.on).map_err(|text| Wrong::new("team", format!("{name}: {text}"), ""));
                }
            }
        }
        Ok(())
    }

    pub(super) fn preview_team_with_cfg(
        &self,
        cfg: Option<&EvaConfig>,
        db: &EvaDb,
        current: &str,
        loader: &Loader,
    ) -> Value {
        let names: Vec<String> = self.team.iter().map(Setup::title).collect();
        let members: Vec<Value> = (0..self.team.len())
            .map(|at| {
                let mut shown = self.team[at].preview_with_cfg(cfg, db, current, loader);
                if let Some(before) = self.before(at) {
                    shown["place"] = json!(names[before]);
                }
                let next = (0..self.team.len()).filter(|n| self.before(*n) == Some(at));
                shown["member"] = json!(names[at]);
                shown["hands_to"] = next.map(|n| names[n].clone()).collect();
                shown
            })
            .collect();
        json!({"team": members, "order": self.order().unwrap_or_default(), "changes": self.changes_saved(db), "was": self.replaces(db, loader)})
    }

    pub(super) fn apply_team(
        &self,
        db: &EvaDb,
        current: &str,
        loader: &Loader,
        limit: usize,
        clock: &dyn RoutineClock,
    ) -> Result<Value, String> {
        let mut plan = self.clone().normalize(db, current)?;
        let is_new = |m: &Setup| m.routine.as_ref().is_some_and(|r| r.change.is_empty());
        if let Some((_, now)) = self.team.iter().zip(&plan.team).find(|(card, now)| is_new(card) && !is_new(now)) {
            let name = now.routine.as_ref().map(|r| r.name.clone()).unwrap_or_default();
            return Err(format!("You already have a routine named {name}. Ask Eva in this chat to change it."));
        }
        let fresh = plan.team.iter().filter_map(|m| m.routine.as_ref()).filter(|r| r.change.is_empty()).count();
        if custom_routines::count_records(db)? + fresh > limit {
            return Err(format!("This team needs {fresh} more routines, and {limit} is the limit. Delete some in Routines first."));
        }
        let was = Was::take(db)?;
        let made = plan.make(db, current, loader, limit, clock);
        match made {
            Ok(done) => Ok(done),
            Err(e) => {
                was.bring_back(db, &plan)?;
                Err(e)
            }
        }
    }

    fn make(&mut self, db: &EvaDb, current: &str, loader: &Loader, limit: usize, clock: &dyn RoutineClock) -> Result<Value, String> {
        let journal = |kind: &str, id: &str| {
            db.open_conn()?.execute("INSERT OR IGNORE INTO setup_making VALUES(?1,?2)", [kind, id]).map(|_| ()).map_err(|_| STORE.to_owned())
        };
        let order = self.order()?;
        let mut done: Vec<Value> = vec![Value::Null; self.team.len()];
        let mut switch_on = Vec::new();
        for at in order {
            let before = self.before(at).and_then(|b| done[b]["routine"]["id"].as_str().map(str::to_owned));
            let member = &mut self.team[at];
            let name = member.title();
            if let Some(id) = member.agent.as_ref().map(|a| create_id(&a.name)) {
                // An archived agent can have this ID. That one is never removed.
                if member.known_agent(db).is_none() && db.get_dot(&id)?.is_none() {
                    journal("agent", &id)?;
                }
            }
            let folder = member.routine.as_ref().and_then(|r| r.new_folder(db));
            let mut starts = false;
            if let Some(r) = &mut member.routine {
                if let Some(id) = before {
                    r.on = id;
                }
                // Nothing runs before the whole team is there.
                starts = r.change.is_empty() && !r.paused();
                if starts {
                    r.paused = Some(true);
                }
            }
            let new = member.routine.as_ref().is_some_and(|r| r.change.is_empty());
            let result = member.apply(db, current, loader, limit, clock).map_err(|e| format!("{name}: {e}"))?;
            // A name without Latin letters gets an ID that nobody can know before.
            if let Some(id) = result["agent"]["id"].as_str().filter(|_| result["agent"]["new"] == true) {
                journal("agent", id)?;
            }
            if let Some(folder) = folder {
                let all = crate::projects::list_projects(db)?;
                if let Some(project) = all.iter().find(|p| p.folder == folder) {
                    journal("project", &project.id)?;
                }
            }
            if let Some(id) = result["routine"]["id"].as_str().filter(|_| new) {
                journal("routine", id)?;
                if starts {
                    switch_on.push(id.to_owned());
                }
            }
            done[at] = result;
        }
        let mut c = db.open_conn()?;
        let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORE)?;
        let now = clock.now_utc().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        for id in &switch_on {
            t.execute("UPDATE custom_routines SET enabled=1,updated_at=?2 WHERE id=?1", params![id, now]).map_err(|_| STORE)?;
        }
        t.execute("DELETE FROM setup_making", []).map_err(|_| STORE)?;
        t.commit().map_err(|_| STORE)?;
        for member in &mut done {
            let id = member["routine"]["id"].as_str().unwrap_or_default().to_owned();
            if let Some(rec) = custom_routines::get_record(db, &id)? {
                let view = custom_routines::build_view(db, &rec, clock);
                member["routine"]["enabled"] = json!(view.enabled);
                member["routine"]["next_run_at"] = json!(view.next_run_at);
                member["routine"]["after"] = json!(view.after.map(|a| a.name));
            }
        }
        Ok(json!({"members": done}))
    }
}

impl Setup {
    /// What a finished team is that Eva could not record, because it stopped right then.
    pub(super) fn team_since(&self, db: &EvaDb, since: i64, loader: &Loader) -> Option<Value> {
        let one = |m: &Setup| {
            if m.routine.as_ref().is_some_and(|r| r.change.is_empty()) {
                return m.created_since(db, since, loader);
            }
            let saved = m.routine.as_ref().and_then(|r| find_routine(db, &r.change));
            let agent = saved.as_ref().map(|r| r.agent.clone()).or_else(|| Some(m.known_agent(db)?.id))?;
            let view = saved.map(|r| (custom_routines::build_view(db, &r, &custom_routines::SystemLocalClock), true));
            m.result(db, &agent, false, view, Vec::new()).ok()
        };
        let made = self.team.iter().any(|m| m.routine.as_ref().is_some_and(|r| r.change.is_empty()));
        let members: Option<Vec<Value>> = self.team.iter().map(one).collect();
        members.filter(|_| made).map(|members| json!({"members": members}))
    }
}

/// The saved agents and routines before a team changes them, for the case that something fails.
struct Was(Connection);

const ROWS: [(&str, &str); 2] = [("dots", "id"), ("custom_routines", "agent")];
const SETTINGS: [(&str, &str); 2] = [("agent_settings", "dot_id"), ("setup_steps", "agent")];

impl Was {
    fn take(db: &EvaDb) -> Result<Self, String> {
        let c = db.open_conn()?;
        for (table, _) in ROWS.iter().chain(&SETTINGS) {
            c.execute_batch(&format!("CREATE TEMP TABLE was_{table} AS SELECT * FROM main.{table};")).map_err(|_| STORE)?;
        }
        Ok(Self(c))
    }

    fn bring_back(&self, db: &EvaDb, plan: &Setup) -> Result<(), String> {
        settle(db)?;
        let run = |sql: String, agent: &str| self.0.execute(&sql, [agent]).map(|_| ()).map_err(|_| STORE.to_owned());
        for member in &plan.team {
            let known = member.known_agent(db).map(|dot| dot.id);
            let changed = member.routine.as_ref().and_then(|r| find_routine(db, &r.change)).map(|r| r.id);
            let owner = changed.and_then(|id| {
                self.0.query_row("SELECT agent FROM was_custom_routines WHERE id=?1", [id], |r| r.get::<_, String>(0)).ok()
            });
            for agent in known.into_iter().chain(owner) {
                for (table, key) in ROWS {
                    // Written in place. A row that is replaced would take its chats and runs along.
                    let columns = self.columns(table)?;
                    run(format!("UPDATE main.{table} SET ({columns})=(SELECT {columns} FROM was_{table} w WHERE w.id=main.{table}.id)
                         WHERE id IN (SELECT id FROM was_{table} WHERE {key}=?1)"), &agent)?;
                }
                for (table, key) in SETTINGS {
                    run(format!("DELETE FROM main.{table} WHERE {key}=?1"), &agent)?;
                    run(format!("INSERT INTO main.{table} SELECT * FROM was_{table} WHERE {key}=?1"), &agent)?;
                }
            }
        }
        Ok(())
    }

    fn columns(&self, table: &str) -> Result<String, String> {
        self.0
            .query_row("SELECT group_concat('\"'||name||'\"') FROM pragma_table_info(?1,'main')", [table], |r| r.get(0))
            .map_err(|_| STORE.into())
    }
}

/// What every member of a finished setup is, whether it was one agent or a team.
pub(in crate::agent_spaces) fn members(done: &Value) -> Vec<Value> {
    done["members"].as_array().cloned().unwrap_or_else(|| vec![done.clone()])
}

/// The same for a query: one row `made.value` for each member of `s.done`.
pub(in crate::agent_spaces) const MADE: &str = "json_each(CASE WHEN json_type(s.done,'$.members')='array' \
    THEN json_extract(s.done,'$.members') ELSE json_array(json(s.done)) END) made";

#[cfg(test)]
mod tests;

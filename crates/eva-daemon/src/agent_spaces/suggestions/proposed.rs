//! A routine that finds something worth more than its answer can propose it: a new agent for a
//! subject, or a task in a project folder. The proposal is a card under the answer. Nothing is
//! made before the person presses it.
use super::*;
use crate::{agent_spaces::setup_args, config::EvaConfig, custom_routines, projects};
use std::sync::atomic::Ordering;

const SCHEDULES: [&str; 6] = ["once", "daily", "weekdays", "weekly", "monthly", "every_hours"];
const NOTICE: &str = "This run proposes something. Use the card under this reply to decide. Nothing has been created yet.";

/// What one run proposes.
#[derive(Clone)]
pub(crate) struct Proposal {
    pending: Pending,
    db: EvaDb,
    routine: String,
    agent: String,
    /// The title may tell what stands in the person's accounts or files.
    private: bool,
}

impl Proposal {
    /// For a run of a routine that the person made. Others propose nothing.
    pub(crate) fn of(db: &EvaDb, run: &str) -> Option<Self> {
        let sql = "SELECT r.id FROM custom_routine_runs x JOIN custom_routines r ON r.id=x.routine_id WHERE x.id=?1";
        let id: String = db.open_conn().ok()?.query_row(sql, [run], |r| r.get(0)).ok()?;
        let rec = custom_routines::get_record(db, &id).ok()??;
        let private = custom_routines::chain::stays_inside(db, &rec);
        Some(Self { pending: Pending::default(), db: db.clone(), routine: rec.name, agent: rec.agent, private })
    }

    pub(crate) fn tool(&self) -> Box<dyn Tool> {
        Box::new(Propose { it: self.clone(), folders: self.folders() })
    }

    fn folders(&self) -> Vec<String> {
        let all = projects::list_projects(&self.db).unwrap_or_default();
        all.into_iter().filter(|p| p.shown).map(|p| p.name).take(20).collect()
    }

    /// Whether the last proposal of this routine still waits for the person.
    fn waits(&self) -> bool {
        let sql = "SELECT EXISTS(SELECT 1 FROM agent_suggestions WHERE dot_id=?1 AND done IS NULL
            AND json_extract(data,'$.from_run')=?2 AND created>=unixepoch('now','-30 days'))";
        let waits = self.db.open_conn().and_then(|c| c.query_row(sql, [&self.agent, &self.routine], |r| r.get(0)).map_err(|e| e.to_string()));
        waits.unwrap_or(false)
    }

    fn stage(&self, args: Value) -> Result<(), String> {
        #[derive(Default, Deserialize)]
        #[serde(default, deny_unknown_fields)]
        struct Input {
            title: String,
            name: String,
            role: String,
            instructions: String,
            request: String,
            schedule: String,
            time: String,
            on: String,
            hours: Option<u32>,
            project: String,
            task: String,
        }
        let mut args = args;
        if let Some(map) = args.as_object_mut() {
            map.retain(|_, v| !v.is_null());
        }
        let new: Input = serde_json::from_value(args).map_err(|e| format!("{e}. Use only the fields of this tool."))?;
        if self.pending.any() {
            return Err("There is one proposal already, and a run can make only one. Put the rest in your answer.".into());
        }
        if self.waits() {
            return Err("Your last proposal still waits for the person. Put this in your answer instead.".into());
        }
        let title = [&new.title, &new.name].into_iter().map(|t| t.trim()).find(|t| !t.is_empty());
        let title = title.ok_or("title: Say in a few words what you propose.")?.to_owned();
        let mut item = Draft {
            kind: Kind::Work,
            title,
            text: String::new(),
            jobs: Vec::new(),
            setup: None,
            replaces: None,
            learned: false,
            from_run: self.routine.clone(),
        };
        if !new.task.trim().is_empty() {
            let folders = self.folders();
            let project = folders.iter().find(|f| f.eq_ignore_ascii_case(new.project.trim()));
            let project = project.ok_or_else(|| format!("project: Name one of these folders: {}.", folders.join(", ")))?;
            let mut purpose = item.title.clone();
            while purpose.len() > 96 {
                purpose.pop();
            }
            item.jobs.push(Job {
                purpose,
                task: new.task.trim().into(),
                project: project.clone(),
                agent: String::new(),
                preset: String::new(),
                runner: String::new(),
            });
        } else {
            if new.name.trim().is_empty() || new.request.trim().is_empty() {
                return Err("Give name and request for a new agent, or project and task for a folder.".into());
            }
            let schedule = if new.schedule.is_empty() { "weekly" } else { new.schedule.as_str() };
            if !SCHEDULES.contains(&schedule) {
                return Err(format!("schedule: Use one of {}.", SCHEDULES.join(", ")));
            }
            let on = if schedule == "weekly" && new.on.is_empty() { "mon" } else { new.on.as_str() };
            // No sites, apps, sign-ins or browser. The person can add them by talking about it.
            let plan = json!({"agent":{"name":new.name,"role":new.role,"instructions":new.instructions},
                "routine":{"request":new.request,"schedule":schedule,"time":new.time,"on":on,"hours":new.hours}});
            let setup = setup_args::read(plan).map_err(|e| e.for_model())?;
            if setup.known_agent(&self.db).is_some() {
                return Err(format!("There is an agent named {} already. Propose something else, or put it in your answer.", new.name.trim()));
            }
            let setup = setup.normalize(&self.db, &self.agent).map_err(|e| e.for_model())?;
            if setup.changes_saved(&self.db) {
                return Err("There is a routine with this name already. Choose another name.".into());
            }
            (item.kind, item.setup) = (Kind::Setup, Some(setup));
        }
        self.pending.store(&self.db, item).map_err(str::to_owned)
    }

    /// A notification can show on a locked screen.
    fn notice(&self, title: &str) -> String {
        if self.private {
            return "It proposes something. Open its chat to decide.".into();
        }
        format!("Proposes: {title}. Open its chat to decide.")
    }

    /// Put the card under the answer of the run and tell the person.
    pub(crate) fn publish(&self, cfg: &EvaConfig, message: i64) {
        let title = self.pending.0.lock().ok().and_then(|all| all.first().map(|d| d.title.clone()));
        let Some(title) = title else { return };
        match self.pending.save(&self.db, &self.agent, "", message, NOTICE) {
            Ok(_) => crate::routines::desktop_notice(cfg, &self.routine, &self.notice(&title), &format!("#/chat/{}", self.agent)),
            Err(e) => eprintln!("custom_routines: could not keep the proposal of a run: {e}"),
        }
    }
}

struct Propose {
    it: Proposal,
    folders: Vec<String>,
}

impl Tool for Propose {
    fn name(&self) -> &str {
        "propose"
    }
    fn description(&self) -> &str {
        "Only when this run found something that deserves work of its own beyond your answer, such as a subject to follow for weeks or a change in a project folder. Leaves one proposal under your answer: a new research agent with its routine, or a task for a folder. The person decides with one click. Nothing is made now. Most runs need no proposal."
    }
    fn parameters_schema(&self) -> Value {
        let text = |note: &str| json!({"type":"string","description":note});
        let mut fields = json!({
            "title":text("What you propose, in a few words"),
            "name":text("For a new agent: a short name that says its subject"),
            "role":text("Its job in one line"),
            "instructions":text("How it should work and write"),
            "request":text("What it does on every run. It can search the web and read public pages, nothing else. Name the subject in full, because it does not know this run."),
            "schedule":{"type":"string","enum":SCHEDULES},
            "time":text("HH:MM"),
            "on":text("For weekly: days such as mon,thu, or fri every 2 weeks. For monthly: first mon, 1,15 or last day. For once: a date such as 2026-12-24."),
            "hours":{"type":"integer","minimum":1,"maximum":168,"description":"For every_hours"}});
        if !self.folders.is_empty() {
            fields["project"] = json!({"type":"string","enum":self.folders,"description":"For a folder task instead of an agent"});
            fields["task"] = text("What to do in that folder");
        }
        json!({"type":"object","properties":fields,"required":["title"],"additionalProperties":false})
    }
    // This only keeps a draft in memory until the answer is there.
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn summarize(&self, args: &Value) -> String {
        match args["title"].as_str().filter(|t| t.len() <= 140) {
            Some(title) => format!("Propose: {title}"),
            None => "Propose something".into(),
        }
    }
    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        if ctx.cancel.load(Ordering::Relaxed) {
            return ToolOutput::err("The run was stopped.");
        }
        let title = self.summarize(&args);
        match self.it.stage(args) {
            Ok(()) => ToolOutput::ok("The proposal appears under your answer. Say there in one sentence why you propose it. Do not propose anything else in this run.", title),
            Err(e) => ToolOutput::err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> (tempfile::TempDir, EvaDb, String) {
        let home = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(home.path().join("eva.db")).unwrap();
        db.direct_chat = true;
        let item = Pending::default();
        let args = json!({"title":"Finder","agent":{"name":"Finder"},"routine":{"request":"Look for tenders.","schedule":"daily"}});
        item.stage_setup(&db, "eva", "", args, &Read::default()).unwrap();
        let reply = db.append_message("eva", "assistant", "demo", "Ready").unwrap();
        item.publish(&db, "eva", "", reply.id).unwrap();
        press(&db, "eva", reply.id).unwrap();
        // Nobody sits in front of a run.
        db.direct_chat = false;
        let agent = crate::custom_routines::list_records(&db).unwrap()[0].agent.clone();
        (home, db, agent)
    }

    fn card(db: &EvaDb, agent: &str, message: i64) -> Value {
        review(db, agent, Request::List { message: Some(message) }, &None).unwrap()["items"][0].clone()
    }

    fn press(db: &EvaDb, agent: &str, message: i64) -> Result<Value, String> {
        apply_setup(db, agent, card(db, agent, message)["id"].as_str().unwrap(), &Map::new(), None, &None, 9)
    }

    fn run(db: &EvaDb, id: &str) -> Proposal {
        let routine = crate::custom_routines::list_records(db).unwrap().into_iter().find(|r| r.name == "Finder").unwrap();
        db.open_conn().unwrap().execute(
            "INSERT INTO custom_routine_runs(id,routine_id,started_at,outcome,seq) SELECT ?1,?2,'2026-12-22T08:00:00Z','running',COUNT(*)+1 FROM custom_routine_runs",
            params![id, routine.id]).unwrap();
        Proposal::of(db, id).unwrap()
    }

    fn call(it: &Proposal, args: Value) -> ToolOutput {
        let folder = tempfile::tempdir().unwrap();
        let workspace = eva_harness::Workspace::new(folder.path()).unwrap();
        it.tool().run(args, &ToolContext::new(&workspace, &std::sync::atomic::AtomicBool::new(false)))
    }

    #[test]
    fn a_run_leaves_one_proposal_that_only_the_person_can_accept() {
        let (_home, db, agent) = open();
        let count = || crate::custom_routines::count_records(&db).unwrap();
        let heat = json!({"title":"Follow heat pumps","name":"Heat pump watch","role":"Follows one market",
            "instructions":"Write short.","request":"Search for news on heat pumps.","schedule":"weekly","time":"08:30"});
        let first = run(&db, "one");
        let reply = |text: &str| db.append_message(&agent, "assistant", "demo", text).unwrap().id;
        assert!(!call(&first, heat.clone()).is_error);
        let again = call(&first, heat.clone());
        assert!(again.is_error && again.content.contains("only one"), "{}", again.content);
        let message = reply("Heat pumps are growing.");
        first.publish(&EvaConfig::default(), message);
        assert_eq!(count(), 1, "a proposal makes nothing");
        let shown = card(&db, &agent, message);
        assert_eq!((&shown["draft"]["from_run"], &shown["preview"]["new_agent"]), (&json!("Finder"), &json!(true)));
        assert!(db.list_messages(&agent, 9).unwrap().last().unwrap().notices.iter().any(|n| n.kind == "agent_setup"));

        // What it read in an account does not reach a locked screen.
        assert!(first.notice("Follow heat pumps").contains("Follow heat pumps"));
        assert!(!Proposal { private:true, ..first.clone() }.notice("Follow heat pumps").contains("heat"));

        // The next run waits until the person has decided.
        let second = run(&db, "two");
        assert!(call(&second, heat.clone()).content.contains("still waits"));
        press(&db, &agent, message).unwrap();
        assert_eq!(count(), 2);
        let made = crate::custom_routines::list_records(&db).unwrap().into_iter().find(|r| r.name == "Heat pump watch").unwrap();
        assert!(made.sites.is_empty() && made.plugins.is_empty() && made.schedule.on.as_deref() == Some("mon"));
        assert!(call(&second, heat).content.contains("already"));
    }

    #[test]
    fn a_proposal_cannot_ask_for_sign_ins_apps_or_unknown_folders() {
        let (_home, db, _) = open();
        let it = run(&db, "one");
        for extra in ["sites", "apps", "sign_in", "browser", "folder"] {
            let mut args = json!({"title":"A","name":"New one","request":"Look."});
            args[extra] = json!(["mail.example.com"]);
            assert!(call(&it, args).is_error, "{extra}");
        }
        assert!(call(&it, json!({"title":"Fix it","project":"nowhere","task":"Look."})).content.contains("project"));
        assert!(call(&it, json!({"title":"Only words"})).content.contains("Give name and request"));
        assert!(!it.pending.any());
        assert!(Proposal::of(&db, "no such run").is_none());
    }
}

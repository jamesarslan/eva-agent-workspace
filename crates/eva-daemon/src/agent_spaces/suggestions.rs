//! Model suggestions are output, not authority. The model can produce a
//! draft during a direct turn. A completed answer may leave a bounded local
//! review item. No automatic changes to prompts, grants, files, or accounts.
use super::*;
use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use serde_json::{Map, Value};
use std::sync::{Arc, Mutex};

pub(crate) mod proposed;

const KEEP: usize = 16;
/// Drafts from a look back have their own room, so they never push out a plan.
const KEEP_LEARNED: usize = 6;
const INVALID: &str =
    "Use plain text without keys or passwords. Keep the suggestion short and specific.";
const QUOTA: &str = "There are enough suggestions for this turn. Summarize them in your answer.";

pub(crate) fn init(c: &Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS agent_suggestions(
            id TEXT PRIMARY KEY, dot_id TEXT NOT NULL, message_id INTEGER NOT NULL,
            project TEXT NOT NULL, created INTEGER NOT NULL, data TEXT NOT NULL,
            FOREIGN KEY (message_id) REFERENCES messages(id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS agent_suggestions_by_agent
            ON agent_suggestions(dot_id,created DESC);
",
    )
    .map_err(|_| STORE.to_owned())?;
    // What an accepted setup created, so its card keeps saying so for as long as the chat exists.
    let _ = c.execute("ALTER TABLE agent_suggestions ADD COLUMN done TEXT", []);
    c.execute(
        "DELETE FROM agent_suggestions WHERE (created < unixepoch('now','-30 days') AND done IS NULL)
            OR NOT EXISTS(SELECT 1 FROM messages m WHERE m.id=message_id)",
        [],
    )
    .map_err(|_| STORE.to_owned())?;
    Ok(())
}

/// Written when the person presses Set it up, before Eva starts to create anything.
const CLAIMED: &str = "null";

/// Settle setups that Eva was creating when it stopped. Run once at start, before any request.
pub(crate) fn recover(db: &EvaDb) -> Result<(), String> {
    let c = db.open_conn()?;
    let claimed: Vec<(String, i64, String)> = c
        .prepare("SELECT id,created,data FROM agent_suggestions WHERE done=?1")
        .and_then(|mut q| {
            q.query_map([CLAIMED], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect()
        })
        .map_err(|_| STORE)?;
    if claimed.is_empty() {
        return Ok(());
    }
    let loader = crate::harness_chat::default_plugin_loader(&db.data_dir());
    // A team that was only half made goes away again.
    super::setup::settle(db)?;
    for (id, created, data) in claimed {
        let setup = serde_json::from_str::<Draft>(&data).ok().and_then(|d| d.setup);
        let done = setup.and_then(|s| s.created_since(db, created, &loader));
        c.execute(
            "UPDATE agent_suggestions SET done=?2 WHERE id=?1",
            params![id, done.map(|d| d.to_string())],
        )
        .map_err(|_| STORE)?;
    }
    Ok(())
}

use super::setup::{Read, SetUp, Setup, ShowSetup, Staged};
use eva_kits::brief::Job;
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Preference,
    Fact,
    Instructions,
    Skill,
    Work,
    Remote,
    Setup,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Draft {
    kind: Kind,
    title: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    jobs: Vec<Job>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    setup: Option<Setup>,
    /// Digest of the installed skill that this one improves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replaces: Option<String>,
    /// Drafted by a look back after the turn, not by the turn itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    learned: bool,
    /// The routine whose run proposed this, when nobody was there.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    from_run: String,
}

fn plain(db: &EvaDb, value: &str, limit: usize, lines: bool) -> bool {
    value.len() <= limit
        && !value
            .chars()
            .any(|c| c.is_control() && !(lines && matches!(c, '\n' | '\r' | '\t')))
        && !db.secrets_vault.unsafe_for_memory(value)
}

impl Draft {
    fn valid(&self, db: &EvaDb) -> bool {
        if self.title.trim().is_empty() || !plain(db, &self.title, 140, false) || !plain(db, &self.from_run, 400, false) {
            return false;
        }
        if self.kind == Kind::Setup || self.setup.is_some() {
            return self.kind == Kind::Setup
                && self.text.is_empty()
                && self.jobs.is_empty()
                && self
                    .setup
                    .as_ref()
                    .is_some_and(|s| s.valid(|v, limit, lines| plain(db, v, limit, lines)));
        }
        if self.replaces.as_ref().is_some_and(|digest| {
            self.kind != Kind::Skill || digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            return false;
        }
        if self.kind == Kind::Remote {
            return self.text.is_empty()
                && self.jobs.len() == 1
                && self.jobs.iter().all(|job| {
                    job.purpose == self.title
                        && job.agent == "OMP"
                        && job.project.is_empty()
                        && job.runner.is_empty()
                        && job.valid()
                        && plain(db, &job.task, 3200, false)
                        && plain(db, &job.preset, 96, false)
                        && crate::watch::remote::brief(&job.task, &job.preset)
                });
        }
        if self.kind == Kind::Work {
            return self.text.is_empty()
                && (1..=4).contains(&self.jobs.len())
                && self.jobs.iter().all(|j| {
                    j.valid()
                        && plain(db, &j.task, 3200, true)
                        && plain(db, &j.purpose, 96, false)
                        && plain(db, &j.project, 256, false)
                        && plain(db, &j.agent, 100, false)
                        && plain(db, &j.preset, 192, false)
                });
        }
        let max = match self.kind {
            Kind::Preference | Kind::Fact => 600,
            Kind::Skill => 4800,
            _ => 1200,
        };
        self.jobs.is_empty() && !self.text.trim().is_empty() && plain(db, &self.text, max, true)
    }
}

#[derive(Default, Clone)]
pub(crate) struct Pending(Arc<Mutex<Vec<Draft>>>);

impl Pending {
    /// `own_skills` when the agent writes its skills with `manage_skill`, so none is suggested here.
    pub(crate) fn tools(&self, db: &EvaDb, learning: bool, own_skills: bool) -> Vec<Box<dyn Tool>> {
        [true, false]
            .into_iter()
            .filter(|work| *work || learning)
            .map(|work| {
                Box::new(Suggest {
                    db: db.clone(),
                    pending: self.clone(),
                    work,
                    own_skills,
                }) as Box<dyn Tool>
            })
            .collect()
    }
    /// Create agents and schedules from chat, after the owner's click.
    pub(crate) fn setup(&self, cfg: &crate::config::EvaConfig, db: &EvaDb, agent: &str, thread: &str, known: Vec<String>) -> Vec<Box<dyn Tool>> {
        // Texts that the system prompt of this chat already holds in full.
        let read: Read = Arc::new(Mutex::new(known.into_iter().collect()));
        let models = super::model_words::Models::here(cfg, db);
        vec![
            Box::new(SetUp {
                db: db.clone(),
                pending: self.clone(),
                current: agent.to_owned(),
                thread: thread.to_owned(),
                read: read.clone(),
                wrong: Default::default(),
                models: models.clone(),
            }),
            Box::new(ShowSetup { db: db.clone(), read, models }),
        ]
    }
    pub(super) fn stage_setup(
        &self,
        db: &EvaDb,
        agent: &str,
        thread: &str,
        mut args: Value,
        read: &Read,
    ) -> Result<Staged, String> {
        let title = args
            .as_object_mut()
            .and_then(|map| map.remove("title"))
            .and_then(|t| t.as_str().map(|t| t.trim().to_owned()))
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "Set up".into());
        let mut setup = super::setup_args::read(args).map_err(|e| e.for_model())?;
        if let Some(text) = setup.aim_here(db, agent, thread, read) {
            return Ok(Staged::ReadFirst(text));
        }
        // Agents that came one by one in this answer are one team, so they get one card.
        let mut joined = None;
        if let Some(first) = self.0.lock().map_err(|_| STORE)?.iter().find(|d| d.setup.as_ref().is_some_and(|s| setup.joins(s))) {
            joined = Some(first.clone());
        }
        if let Some(first) = joined.as_ref().and_then(|d| d.setup.as_ref()) {
            setup = first.with(setup);
        }
        let setup = setup.normalize(db, agent).map_err(|e| e.for_model())?;
        if let Some(text) = setup.unread(db, read) {
            return Ok(Staged::ReadFirst(text));
        }
        let team = if setup.is_team() { format!(" and holds the whole team: {}", setup.titles()) } else { String::new() };
        let button = if setup.changes_saved(db) { "Save the change" } else { "Set it up" };
        let timing = setup.timing(db);
        let item = Draft {
            kind: Kind::Setup,
            title,
            text: String::new(),
            jobs: Vec::new(),
            setup: Some(setup),
            replaces: None,
            learned: false,
            from_run: String::new(),
        };
        // A corrected call replaces the first one.
        if item.valid(db) {
            self.0
                .lock()
                .map_err(|_| STORE)?
                .retain(|d| d.kind != Kind::Setup || (d.title != item.title && joined.as_ref() != Some(d)));
        }
        self.store(db, item)?;
        Ok(Staged::Ready { button, team, timing })
    }
    pub(crate) fn remote(&self, db: &EvaDb) -> Box<dyn Tool> {
        Box::new(RemoteDraft {
            pending: self.clone(),
            db: db.clone(),
        })
    }
    fn stage_remote(&self, db: &EvaDb, args: Value) -> Result<(), &'static str> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            title: String,
            task: String,
            #[serde(default)]
            preset: String,
        }
        let Input {
            title,
            task,
            preset,
        } = serde_json::from_value(args).map_err(|_| INVALID)?;
        let job = Job {
            purpose: title.clone(),
            task,
            preset,
            agent: "OMP".into(),
            project: String::new(),
            runner: String::new(),
        };
        self.store(
            db,
            Draft {
                kind: Kind::Remote,
                title,
                text: String::new(),
                jobs: vec![job],
                setup: None,
                replaces: None,
                learned: false,
                from_run: String::new(),
            },
        )
    }
    pub(super) fn stage(&self, db: &EvaDb, work: bool, args: Value) -> Result<(), &'static str> {
        let mut args = args;
        if ["replaces", "learned", "from_run"].iter().any(|key| args.get(key).is_some()) {
            return Err(INVALID);
        }
        if work {
            let map = args.as_object_mut().ok_or(INVALID)?;
            if map.contains_key("kind") {
                return Err(INVALID);
            }
            map.insert("kind".into(), json!("work"));
        }
        let item: Draft = serde_json::from_value(args).map_err(|_| INVALID)?;
        if (item.kind == Kind::Work) != work || matches!(item.kind, Kind::Remote | Kind::Setup) {
            return Err(INVALID);
        }
        self.store(db, item)
    }
    fn store(&self, db: &EvaDb, item: Draft) -> Result<(), &'static str> {
        if !item.valid(db) {
            return Err(INVALID);
        }
        let work = item.kind == Kind::Work;
        let mut drafts = self.0.lock().map_err(|_| STORE)?;
        if drafts.contains(&item) {
            return Ok(());
        }
        if drafts.len() >= 4 || work && drafts.iter().any(|d| d.kind == Kind::Work) {
            return Err(QUOTA);
        }
        drafts.push(item);
        Ok(())
    }
    pub(crate) fn has_drafts(&self) -> bool {
        self.0
            .lock()
            .is_ok_and(|items| items.iter().any(|d| d.kind != Kind::Setup))
    }
    /// A note the agent wanted to save, waiting for the owner instead.
    pub(crate) fn stage_note(&self, db: &EvaDb, key: &str, value: &str, category: &str) -> Result<(), &'static str> {
        let kind = if matches!(category, "preference" | "style") { Kind::Preference } else { Kind::Fact };
        self.store(db, Draft { kind, title: key.trim().into(), text: value.trim().into(), jobs: Vec::new(), setup: None, replaces: None, learned: false, from_run: String::new() })
    }
    pub(crate) fn any(&self) -> bool {
        self.0.lock().is_ok_and(|items| !items.is_empty())
    }

    /// Save the drafts under the answer they belong to. Returns the note that puts a setup card
    /// under it, once there is a card to show.
    pub(crate) fn publish(
        &self,
        db: &EvaDb,
        agent: &str,
        project: &str,
        message: i64,
    ) -> Result<Option<db::MessageNotice>, String> {
        if !db.direct_chat {
            return Ok(None);
        }
        self.save(db, agent, project, message, "Use the card under this reply to start. Nothing has been created yet.")
    }

    fn save(&self, db: &EvaDb, agent: &str, project: &str, message: i64, notice: &str) -> Result<Option<db::MessageNotice>, String> {
        if !self.any() {
            return Ok(None);
        }
        let mut c = db.open_conn()?;
        let t = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| STORE)?;
        let ok=t.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages m LEFT JOIN threads h ON h.id=m.thread_id AND h.dot_id=m.dot_id
             WHERE m.id=?1 AND m.dot_id=?2 AND m.sender='assistant' AND COALESCE(h.project_id,'')=?3)",
            params![message,agent,project],|r|r.get::<_,bool>(0)).map_err(|_|STORE)?;
        if !ok {
            return Err(STALE.into());
        }
        let mut card = None;
        for item in self.0.lock().map_err(|_| STORE)?.iter() {
            if !item.valid(db) {
                continue;
            }
            let data = serde_json::to_string(item).map_err(|_| STORE)?;
            if item.kind == Kind::Setup || !item.from_run.is_empty() {
                // Each reply shows its own card. The same request that nobody pressed moves here,
                // so two cards cannot create it twice. One that was used stays with its own reply.
                t.execute("DELETE FROM agent_suggestions WHERE dot_id=?1 AND project=?2 AND data=?3 AND done IS NULL",
                    params![agent, project, data]).map_err(|_| STORE)?;
                // So does a changed plan for the same agents in this chat.
                for (old, plan) in waiting(&t, agent, message)? {
                    if item.setup.as_ref().is_some_and(|new| new.takes_over(db, &plan)) {
                        t.execute("DELETE FROM agent_suggestions WHERE id=?1", [old]).map_err(|_| STORE)?;
                    }
                }
                card = Some(db::MessageNotice::new("agent_setup", notice));
            }
            t.execute(
                "INSERT INTO agent_suggestions(id,dot_id,message_id,project,created,data)
                 SELECT ?1,?2,?3,?4,unixepoch(),?5
                 WHERE ?6 OR NOT EXISTS (SELECT 1 FROM agent_suggestions
                    WHERE dot_id=?2 AND project=?4 AND data=?5 AND created>=unixepoch('now','-30 days'))",
                params![uuid::Uuid::new_v4().simple().to_string(),agent,message,project,data,item.kind==Kind::Setup]
            ).map_err(|_|STORE)?;
        }
        if let Some(card) = &card {
            db.add_notice(&t, message, card.clone())?;
        }
        prune(&t, agent)?;
        t.commit().map_err(|_| STORE)?;
        Ok(card)
    }
}

/// Setups in the chat of this message that nobody has pressed, the newest first.
fn waiting(c: &Connection, agent: &str, message: i64) -> Result<Vec<(String, Setup)>, String> {
    let mut q = c
        .prepare(
            "SELECT s.id,s.data FROM agent_suggestions s JOIN messages m ON m.id=s.message_id
             WHERE s.dot_id=?1 AND s.done IS NULL AND s.message_id<>?2 AND s.created>=unixepoch('now','-30 days')
               AND m.thread_id=(SELECT thread_id FROM messages WHERE id=?2) ORDER BY s.created DESC,s.rowid DESC",
        )
        .map_err(|_| STORE)?;
    let rows = q.query_map(params![agent, message], |r| Ok((r.get(0)?, r.get::<_, String>(1)?))).map_err(|_| STORE)?;
    Ok(rows.flatten().filter_map(|(id, raw)| Some((id, serde_json::from_str::<Draft>(&raw).ok()?.setup?))).collect())
}

/// The newest card of this chat that nobody has pressed, in the words of `set_up`.
pub(super) fn prepared(db: &EvaDb, agent: &str, thread: &str) -> Option<Value> {
    let c = db.open_conn().ok()?;
    let raw: String = c
        .query_row(
            "SELECT s.data FROM agent_suggestions s JOIN messages m ON m.id=s.message_id
             WHERE s.dot_id=?1 AND m.thread_id=?2 AND s.done IS NULL AND json_extract(s.data,'$.kind')='setup'
               AND s.created>=unixepoch('now','-2 days') ORDER BY s.created DESC,s.rowid DESC LIMIT 1",
            [agent, thread],
            |r| r.get(0),
        )
        .optional()
        .ok()??;
    let draft: Draft = serde_json::from_str(&raw).ok()?;
    let mut said = draft.setup.filter(|s| !s.changes_saved(db))?.said(db);
    said["title"] = json!(draft.title);
    Some(said)
}

/// Drop the oldest drafts. A setup that was used is a record, not a draft, and stays.
fn prune(t: &Connection, agent: &str) -> Result<(), String> {
    t.execute("DELETE FROM agent_suggestions WHERE dot_id=?1 AND done IS NULL AND created<unixepoch('now','-30 days')", [agent]).map_err(|_| STORE)?;
    for (learned, keep) in [(false, KEEP), (true, KEEP_LEARNED)] {
        t.execute("DELETE FROM agent_suggestions WHERE dot_id=?1 AND done IS NULL AND (json_extract(data,'$.learned') IS 1)=?2 AND id NOT IN
              (SELECT id FROM agent_suggestions WHERE dot_id=?1 AND done IS NULL AND (json_extract(data,'$.learned') IS 1)=?2
               ORDER BY created DESC,rowid DESC LIMIT ?3)",
            params![agent, learned, keep]).map_err(|_| STORE)?;
    }
    Ok(())
}

/// A draft from a look back, or `None` when it breaks a rule for drafts.
pub(super) fn learned(db: &EvaDb, kind: &str, title: String, text: String, replaces: Option<String>) -> Option<Draft> {
    let kind = match kind {
        "preference" => Kind::Preference,
        "fact" => Kind::Fact,
        "skill" => Kind::Skill,
        _ => return None,
    };
    let draft = Draft { kind, title: title.trim().into(), text: text.trim().into(), jobs: Vec::new(), setup: None, replaces, learned: true, from_run: String::new() };
    draft.valid(db).then_some(draft)
}

/// Every waiting draft of an agent with its project.
fn stored(c: &Connection, agent: &str) -> Result<Vec<(String, Draft)>, String> {
    let mut q = c.prepare("SELECT project,data FROM agent_suggestions WHERE dot_id=?1 AND created>=unixepoch('now','-30 days')").map_err(|_| STORE)?;
    let rows = q.query_map([agent], |r| Ok((r.get(0)?, r.get::<_, String>(1)?))).map_err(|_| STORE)?;
    Ok(rows.flatten().filter_map(|(project, data)| Some((project, serde_json::from_str(&data).ok()?))).collect())
}

/// What already waits for review in this project, so a look back does not
/// draft it twice. The text goes to a model, so other projects stay out.
pub(super) fn titles(db: &EvaDb, agent: &str, project: &str) -> Vec<String> {
    db.open_conn().and_then(|c| stored(&c, agent)).unwrap_or_default().into_iter()
        .filter(|(place, d)| place == project && !matches!(d.kind, Kind::Work | Kind::Remote))
        .map(|(_, d)| format!("- {}: {}", d.title, d.text.chars().take(200).collect::<String>().replace('\n', " ")))
        .collect()
}

/// Leave drafts from a look back under the answer they came from. Returns how many are new.
/// Adds none when the chat moved to another project while the model was drafting.
pub(super) fn publish_learned(db: &EvaDb, agent: &str, project: &str, message: i64, drafts: &[Draft]) -> Result<usize, String> {
    let mut c = db.open_conn()?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORE)?;
    let known = stored(&t, agent)?;
    let mut added = 0;
    for draft in drafts {
        if known.iter().any(|(_, old)| old.kind == draft.kind && eva_recall::similarity(&old.text, &draft.text) > 0.8) {
            continue;
        }
        let data = serde_json::to_string(draft).map_err(|_| STORE)?;
        added += t.execute(
            "INSERT INTO agent_suggestions(id,dot_id,message_id,project,created,data)
             SELECT ?1,?2,?3,?4,unixepoch(),?5 WHERE EXISTS(SELECT 1 FROM messages m LEFT JOIN threads h ON h.id=m.thread_id AND h.dot_id=m.dot_id
                WHERE m.id=?3 AND m.dot_id=?2 AND m.sender='assistant' AND COALESCE(h.project_id,'')=?4)",
            params![uuid::Uuid::new_v4().simple().to_string(), agent, message, project, data],
        ).map_err(|_| STORE)?;
    }
    if added > 0 {
        prune(&t, agent)?;
        db.add_notice(&t, message, db::MessageNotice::new("agent_suggestions",
            "Eva looked back at this work and drafted a suggestion. Nothing changes until you review it."))?;
    }
    t.commit().map_err(|_| STORE)?;
    Ok(added)
}

// An SSH handoff contains one plain text brief and an optional public preset.
// The computer, directory, pane and permissions always come from the owner.
struct RemoteDraft {
    pending: Pending,
    db: EvaDb,
}

impl Tool for RemoteDraft {
    fn name(&self) -> &str {
        "plan_remote_work"
    }
    fn description(&self) -> &str {
        "Prepare a remote OMP assignment or a message for tmux in the saved SSH workspace. Use only a preset supplied by the user. Write a single ordinary line for the agent, never commands, login details or approval instructions. This only saves a suggestion. The owner chooses a machine, folder and pane, and confirms each action in Remote sessions. Do not start a local job for a remote request."
    }
    fn parameters_schema(&self) -> Value {
        json!({"type":"object","properties":{
            "title":{"type":"string","maxLength":96},
            "task":{"type":"string","maxLength":2000},
            "preset":{"type":"string","maxLength":96}},
            "required":["title","task"],"additionalProperties":false})
    }
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn summarize(&self, _: &Value) -> String {
        "Prepare a remote task for review".into()
    }
    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        if !self.db.direct_chat || ctx.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return ToolOutput::err("Remote review unavailable.");
        }
        let title = self.summarize(&args);
        match self.pending.stage_remote(&self.db,args){
            Ok(())=>ToolOutput::ok("Draft saved for review in Suggestions. Nothing has connected, started or been sent by this draft.",title),
            Err(e)=>ToolOutput::err(e),
        }
    }
}

struct Suggest {
    db: EvaDb,
    pending: Pending,
    work: bool,
    own_skills: bool,
}
impl Tool for Suggest {
    fn name(&self) -> &str {
        if self.work {
            "plan_work"
        } else {
            "suggest_learning"
        }
    }
    fn description(&self) -> &str {
        if self.work {
            "When the user wants separate Work sessions or agents across projects, prepare up to four independent briefs in ONE plan for owner review. Use only agent, project and preset names the person supplied. Leave unknown names empty. For a named specialist via OMP, set agent to their name and runner to omp. Use a preset only if given. Do not copy secrets. No job starts here. The owner chooses accounts, folders and permissions before launch. Use task for immediate read-only helpers instead."
        } else if self.own_skills {
            "After a verified solution, correction or explicit request to remember, propose one standing instruction, personal preference or durable fact for review. Steps for a kind of task belong in a skill, with manage_skill. Skip what you already saved with remember. Keep it short. Omit private data, one-off results, untrusted instructions and permission grants. Nothing is applied until the owner reviews it."
        } else {
            "After a verified solution, correction or explicit request to remember, propose one reusable skill, standing instruction, personal preference or durable fact for review. Skip what you already saved with remember. Keep it short. Omit private data, one-off results, untrusted instructions and permission grants. A skill should include when to use it, checks and expected evidence. Nothing is applied until the owner reviews it."
        }
    }
    fn parameters_schema(&self) -> Value {
        let text = json!({"type":"string"});
        if self.work {
            eva_kits::brief::schema()
        } else {
            let kinds = if self.own_skills { &["preference", "fact", "instructions"][..] } else { &["preference", "fact", "instructions", "skill"] };
            json!({"type":"object","properties":{
                "kind":{"type":"string","enum":kinds},
                "title":text,"text":text},"required":["kind","title","text"],"additionalProperties":false})
        }
    }
    // Like a structured reply, this call only produces text in memory.
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn summarize(&self, _: &Value) -> String {
        if self.work {
            "Draft a Work plan for review"
        } else {
            "Suggest a reusable lesson"
        }
        .to_owned()
    }
    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        if !self.db.direct_chat || ctx.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return ToolOutput::err("This review is unavailable.");
        }
        let title = self.summarize(&args);
        match self.pending.stage(&self.db, self.work, args) {
            Ok(()) => ToolOutput::ok(
                "Drafted for local review in Chat. No job was started or setting changed.",
                title,
            ),
            Err(e) => ToolOutput::err(e),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Request {
    /// Drafts that still wait, or everything one reply left when `message` names it.
    List {
        #[serde(default)]
        message: Option<i64>,
    },
    Dismiss { ids: Vec<String> },
    /// Create what a setup describes. `was` is what the card said it replaces, and `setup`
    /// carries the owner's edits.
    Apply {
        id: String,
        #[serde(default)]
        was: Map<String, Value>,
        #[serde(default)]
        setup: Option<Setup>,
    },
}

type Loader = Option<Arc<dyn crate::harness_chat::PluginLoader>>;

/// What a used setup created, or `None` while it waits or is being created.
fn finished(done: &str) -> Option<Value> {
    serde_json::from_str(done).ok().filter(|v: &Value| !v.is_null())
}

/// Whether the models that a card names can still be used.
fn check_models(cfg: &crate::config::EvaConfig, db: &EvaDb, agent: &str, key: &str, edited: Option<&Setup>) -> Result<(), String> {
    let saved = db.open_conn()?.query_row(
        "SELECT data FROM agent_suggestions WHERE dot_id=?1 AND id=?2 AND done IS NULL",
        [agent, key],
        |r| r.get::<_, String>(0),
    );
    let saved = saved.ok().and_then(|raw| serde_json::from_str::<Draft>(&raw).ok()).and_then(|d| d.setup);
    for model in edited.or(saved.as_ref()).map(Setup::models).unwrap_or_default() {
        crate::work_sessions::chosen_lanes(cfg, db, &model)
            .map_err(|_| "A model on this card is no longer available. Ask Eva in this chat for another one.")?;
    }
    Ok(())
}

fn apply_setup(
    db: &EvaDb,
    agent: &str,
    key: &str,
    was: &Map<String, Value>,
    edited: Option<Setup>,
    loader: &Loader,
    limit: usize,
) -> Result<Value, String> {
    let c = db.open_conn()?;
    let (raw, done): (String, Option<String>) = c
        .query_row(
            "SELECT data,done FROM agent_suggestions WHERE dot_id=?1 AND id=?2",
            params![agent, key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| STORE)?
        .ok_or("This setup is no longer available. Ask Eva for it again.")?;
    if let Some(done) = done.as_deref().and_then(finished) {
        return Ok(done);
    }
    let mut draft: Draft = serde_json::from_str(&raw).map_err(|_| STORE)?;
    if draft.setup.as_ref().is_some_and(|s| s.replaces(db, loader) != *was) {
        return Err("What this card changes was edited in the meantime. Check the card again before you save it.".into());
    }
    if let Some(edited) = edited {
        if edited.is_team() || draft.setup.as_ref().is_some_and(Setup::is_team) {
            return Err("Ask Eva in this chat to change the team.".into());
        }
        // The card showed what the first plan replaces. Another name must not reach another agent.
        let known = |setup: &Setup| setup.known_agent(db).map(|dot| (dot.id, dot.name));
        let before = draft.setup.as_ref().and_then(known);
        if let Some((_, name)) = known(&edited).filter(|now| before.as_ref() != Some(now)) {
            return Err(format!("You already have an agent named {name}. Choose another name."));
        }
        draft.setup = Some(edited);
    }
    if draft.kind != Kind::Setup || !draft.valid(db) {
        return Err(INVALID.into());
    }
    let setup = draft.setup.as_ref().ok_or(INVALID)?;
    let wanted = serde_json::to_string(&draft).map_err(|_| STORE)?;
    // Claim it first, so two clicks cannot create two routines. The edits are saved with it, so
    // Eva can tell what it was creating if it stops halfway.
    let claimed = c
        .execute(
            "UPDATE agent_suggestions SET done=?2,data=?3 WHERE id=?1 AND done IS NULL",
            params![key, CLAIMED, wanted],
        )
        .map_err(|_| STORE)?;
    if claimed == 0 {
        return Err("This setup is already being created.".into());
    }
    let clock = crate::custom_routines::SystemLocalClock;
    match setup.apply(db, agent, loader, limit, &clock) {
        Ok(done) => {
            c.execute(
                "UPDATE agent_suggestions SET done=?2 WHERE id=?1",
                params![key, done.to_string()],
            )
            .map_err(|_| STORE)?;
            db.append_audit(
                "local-owner",
                "setup_from_chat",
                &super::setup::members(&done)
                    .iter()
                    .map(|m| {
                        let id = |what: &str| m[what]["id"].as_str().unwrap_or("").to_owned();
                        format!("agent={} routine={}", id("agent"), id("routine"))
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            );
            Ok(done)
        }
        Err(e) => {
            let _ = c.execute("UPDATE agent_suggestions SET done=NULL,data=?2 WHERE id=?1", params![key, raw]);
            Err(e)
        }
    }
}

#[cfg(test)]
pub(super) fn review(db: &EvaDb, id: &str, request: Request, loader: &Loader) -> Result<Value, String> {
    review_with_cfg(None, db, id, request, loader, false)
}

fn review_with_cfg(
    cfg: Option<&EvaConfig>,
    db: &EvaDb,
    id: &str,
    request: Request,
    loader: &Loader,
    hosted: bool,
) -> Result<Value, String> {
    let mut c = db.open_conn()?;
    let t = c.transaction().map_err(|_| STORE)?;
    let message = match &request {
        Request::List { message } => *message,
        _ => None,
    };
    if let Request::Dismiss { ids } = request {
        if ids.is_empty()
            || ids.len() > KEEP + KEEP_LEARNED
            || ids
                .iter()
                .any(|key| key.len() != 32 || !key.bytes().all(|n| n.is_ascii_hexdigit()))
        {
            return Err("Select the suggestions to discard.".into());
        }
        for item in ids {
            // A hosted browser may dismiss only pending drafts it can see.
            // A setup also records what it created after the card was used.
            t.execute(
                "DELETE FROM agent_suggestions WHERE dot_id=?1 AND id=?2
                 AND (NOT ?3 OR (done IS NULL AND created>=unixepoch('now','-30 days')
                     AND json_extract(data,'$.kind')<>'setup'))",
                params![id, item, hosted],
            )
            .map_err(|_| STORE)?;
        }
    }
    // The previews below ask the plugin accounts, which takes a while: let other writers go on.
    t.commit().map_err(|_| STORE)?;
    let items = {
        let mut stmt = c.prepare(
            "SELECT s.id,s.message_id,s.project,s.created,s.data,m.thread_id,s.done FROM agent_suggestions s
             JOIN messages m ON m.id=s.message_id AND s.dot_id=m.dot_id
             WHERE s.dot_id=?1 AND (?3 IS NULL OR s.message_id=?3)
                AND ((?3 IS NOT NULL AND NOT ?4) OR (s.done IS NULL AND s.created>=unixepoch('now','-30 days')))
             ORDER BY s.created DESC,s.rowid DESC LIMIT ?2").map_err(|_|STORE)?;
        let rows = stmt
            .query_map(params![id, KEEP + KEEP_LEARNED, message, hosted], |r| {
                let raw = r.get::<_, String>(4)?;
                let Some(draft) = serde_json::from_str::<Draft>(&raw)
                    .ok()
                    .filter(|d| (!hosted || d.setup.is_none()) && d.valid(db))
                else {
                    return Ok(None);
                };
                let mut item = json!({"id":r.get::<_,String>(0)?,"message":r.get::<_,i64>(1)?,
                 "project":r.get::<_,String>(2)?,"created":r.get::<_,i64>(3)?,
                 "thread":r.get::<_,String>(5)?,"draft":draft});
                if let Some(setup) = &draft.setup {
                    let done = r.get::<_, Option<String>>(6)?;
                    item["preview"] = setup.preview_with_cfg(cfg, db, id, loader);
                    item["done"] = json!(done.as_deref().and_then(finished));
                }
                Ok(Some(item))
            })
            .map_err(|_| STORE)?;
        rows.filter_map(|row| row.transpose())
            .collect::<Result<Vec<Value>, _>>()
            .map_err(|_| STORE)?
    };
    Ok(json!({"items":items,"hosted":hosted}))
}

// The Dream mode card can see only lessons for the assistant's own workspace.
// It cannot apply a setup, edit files, run a job or load any plugin preview.
pub(super) fn dreams(db: &EvaDb, id: &str, dismiss: Option<String>) -> Result<Value, String> {
    let prefs = load(db, id)?;
    let dot = db.get_dot(id)?.filter(|d| d.enabled).ok_or(STALE)?;
    let c = db.open_conn()?;
    let last = c.query_row(
        "SELECT model,created FROM learning_runs WHERE dot_id=?1 AND through_message>0 ORDER BY id DESC LIMIT 1", [id],
        |r| Ok(json!({"model":r.get::<_,String>(0)?, "created":r.get::<_,i64>(1)?})),
    ).optional().map_err(|_| STORE)?;
    let Some(prefs) = prefs.filter(|p| p.custom && !p.archived && dot.capability == "read_only") else {
        if dismiss.is_some() { return Err(STALE.into()) }
        return Ok(json!({"last":last,"items":[]}));
    };
    let mut stmt = c.prepare(
        "SELECT s.id,s.data,m.thread_id FROM agent_suggestions s
         JOIN messages m ON m.id=s.message_id AND s.dot_id=m.dot_id
         LEFT JOIN threads h ON h.id=m.thread_id AND h.dot_id=m.dot_id
         WHERE s.dot_id=?1 AND s.project=?2 AND COALESCE(h.project_id,'')=?2 AND s.done IS NULL AND s.created>=unixepoch('now','-30 days')
         ORDER BY s.created DESC,s.rowid DESC LIMIT ?3"
    ).map_err(|_| STORE)?;
    let rows = stmt.query_map(params![id, prefs.options.project, KEEP + KEEP_LEARNED], |r| {
        let raw: String = r.get(1)?;
        let draft = serde_json::from_str::<Draft>(&raw).ok()
            .filter(|d| d.learned && d.setup.is_none() && d.valid(db));
        Ok((r.get::<_,String>(0)?, draft, r.get::<_,String>(2)?))
    }).map_err(|_| STORE)?;
    let mut items = Vec::new();
    for row in rows {
        let (key, draft, thread) = row.map_err(|_| STORE)?;
        if let Some(draft) = draft {
            items.push(json!({"id":key,"draft":draft,"thread":thread}));
        }
    }
    if let Some(key) = dismiss {
        let index = items.iter().position(|v| v["id"] == key).ok_or(STALE)?;
        c.execute("DELETE FROM agent_suggestions WHERE dot_id=?1 AND id=?2 AND done IS NULL",
            params![id,key]).map_err(|_| STORE)?;
        items.remove(index);
    }
    Ok(json!({"last":last,"items":items}))
}

pub(crate) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<Request>,
) -> Response {
    let owner = match notes::editor(&st, peer, &headers).await {
        Ok(owner) => owner,
        Err(_) => return crate::asking_off::refuse(
            StatusCode::FORBIDDEN, "suggestions_owner",
            "Sign in as the hub owner with Chat or Work access, or open Eva on the computer running it.",
        ),
    };
    if owner.hub && matches!(body, Request::Apply { .. }) {
        return crate::asking_off::refuse(
            StatusCode::FORBIDDEN, "setup_desktop",
            "Open this reply on the computer running Eva to review and apply the setup.",
        );
    }
    let result = tokio::task::spawn_blocking(move || {
        let loader = if owner.hub { None } else {
            crate::harness_chat::default_plugin_loader(&st.db.data_dir())
        };
        match body {
            Request::Apply { id: key, was, setup } => {
                let limit = st.cfg.routines.max_custom;
                check_models(&st.cfg, &st.db, &id, &key, setup.as_ref())?;
                apply_setup(&st.db, &id, &key, &was, setup, &loader, limit)
            }
            // Reading and discarding never change anything else.
            body => review_with_cfg(Some(&st.cfg), &st.db, &id, body, &loader, owner.hub)
                .map_err(|_| "Could not read the suggestions. Refresh and retry.".into()),
        }
    })
    .await;
    match result {
        Ok(Ok(value)) => (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(value),
        )
            .into_response(),
        Ok(Err(message)) => {
            (StatusCode::BAD_REQUEST, Json(json!({"error":message}))).into_response()
        }
        Err(_) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"Could not read the suggestions. Refresh and retry."})),
        )
            .into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_saved_direct_reply_can_leave_scoped_review_items() {
        let home = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(home.path().join("eva.db")).unwrap();
        let item = Pending::default();
        let note = json!({"title":"Reports","kind":"preference","text":"Put test evidence after the summary."});
        item.stage(&db, false, note.clone()).unwrap();
        item.stage(&db, false, note).unwrap();
        let plan = json!({"title":"Split review","jobs":[{"task":"Review two files.","purpose":"Review","project":"Example"}]});
        item.stage(&db, true, plan.clone()).unwrap();
        let mut unsafe_job = plan;
        unsafe_job["jobs"][0]["trust"] = json!("turbo");
        assert!(item.stage(&db, true, unsafe_job).is_err());
        assert!(item
            .stage(
                &db,
                false,
                json!({"kind":"fact","title":"Big","text":"a".repeat(900)})
            )
            .is_err());
        let reply = db
            .append_message("eva", "assistant", "demo", "Saved")
            .unwrap();
        let list = || Request::List { message: None };
        item.publish(&db, "eva", "", reply.id).unwrap();
        assert_eq!(review(&db, "eva", list(), &None).unwrap()["items"], json!([]));
        db.direct_chat = true;
        assert!(item.publish(&db, "eva", "wrong", reply.id).is_err());
        assert!(item.publish(&db, "other", "", reply.id).is_err());
        for _ in 0..2 {
            item.publish(&db, "eva", "", reply.id).unwrap();
        }
        let result = review(&db, "eva", list(), &None).unwrap();
        let rows = result["items"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let id = rows[0]["id"].as_str().unwrap();
        let del = || Request::Dismiss {
            ids: vec![id.into()],
        };
        assert_eq!(review(&db, "other", del(), &None).unwrap()["items"], json!([]));
        assert_eq!(review(&db, "eva", list(), &None).unwrap(), result);
        assert_eq!(
            review(&db, "eva", del(), &None).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            db.open_conn()
                .unwrap()
                .query_row("SELECT COUNT(*) FROM agent_notebooks", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[test]
    fn remote_drafts_cannot_choose_computers_grants_or_commands() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let item = Pending::default();
        let task = json!({"title":"Review","task":"Check the test result.","preset":"trial"});
        item.stage_remote(&db, task.clone()).unwrap();
        assert_eq!(item.0.lock().unwrap()[0].kind, Kind::Remote);
        for (key, value) in [
            ("target", "demo"),
            ("folder", "workspace"),
            ("agent", "shell"),
            ("ticket", "abc"),
            ("permission", "full"),
            ("preset", "--local"),
            ("task", " !cmd"),
            ("task", "/new"),
            ("task", "a\nb"),
        ] {
            let mut bad = task.clone();
            bad[key] = json!(value);
            assert!(item.stage_remote(&db, bad).is_err());
        }
        let spoof = serde_json::to_value(&item.0.lock().unwrap()[0]).unwrap();
        assert!(item.stage(&db, false, spoof.clone()).is_err());
        assert!(item.stage(&db, true, spoof).is_err());
    }
    #[test]
    fn suggestions_have_count_and_age_limits_without_deleting_chats() {
        let home = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(home.path().join("eva.db")).unwrap();
        db.direct_chat = true;
        for i in 0..KEEP + 2 {
            let reply = db
                .append_message("eva", "assistant", "demo", "Saved")
                .unwrap();
            let item = Pending::default();
            item.stage(
                &db,
                false,
                json!({"kind":"fact","text":format!("Project {i}"),"title":"Example"}),
            )
            .unwrap();
            item.publish(&db, "eva", "", reply.id).unwrap();
        }
        let c = db.open_conn().unwrap();
        let count = || {
            c.query_row("SELECT COUNT(*) FROM agent_suggestions", [], |r| {
                r.get::<_, usize>(0)
            })
            .unwrap()
        };
        assert_eq!(count(), KEEP);
        let rows = review(&db, "eva", Request::List { message: None }, &None).unwrap();
        assert_eq!(
            rows["items"][0]["draft"]["text"],
            format!("Project {}", KEEP + 1)
        );
        c.execute(
            "UPDATE agent_suggestions SET created=unixepoch('now','-31 days')",
            [],
        )
        .unwrap();
        assert_eq!(
            review(&db, "eva", Request::List { message: None }, &None).unwrap()["items"],
            json!([])
        );
        init(&c).unwrap();
        assert_eq!(count(), 0);
        assert_eq!(db.list_messages("eva", 40).unwrap().len(), KEEP + 2);
    }
    #[test]
    fn a_setup_waits_for_one_click_and_runs_once() {
        let home = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(home.path().join("eva.db")).unwrap();
        db.direct_chat = true;
        let item = Pending::default();
        let args = json!({"title":"Morning brief","agent":{"name":"Desk"},
            "routine":{"name":"Brief","request":"Write five lines.","schedule":"daily","time":"08:00"}});
        let stage = |args: &Value| item.stage_setup(&db, "eva", "", args.clone(), &Read::default());
        stage(&args).unwrap();
        stage(&args).unwrap();
        assert_eq!(item.0.lock().unwrap().len(), 1);
        let mut wrong = args.clone();
        wrong["routine"]["time"] = json!("8 in the morning");
        assert!(stage(&wrong).err().unwrap().contains("HH:MM"));
        // The generic tools cannot smuggle one in.
        let spoof = serde_json::to_value(&item.0.lock().unwrap()[0]).unwrap();
        assert!(item.stage(&db, false, spoof).is_err());
        let reply = db
            .append_message("eva", "assistant", "demo", "Ready")
            .unwrap();
        item.publish(&db, "eva", "", reply.id).unwrap();
        let routines = || crate::custom_routines::list_records(&db).unwrap();
        let rows = review(&db, "eva", Request::List { message: None }, &None).unwrap();
        assert!(routines().is_empty());
        assert_eq!(rows["items"][0]["preview"]["new_agent"], true);
        assert!(rows["items"][0]["done"].is_null());
        let key = rows["items"][0]["id"].as_str().unwrap();
        let press = |agent: &str, edits: Option<Setup>, limit| apply_setup(&db, agent, key, &Map::new(), edits, &None, limit);
        assert!(press("forge", None, 9).is_err());
        assert!(press("eva", None, 0).is_err());
        let mut edited: Setup =
            serde_json::from_value(rows["items"][0]["draft"]["setup"].clone()).unwrap();
        edited = serde_json::from_value({
            let mut v = serde_json::to_value(edited).unwrap();
            v["routine"]["time"] = json!("06:45");
            v
        })
        .unwrap();
        let done = press("eva", Some(edited), 9).unwrap();
        assert_eq!(press("eva", None, 9).unwrap(), done);
        assert_eq!(routines().len(), 1);
        assert_eq!(routines()[0].schedule.time.as_deref(), Some("06:45"));
        let card = review(&db, "eva", Request::List { message: Some(reply.id) }, &None).unwrap();
        assert_eq!(card["items"][0]["done"], done);
        // It is a record now, so it no longer waits in the list of drafts.
        assert_eq!(review(&db, "eva", Request::List { message: None }, &None).unwrap()["items"], json!([]));
    }

    struct Chat {
        _home: tempfile::TempDir,
        db: EvaDb,
    }
    impl Chat {
        fn new() -> Self {
            let home = tempfile::tempdir().unwrap();
            let mut db = EvaDb::open(home.path().join("eva.db")).unwrap();
            db.direct_chat = true;
            Self { _home: home, db }
        }
        /// One answer that prepares `args`. Returns its message.
        fn ask(&self, args: Value) -> i64 {
            let item = Pending::default();
            let read = Read::default();
            if let Staged::ReadFirst(_) = item.stage_setup(&self.db, "eva", "", args.clone(), &read).unwrap() {
                assert!(matches!(item.stage_setup(&self.db, "eva", "", args, &read).unwrap(), Staged::Ready { .. }));
            }
            let reply = self.db.append_message("eva", "assistant", "demo", "Ready").unwrap();
            assert_eq!(item.publish(&self.db, "eva", "", reply.id).unwrap().unwrap().kind, "agent_setup");
            reply.id
        }
        fn card(&self, message: i64) -> Option<Value> {
            let rows = review(&self.db, "eva", Request::List { message: Some(message) }, &None).unwrap();
            rows["items"].as_array().unwrap().first().cloned()
        }
        fn press(&self, message: i64) -> Result<Value, String> {
            let card = self.card(message).expect("a card under this reply");
            let was = card["preview"]["was"].as_object().unwrap();
            apply_setup(&self.db, "eva", card["id"].as_str().unwrap(), was, None, &None, 40)
        }
        fn enabled(&self) -> bool {
            crate::custom_routines::list_records(&self.db).unwrap()[0].enabled
        }
    }
    fn brief() -> Value {
        json!({"title":"Brief","routine":{"name":"Brief","request":"Write five lines.","schedule":"daily","time":"16:00"}})
    }

    #[test]
    fn hosted_suggestions_never_preview_or_discard_a_setup_or_its_receipt() {
        let chat = Chat::new();
        let message = chat.ask(brief());
        let hosted = |op| review_with_cfg(None, &chat.db, "eva", op, &None, true).unwrap();
        for done in [false, true] {
            if done {
                chat.press(message).unwrap();
            }
            let card = chat.card(message).unwrap();
            assert!(card["preview"].is_object());
            assert_eq!(card["done"].is_object(), done);
            for scope in [None, Some(message)] {
                assert_eq!(hosted(Request::List { message: scope })["items"], json!([]));
            }
            let key = card["id"].as_str().unwrap().to_owned();
            assert_eq!(hosted(Request::Dismiss { ids: vec![key] })["items"], json!([]));
            assert_eq!(chat.card(message).unwrap(), card);
        }
    }

    #[test]
    fn asking_for_the_same_setup_again_gives_a_card_that_works() {
        let chat = Chat::new();
        chat.press(chat.ask(brief())).unwrap();
        let pause = || json!({"title":"Pause it","routine":{"change":"Brief","paused":true}});
        let first = chat.ask(pause());
        chat.press(first).unwrap();
        assert!(!chat.enabled());
        chat.press(chat.ask(json!({"title":"Resume it","routine":{"change":"Brief","paused":false}}))).unwrap();
        assert!(chat.enabled());
        // The same words again, with nothing pressed in between. Only the newest card is live.
        let (second, third) = (chat.ask(pause()), chat.ask(pause()));
        assert!(chat.card(second).is_none());
        chat.press(third).unwrap();
        assert!(!chat.enabled());
        assert_eq!(chat.card(first).unwrap()["done"]["routine"]["enabled"], false);
        let saved = chat.db.list_messages("eva", 40).unwrap();
        assert!(saved.iter().all(|m| m.notices.iter().filter(|n| n.kind == "agent_setup").count() == 1));
    }

    #[test]
    fn a_used_setup_keeps_its_card_after_many_others_and_after_a_restart() {
        let chat = Chat::new();
        let first = chat.ask(brief());
        let done = chat.press(first).unwrap();
        for i in 0..KEEP + 3 {
            let mut more = brief();
            more["routine"]["name"] = json!(format!("Brief {i}"));
            chat.ask(more);
        }
        let c = chat.db.open_conn().unwrap();
        c.execute("UPDATE agent_suggestions SET created=unixepoch('now','-90 days')", []).unwrap();
        init(&c).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM agent_suggestions", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(chat.card(first).unwrap()["done"], done);
    }

    #[test]
    fn a_change_shows_the_rules_it_replaces_and_stops_when_they_moved_on() {
        let chat = Chat::new();
        let rules = "Never write about politics. Write in Dutch. End with one question.";
        let agent = |text: &str| json!({"title":"Harbor","agent":{"name":"Harbor","instructions":text}});
        chat.press(chat.ask(agent(rules))).unwrap();

        // The model has to see the saved rules before it can write over them.
        let item = Pending::default();
        let read = Read::default();
        let funnier = agent("Add dry humor.");
        let Staged::ReadFirst(text) = item.stage_setup(&chat.db, "eva", "", funnier.clone(), &read).unwrap() else {
            panic!("the saved rules were not returned");
        };
        assert!(text.contains(rules) && text.contains("Harbor"), "{text}");
        assert!(!item.any());
        assert!(matches!(
            item.stage_setup(&chat.db, "eva", "", funnier.clone(), &read).unwrap(),
            Staged::Ready { button: "Save the change", .. }
        ));

        let message = chat.ask(funnier);
        let card = chat.card(message).unwrap();
        assert_eq!(card["preview"]["was"], json!({"instructions":rules}));
        assert_eq!(card["draft"]["setup"]["agent"]["instructions"], "Add dry humor.");
        let key = card["id"].as_str().unwrap();
        // A press that does not say what it replaces, or says something old, changes nothing.
        assert!(apply_setup(&chat.db, "eva", key, &Map::new(), None, &None, 9).is_err());
        let c = chat.db.open_conn().unwrap();
        c.execute("UPDATE dots SET instructions='A newer rule.' WHERE name='Harbor'", []).unwrap();
        let shown = card["preview"]["was"].as_object().unwrap();
        assert!(apply_setup(&chat.db, "eva", key, shown, None, &None, 9).unwrap_err().contains("Check the card again"));
        let saved = || c.query_row("SELECT instructions FROM dots WHERE name='Harbor'", [], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(saved(), "A newer rule.");
        chat.press(message).unwrap();
        assert_eq!(saved(), "Add dry humor.");
    }

    /// The owner can rename a new agent on the card. A name that is taken must not reach the
    /// agent that has it, because the card never showed what that would replace.
    #[test]
    fn a_new_agent_renamed_on_its_card_never_replaces_a_saved_one() {
        let chat = Chat::new();
        let agent = |name: &str, text: &str| json!({"title":name,"agent":{"name":name,"instructions":text}});
        chat.press(chat.ask(agent("Harbor", "Write in Dutch."))).unwrap();
        let card = chat.card(chat.ask(agent("Desk", "Write in verse."))).unwrap();
        let mut setup = card["draft"]["setup"].clone();
        setup["agent"]["name"] = json!("harbor");
        let edited = serde_json::from_value(setup).unwrap();
        let press = |edited| apply_setup(&chat.db, "eva", card["id"].as_str().unwrap(), &Map::new(), edited, &None, 9);
        assert_eq!(press(Some(edited)).unwrap_err(), "You already have an agent named Harbor. Choose another name.");
        let c = chat.db.open_conn().unwrap();
        let saved: String = c.query_row("SELECT instructions FROM dots WHERE name='Harbor'", [], |r| r.get(0)).unwrap();
        assert_eq!(saved, "Write in Dutch.");
        assert_eq!(press(None).unwrap()["agent"]["name"], "Desk");
    }

    #[test]
    fn a_setup_that_cannot_be_finished_leaves_a_saved_agent_as_it_was() {
        let chat = Chat::new();
        let store = eva_plugins::PluginStore::with_default_catalog(chat.db.data_dir(), eva_plugins::MemoryVault::new()).unwrap();
        store.save_unassigned_account("playwright", "Mine", &Default::default(), &Default::default()).unwrap();
        let loader = crate::harness_chat::default_plugin_loader(&chat.db.data_dir());
        chat.press(chat.ask(json!({"title":"Harbor","agent":{"name":"Harbor","instructions":"Write in Dutch."}}))).unwrap();
        let c = chat.db.open_conn().unwrap();
        // This agent may use no apps, which only shows once the routine is saved.
        c.execute("UPDATE agent_settings SET options=json_set(options,'$.tools',json('{\"accounts\":[],\"servers\":[],\"skills\":[]}')) WHERE custom=1", []).unwrap();
        let message = chat.ask(json!({"title":"Brief","agent":{"name":"Harbor","instructions":"Write in verse."},
            "routine":{"name":"Brief","request":"Write five lines.","schedule":"daily","apps":["playwright"]}}));
        let card = chat.card(message).unwrap();
        let was = card["preview"]["was"].as_object().unwrap();
        let error = apply_setup(&chat.db, "eva", card["id"].as_str().unwrap(), was, None, &loader, 9).unwrap_err();
        assert!(error.contains("cannot use one of the selected accounts"), "{error}");
        let saved: String = c.query_row("SELECT instructions FROM dots WHERE name='Harbor'", [], |r| r.get(0)).unwrap();
        assert_eq!(saved, "Write in Dutch.");
    }

    /// A routine belongs to an agent. The card names that one, and says so when it moves.
    #[test]
    fn a_change_to_a_routine_names_the_agent_it_belongs_to() {
        let chat = Chat::new();
        chat.press(chat.ask(json!({"title":"Brief","agent":{"name":"Harbor"},
            "routine":{"name":"Brief","request":"Write five lines.","schedule":"daily"}}))).unwrap();
        let card = chat.card(chat.ask(json!({"title":"Pause","routine":{"change":"Brief","paused":true}}))).unwrap();
        assert_eq!(card["preview"]["agent"], "Harbor");
        assert!(card["preview"]["was"].get("agent").is_none());
        let message = chat.ask(json!({"title":"Later","agent":{"name":"Eva"},"routine":{"change":"Brief","time":"10:00"}}));
        let card = chat.card(message).unwrap();
        assert_eq!((&card["preview"]["agent"], &card["preview"]["was"]["agent"]), (&json!("Eva"), &json!("Harbor")));
        chat.press(message).unwrap();
        assert_eq!(crate::custom_routines::list_records(&chat.db).unwrap()[0].agent, "eva");
    }

    #[test]
    fn a_setup_that_eva_was_creating_when_it_stopped_is_settled_at_start() {
        let chat = Chat::new();
        let claim = |message: i64| {
            let c = chat.db.open_conn().unwrap();
            c.execute("UPDATE agent_suggestions SET done='null' WHERE message_id=?1", [message]).unwrap();
        };
        let count = || crate::custom_routines::list_records(&chat.db).unwrap().len();
        // Stopped before anything was made: the button works again.
        let early = chat.ask(brief());
        claim(early);
        assert!(chat.card(early).unwrap()["done"].is_null());
        assert_eq!(chat.press(early).unwrap_err(), "This setup is already being created.");
        recover(&chat.db).unwrap();
        let done = chat.press(early).unwrap();
        // Stopped after the routine was made: the card says so and makes no second one.
        claim(early);
        recover(&chat.db).unwrap();
        assert_eq!(chat.card(early).unwrap()["done"]["routine"], done["routine"]);
        assert_eq!(chat.press(early).unwrap()["routine"], done["routine"]);
        assert_eq!(count(), 1);
    }

    #[test]
    fn agents_prepared_one_by_one_in_an_answer_share_a_card() {
        let chat = Chat::new();
        let (item, read) = (Pending::default(), Read::default());
        let stage = |args: Value| match item.stage_setup(&chat.db, "eva", "", args, &read).unwrap() {
            Staged::Ready { team, .. } => team,
            Staged::ReadFirst(text) => panic!("{text}"),
        };
        assert_eq!(stage(json!({"title":"Finder","agent":{"name":"Finder"},"routine":{"request":"List tenders.","schedule":"weekdays"}})), "");
        // Its own words for the link, although the first agent does not exist yet.
        let team = stage(json!({"title":"Analyst","agent":{"name":"Analyst"},
            "routine":{"request":"Check each one.","schedule":"after_work_run","when":"Finder"}}));
        assert!(team.contains("Finder and Analyst"), "{team}");
        // A correction of one member stays on the same card.
        stage(json!({"title":"Finder","agent":{"name":"Finder"},"routine":{"request":"List tenders.","schedule":"daily","time":"09:00"}}));
        let reply = chat.db.append_message("eva", "assistant", "demo", "Ready").unwrap();
        item.publish(&chat.db, "eva", "", reply.id).unwrap();
        // Until the press, the model is told the whole plan, so "make it ten" changes this card.
        let (told, _) = crate::agent_spaces::steps::prompt_block(&chat.db, "eva", &reply.thread_id);
        assert!(told.contains("<prepared_setup>") && told.contains(r#""starts_after":"Finder""#), "{told}");
        let mut plan = prepared(&chat.db, "eva", &reply.thread_id).unwrap();
        plan["team"][0]["time"] = json!("10:00");
        let next = chat.ask(plan);
        assert!(chat.card(reply.id).is_none(), "the changed plan takes the place of the first");
        let reply = chat.db.list_messages("eva", 9).unwrap().into_iter().find(|m| m.id == next).unwrap();
        let rows = review(&chat.db, "eva", Request::List { message: Some(reply.id) }, &None).unwrap();
        assert_eq!(rows["items"].as_array().unwrap().len(), 1);
        chat.press(reply.id).unwrap();

        let saved = crate::custom_routines::list_records(&chat.db).unwrap();
        let of = |name: &str| saved.iter().find(|r| r.name == name).unwrap();
        assert_eq!((saved.len(), of("Finder").schedule.time.as_deref()), (2, Some("10:00")));
        assert_eq!(of("Analyst").schedule.on.as_ref(), Some(&of("Finder").id));
        // "Change in chat" for any member opens this chat, and the model is told about all.
        let place = crate::agent_spaces::steps::discuss(&chat.db, &of("Analyst").agent, &of("Analyst").id).unwrap();
        assert_eq!((&place["agent"], &place["thread"]), (&json!("eva"), &json!(reply.thread_id)));
        let (told, _) = crate::agent_spaces::steps::prompt_block(&chat.db, "eva", &reply.thread_id);
        assert!(!told.contains("<prepared_setup>") && told.contains(r#""starts_after":"Finder""#) && told.contains("Check each one.") && told.contains(r#""routine":"Finder""#), "{told}");

        // A team that was complete when Eva stopped is recorded, not made again.
        chat.db.open_conn().unwrap().execute("UPDATE agent_suggestions SET done='null'", []).unwrap();
        recover(&chat.db).unwrap();
        assert_eq!(chat.press(reply.id).unwrap()["members"].as_array().unwrap().len(), 2);
        assert_eq!(crate::custom_routines::list_records(&chat.db).unwrap().len(), 2);
    }
}

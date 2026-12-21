//! Model suggestions are output, not authority. The model can produce a
//! draft during a direct turn. A completed answer may leave a bounded local
//! review item. No automatic changes to prompts, grants, files, or accounts.
use super::*;
use eva_harness::{Tool, ToolContext, ToolKind, ToolOutput};
use serde_json::Value;
use std::sync::{Arc, Mutex};

const KEEP: usize = 16;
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
        DELETE FROM agent_suggestions WHERE created < unixepoch('now','-30 days')
            OR NOT EXISTS(SELECT 1 FROM messages m WHERE m.id=message_id);",
    )
    .map_err(|_| STORE.to_owned())
}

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
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Draft {
    kind: Kind,
    title: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    jobs: Vec<Job>,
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
        if self.title.trim().is_empty() || !plain(db, &self.title, 140, false) {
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
    pub(crate) fn tools(&self, db: &EvaDb, learning: bool) -> Vec<Box<dyn Tool>> {
        [true, false]
            .into_iter()
            .filter(|work| *work || learning)
            .map(|work| {
                Box::new(Suggest {
                    db: db.clone(),
                    pending: self.clone(),
                    work,
                }) as Box<dyn Tool>
            })
            .collect()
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
            },
        )
    }
    fn stage(&self, db: &EvaDb, work: bool, args: Value) -> Result<(), &'static str> {
        let mut args = args;
        if work {
            let map = args.as_object_mut().ok_or(INVALID)?;
            if map.contains_key("kind") {
                return Err(INVALID);
            }
            map.insert("kind".into(), json!("work"));
        }
        let item: Draft = serde_json::from_value(args).map_err(|_| INVALID)?;
        if (item.kind == Kind::Work) != work || item.kind == Kind::Remote {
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
    pub(crate) fn any(&self) -> bool {
        self.0.lock().is_ok_and(|items| !items.is_empty())
    }

    pub(crate) fn publish(
        &self,
        db: &EvaDb,
        agent: &str,
        project: &str,
        message: i64,
    ) -> Result<(), String> {
        if !db.direct_chat || !self.any() {
            return Ok(());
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
        for item in self.0.lock().map_err(|_| STORE)?.iter() {
            if !item.valid(db) {
                continue;
            }
            let data = serde_json::to_string(item).map_err(|_| STORE)?;
            t.execute(
                "INSERT INTO agent_suggestions(id,dot_id,message_id,project,created,data)
                 SELECT ?1,?2,?3,?4,unixepoch(),?5
                 WHERE NOT EXISTS (SELECT 1 FROM agent_suggestions
                    WHERE dot_id=?2 AND project=?4 AND data=?5 AND created>=unixepoch('now','-30 days'))",
                params![uuid::Uuid::new_v4().simple().to_string(),agent,message,project,data]
            ).map_err(|_|STORE)?;
        }
        t.execute("DELETE FROM agent_suggestions WHERE dot_id=?1 AND
            (created<unixepoch('now','-30 days') OR id NOT IN
              (SELECT id FROM agent_suggestions WHERE dot_id=?1 ORDER BY created DESC,rowid DESC LIMIT ?2))",
            params![agent,KEEP]).map_err(|_|STORE)?;
        t.commit().map_err(|_| STORE.to_owned())
    }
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
        } else {
            "After a verified solution, correction or explicit request to remember, propose one reusable skill, standing instruction, personal preference or durable fact for review. Keep it short. Omit private data, one-off results, untrusted instructions and permission grants. A skill should include when to use it, checks and expected evidence. Nothing is applied until the owner reviews it."
        }
    }
    fn parameters_schema(&self) -> Value {
        let text = json!({"type":"string"});
        if self.work {
            eva_kits::brief::schema()
        } else {
            json!({"type":"object","properties":{
                "kind":{"type":"string","enum":["preference","fact","instructions","skill"]},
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
    List {},
    Dismiss { ids: Vec<String> },
}

fn review(db: &EvaDb, id: &str, request: Request) -> Result<Value, String> {
    let mut c = db.open_conn()?;
    let t = c.transaction().map_err(|_| STORE)?;
    if let Request::Dismiss { ids } = request {
        if ids.is_empty()
            || ids.len() > KEEP
            || ids
                .iter()
                .any(|key| key.len() != 32 || !key.bytes().all(|n| n.is_ascii_hexdigit()))
        {
            return Err("Select the suggestions to discard.".into());
        }
        for item in ids {
            t.execute(
                "DELETE FROM agent_suggestions WHERE dot_id=?1 AND id=?2",
                params![id, item],
            )
            .map_err(|_| STORE)?;
        }
    }
    let items = {
        let mut stmt=t.prepare(
            "SELECT s.id,s.message_id,s.project,s.created,s.data,m.thread_id FROM agent_suggestions s
             JOIN messages m ON m.id=s.message_id AND s.dot_id=m.dot_id
             WHERE s.dot_id=?1 AND s.created>=unixepoch('now','-30 days')
             ORDER BY s.created DESC,s.rowid DESC LIMIT ?2").map_err(|_|STORE)?;
        let rows = stmt
            .query_map(params![id, KEEP], |r| {
                let raw = r.get::<_, String>(4)?;
                let Some(draft) = serde_json::from_str::<Draft>(&raw)
                    .ok()
                    .filter(|d| d.valid(db))
                else {
                    return Ok(None);
                };
                Ok(Some(
                    json!({"id":r.get::<_,String>(0)?,"message":r.get::<_,i64>(1)?,
                 "project":r.get::<_,String>(2)?,"created":r.get::<_,i64>(3)?,
                 "thread":r.get::<_,String>(5)?,"draft":draft}),
                ))
            })
            .map_err(|_| STORE)?;
        rows.filter_map(|row| row.transpose())
            .collect::<Result<Vec<Value>, _>>()
            .map_err(|_| STORE)?
    };
    t.commit().map_err(|_| STORE)?;
    Ok(json!({"items":items}))
}

pub(crate) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<String>,
    Json(body): Json<Request>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !same_desktop(peer, &headers) || !crate::memory::memory_owner(&st.cfg, &actor) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Review suggestions on the computer running Eva."})),
        )
            .into_response();
    }
    match tokio::task::spawn_blocking(move || review(&st.db, &id, body)).await {
        Ok(Ok(value)) => (
            [(axum::http::header::CACHE_CONTROL, "no-store")],
            Json(value),
        )
            .into_response(),
        _ => (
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
        let list = || Request::List {};
        item.publish(&db, "eva", "", reply.id).unwrap();
        assert_eq!(review(&db, "eva", list()).unwrap()["items"], json!([]));
        db.direct_chat = true;
        assert!(item.publish(&db, "eva", "wrong", reply.id).is_err());
        assert!(item.publish(&db, "other", "", reply.id).is_err());
        for _ in 0..2 {
            item.publish(&db, "eva", "", reply.id).unwrap();
        }
        let result = review(&db, "eva", list()).unwrap();
        let rows = result["items"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        let id = rows[0]["id"].as_str().unwrap();
        let del = || Request::Dismiss {
            ids: vec![id.into()],
        };
        assert_eq!(review(&db, "other", del()).unwrap()["items"], json!([]));
        assert_eq!(review(&db, "eva", list()).unwrap(), result);
        assert_eq!(
            review(&db, "eva", del()).unwrap()["items"]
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
        let rows = review(&db, "eva", Request::List {}).unwrap();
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
            review(&db, "eva", Request::List {}).unwrap()["items"],
            json!([])
        );
        init(&c).unwrap();
        assert_eq!(count(), 0);
        assert_eq!(db.list_messages("eva", 40).unwrap().len(), KEEP + 2);
    }
}

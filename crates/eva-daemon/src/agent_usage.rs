//! Daily totals for the local Usage view. No prompts, answers, tool
//! arguments, credentials, site addresses or per-account data are collected.
use crate::{activity::Tokens, agent_spaces, db::EvaDb, AppState};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use chrono::{Days, NaiveDate, Utc};
use eva_harness::{Usage, UsageObserver};
use eva_router::Lane;
use eva_turns::{LiveMeter, SkillSource};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

pub(crate) fn init(conn: &Connection) -> Result<(), String> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS agent_usage (
        day TEXT NOT NULL, agent TEXT NOT NULL, skill TEXT NOT NULL,
        replies INTEGER NOT NULL, measured INTEGER NOT NULL, incoming INTEGER NOT NULL, outgoing INTEGER NOT NULL,
        PRIMARY KEY(day,agent,skill)
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS skill_results (
        day TEXT NOT NULL, agent TEXT NOT NULL, skill TEXT NOT NULL,
        done INTEGER NOT NULL DEFAULT 0, failed INTEGER NOT NULL DEFAULT 0,
        stopped INTEGER NOT NULL DEFAULT 0, corrected INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(day,agent,skill)
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS usage_models (
        day TEXT NOT NULL, agent TEXT NOT NULL, model TEXT NOT NULL, answers INTEGER NOT NULL,
        PRIMARY KEY(day,agent,model)
    ) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS usage_of (conversation TEXT PRIMARY KEY, numbers TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS usage_ledger (
        day TEXT NOT NULL,
        account TEXT NOT NULL,
        model TEXT NOT NULL,
        kind TEXT NOT NULL,
        answers INTEGER NOT NULL DEFAULT 0,
        read_tokens INTEGER NOT NULL DEFAULT 0,
        reused_tokens INTEGER NOT NULL DEFAULT 0,
        written_tokens INTEGER NOT NULL DEFAULT 0,
        dollars REAL,
        unknown_price INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(day,account,model,kind)
    ) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS agent_turns_by_date ON messages(created_at,dot_id) WHERE turn_id IS NOT NULL;")
        .map_err(|e|e.to_string())
}

#[derive(Default, Serialize)]
struct Day {
    turns: u64,
    replies: u64,
    measured: u64,
    incoming: u64,
    outgoing: u64,
}

#[derive(Default)]
struct Totals {
    model: Day,
    /// The part of `incoming` that a model had read before.
    reused: u64,
    skills: BTreeMap<String, u64>,
}

/// Shared by all calls that contribute to one turn, including fallback
/// attempts and read-only workers. Write once after the workers finish.
#[derive(Default)]
pub(crate) struct Meter {
    totals: Arc<Mutex<Totals>>,
    live: LiveMeter,
    /// Under which name the numbers of the conversation are kept.
    conversation: String,
}

/// Counts an answer of another model than that of the conversation, such as one of a helper.
pub(crate) type OthersUsage = Arc<dyn Fn(&Lane, Option<&Usage>) + Send + Sync>;

impl Totals {
    fn count(&mut self, usage: Option<&Usage>) {
        let d = &mut self.model;
        d.replies += 1;
        if let Some(u) = usage.filter(|u| u.prompt_tokens > 0 || u.completion_tokens > 0) {
            if u.prompt_tokens > u32::MAX as u64 || u.completion_tokens > u32::MAX as u64 {
                return;
            }
            d.measured += 1;
            d.incoming += u.prompt_tokens;
            d.outgoing += u.completion_tokens;
            self.reused += u.cached_tokens.min(u.prompt_tokens);
        }
    }
}

impl Meter {
    /// Counts for the Usage view and for the numbers of the conversation too.
    pub(crate) fn with(live: LiveMeter, conversation: String) -> Self {
        Self { live, conversation, ..Self::default() }
    }

    pub(crate) fn observer(&self) -> UsageObserver {
        let (totals, live) = (Arc::clone(&self.totals), self.live.observer());
        Arc::new(move |usage, answered| {
            if let Ok(mut t) = totals.lock() {
                t.count(usage);
            }
            live(usage, answered);
        })
    }

    pub(crate) fn of_others(&self) -> OthersUsage {
        let (totals, live) = (Arc::clone(&self.totals), self.live.clone());
        Arc::new(move |lane, usage| {
            if let Ok(mut t) = totals.lock() {
                t.count(usage);
            }
            live.spent(lane, usage);
        })
    }

    pub(crate) fn track(&self, sources: &mut [SkillSource]) {
        for source in sources {
            let totals = Arc::clone(&self.totals);
            let name = source.name.clone();
            let read = Arc::clone(&source.read);
            source.read = Arc::new(move |path| {
                let result = read(path);
                if result.is_ok() && path.is_none() {
                    if let Ok(mut t) = totals.lock() {
                        *t.skills.entry(name.clone()).or_default() += 1;
                    }
                }
                result
            });
        }
    }

    /// Save what was counted. Returns the tokens when every model reply reported them.
    pub(crate) fn finish(self, db: &EvaDb, id: &str) -> Option<Tokens> {
        let t = self.totals.lock().ok()?;
        db.trace.skills(t.skills.keys().cloned());
        let d = &t.model;
        let tokens = (d.replies > 0 && d.measured == d.replies)
            .then_some(Tokens { read: d.incoming - t.reused, reused: t.reused, written: d.outgoing });
        if d.replies == 0 && t.skills.is_empty() {
            return None;
        }
        let gauges = self.live.now();
        // A locked statistics table must not prevent a chat reply.
        if let Ok(mut c) = db.open_conn() {
            let _ = c.busy_timeout(std::time::Duration::from_millis(100));
            let _ = save(&mut c, id, Utc::now().date_naive(), &t);
            if let (false, Ok(numbers)) = (self.conversation.is_empty(), serde_json::to_string(&gauges)) {
                let _ = c.execute("INSERT OR REPLACE INTO usage_of VALUES (?1,?2)", [&self.conversation, &numbers]);
            }
        }
        if let Some(model) = gauges.model.as_deref().filter(|m| !m.is_empty()) {
            let turn = &gauges.turn;
            if turn.read > 0 || turn.reused > 0 || turn.written > 0 {
                let sp = &gauges.turn_spend;
                let (kind, account, dollars) = if sp.plan_used && !sp.paid_used {
                    ("plan", "Plan", sp.plan_worth)
                } else if sp.paid_used && !sp.plan_used {
                    ("paid", "API key", sp.paid)
                } else if sp.free && !sp.paid_used && !sp.plan_used {
                    ("free", "This computer", Some(0.0))
                } else if sp.plan_used && sp.paid_used {
                    // Record plan and paid strictly apart.
                    record_ledger(db, "Plan", model, "plan", 0, 0, 0, sp.plan_worth);
                    ("paid", "API key", sp.paid)
                } else {
                    ("paid", "API key", None)
                };
                record_ledger(db, account, model, kind, turn.read, turn.reused, turn.written, dollars);
            }
        }
        tokens
    }
}

/// The name of a chat in `usage_of`.
pub(crate) fn chat_name(agent: &str, thread: &str) -> String {
    format!("{agent}/{thread}")
}

/// The name of a Work session there.
pub(crate) fn work_name(session: &str) -> String {
    format!("work/{session}")
}

/// Go on with what a conversation used before Eva started.
pub(crate) fn resume(db: &EvaDb, conversation: &str, live: &LiveMeter) {
    let numbers = db.open_conn().ok().and_then(|c| {
        c.query_row("SELECT numbers FROM usage_of WHERE conversation=?1", [conversation], |r| r.get::<_, String>(0)).ok()
    });
    if let Some(kept) = numbers.and_then(|text| serde_json::from_str(&text).ok()) {
        live.resume(kept);
    }
}

/// Count one answer of a model outside Chat, whose messages say it themselves.
pub(crate) fn answered(db: &EvaDb, agent: &str, model: &str) {
    let Some(c) = (!model.is_empty()).then(|| db.open_conn().ok()).flatten() else { return };
    let _ = c.busy_timeout(std::time::Duration::from_millis(100));
    let _ = c.execute(
        "INSERT INTO usage_models VALUES (?1,?2,?3,1) ON CONFLICT(day,agent,model) DO UPDATE SET answers=answers+1",
        params![Utc::now().date_naive().to_string(), agent, model],
    );
}

/// Record one per-model / per-account / per-kind usage delta into `usage_ledger`
/// (`kind` is `"free"`, `"plan"`, or `"paid"`). `dollars` is `None` when the price is not known.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record_ledger(
    db: &EvaDb,
    account: &str,
    model: &str,
    kind: &str,
    read_tokens: u64,
    reused_tokens: u64,
    written_tokens: u64,
    dollars: Option<f64>,
) {
    if model.is_empty() || (read_tokens == 0 && reused_tokens == 0 && written_tokens == 0 && dollars.is_none()) {
        return;
    }
    let Ok(c) = db.open_conn() else { return };
    let _ = c.busy_timeout(std::time::Duration::from_millis(100));
    let today = Utc::now().date_naive();
    let _ = c.execute("DELETE FROM usage_ledger WHERE day<?1", [(today - Days::new(89)).to_string()]);
    let unknown = i64::from(kind != "free" && dollars.is_none());
    let amt = dollars.filter(|v| v.is_finite());
    let _ = c.execute(
        "INSERT INTO usage_ledger(day,account,model,kind,answers,read_tokens,reused_tokens,written_tokens,dollars,unknown_price)
         VALUES (?1,?2,?3,?4,1,?5,?6,?7,?8,?9)
         ON CONFLICT(day,account,model,kind) DO UPDATE SET
            answers = answers + 1,
            read_tokens = read_tokens + excluded.read_tokens,
            reused_tokens = reused_tokens + excluded.reused_tokens,
            written_tokens = written_tokens + excluded.written_tokens,
            unknown_price = CASE WHEN usage_ledger.unknown_price != 0 OR excluded.unknown_price != 0 THEN 1 ELSE 0 END,
            dollars = CASE
                WHEN usage_ledger.unknown_price != 0 OR excluded.unknown_price != 0 THEN NULL
                ELSE COALESCE(usage_ledger.dollars, 0.0) + COALESCE(excluded.dollars, 0.0)
            END",
        params![today.to_string(), account, model, kind, read_tokens, reused_tokens, written_tokens, amt, unknown],
    );
}

/// The numbers of the chats that ran last.
pub(crate) fn of_chat(db: &EvaDb, agent: &str, thread: &str) -> LiveMeter {
    const KEPT: usize = 200;
    static CHATS: Mutex<Vec<(String, LiveMeter)>> = Mutex::new(Vec::new());
    let key = format!("{}\n{agent}\n{thread}", db.data_dir().display());
    let mut chats = CHATS.lock().unwrap_or_else(|e| e.into_inner());
    let found = chats.iter().position(|(name, _)| *name == key).map(|at| chats.remove(at));
    let chat = found.unwrap_or_else(|| {
        let live = LiveMeter::default();
        resume(db, &chat_name(agent, thread), &live);
        (key, live)
    });
    let live = chat.1.clone();
    chats.push(chat);
    let over = chats.len().saturating_sub(KEPT);
    chats.drain(..over);
    live
}

fn save(c: &mut Connection, id: &str, today: NaiveDate, t: &Totals) -> rusqlite::Result<()> {
    let tx = c.transaction()?;
    let day = today.to_string();
    let d = &t.model;
    tx.execute(
        "DELETE FROM agent_usage WHERE day<?1",
        [(today - Days::new(89)).to_string()],
    )?;
    tx.execute("DELETE FROM usage_models WHERE day<?1", [(today - Days::new(89)).to_string()])?;
    tx.execute("INSERT INTO agent_usage VALUES (?1,?2,'',?3,?4,?5,?6)
        ON CONFLICT(day,agent,skill) DO UPDATE SET replies=replies+excluded.replies,
            measured=measured+excluded.measured,incoming=incoming+excluded.incoming,outgoing=outgoing+excluded.outgoing",
        params![day,id,d.replies,d.measured,d.incoming,d.outgoing])?;
    for (skill, n) in &t.skills {
        tx.execute(
            "INSERT INTO agent_usage VALUES (?1,?2,?3,?4,0,0,0)
            ON CONFLICT(day,agent,skill) DO UPDATE SET replies=replies+excluded.replies",
            params![day, id, skill, n],
        )?;
    }
    tx.commit()
}

/// Count how a turn ended for each skill it opened. No text is stored.
/// `corrected` means the person's next message corrected that turn.
pub(crate) fn skill_results(db: &EvaDb, agent: &str, skills: &std::collections::BTreeSet<String>, outcome: &str) {
    let column = match outcome {
        "done" => "done",
        "stopped" => "stopped",
        "corrected" => "corrected",
        _ => "failed",
    };
    let Some(conn) = (!skills.is_empty()).then(|| db.open_conn().ok()).flatten() else { return };
    let _ = conn.busy_timeout(std::time::Duration::from_millis(100));
    let today = Utc::now().date_naive();
    let _ = conn.execute("DELETE FROM skill_results WHERE day<?1", [(today - Days::new(89)).to_string()]);
    for skill in skills {
        let _ = conn.execute(
            &format!("INSERT INTO skill_results(day,agent,skill,{column}) VALUES (?1,?2,?3,1)
                ON CONFLICT(day,agent,skill) DO UPDATE SET {column}={column}+1"),
            params![today.to_string(), agent, skill],
        );
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Query {
    #[serde(default)]
    agent: String,
    days: u8,
}

fn report(c: &Connection, filter: &Query, today: NaiveDate) -> rusqlite::Result<Value> {
    let agent = &filter.agent;
    let first = today - Days::new(u64::from(filter.days) - 1);
    let mut daily: BTreeMap<_, _> = (0..filter.days)
        .map(|i| {
            (
                (first + Days::new(u64::from(i))).to_string(),
                Day::default(),
            )
        })
        .collect();
    let (a, b) = (first.to_string(), (today + Days::new(1)).to_string());
    let mut skills = BTreeMap::<String, u64>::new();
    let mut q = c.prepare(
        "SELECT day,skill,SUM(replies),SUM(measured),SUM(incoming),SUM(outgoing)
        FROM agent_usage WHERE day>=?1 AND day<?2 AND (?3='' OR agent=?3) GROUP BY day,skill",
    )?;
    let mut rows = q.query(params![a, b, agent])?;
    while let Some(row) = rows.next()? {
        let skill: String = row.get(1)?;
        if !skill.is_empty() {
            *skills.entry(skill).or_default() += row.get::<_, u64>(2)?;
        } else if let Some(d) = daily.get_mut(&row.get::<_, String>(0)?) {
            d.replies = row.get(2)?;
            d.measured = row.get(3)?;
            d.incoming = row.get(4)?;
            d.outgoing = row.get(5)?;
        }
    }
    let mut q=c.prepare("SELECT substr(created_at,1,10),coalesce(turn_outcome,'unknown'),count(*)
        FROM messages WHERE turn_id IS NOT NULL AND sender='user' AND created_at>=?1 AND created_at<?2
            AND (?3='' OR dot_id=?3) GROUP BY 1,2")?;
    let mut rows = q.query(params![a, b, agent])?;
    let mut outcomes = BTreeMap::<String, u64>::new();
    while let Some(row) = rows.next()? {
        let n = row.get::<_, u64>(2)?;
        if let Some(d) = daily.get_mut(&row.get::<_, String>(0)?) {
            d.turns += n;
            *outcomes.entry(row.get(1)?).or_default() += n;
        }
    }
    let mut q = c.prepare(
        "SELECT model,sum(answers) FROM (
           SELECT substr(model_used,1,120) AS model,count(*) AS answers
           FROM messages WHERE turn_id IS NOT NULL AND sender='assistant' AND model_used!=''
             AND created_at>=?1 AND created_at<?2 AND (?3='' OR dot_id=?3) GROUP BY 1
           UNION ALL SELECT substr(model,1,120),answers
           FROM usage_models WHERE day>=?1 AND day<?2 AND (?3='' OR agent=?3))
         GROUP BY 1 ORDER BY 2 DESC,1 LIMIT 8",
    )?;
    let models = q
        .query_map(params![a, b, agent], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut skills: Vec<_> = skills.into_iter().collect();
    skills.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    skills.truncate(8);
    let ledger = ledger_report(c, &a, &b).unwrap_or_else(|_| json!({"by_model": [], "by_account": []}));
    Ok(json!({
        "daily": daily,
        "skills": skills,
        "models": models,
        "outcomes": outcomes,
        "by_model": ledger["by_model"],
        "by_account": ledger["by_account"],
    }))
}

fn ledger_report(c: &Connection, start: &str, end: &str) -> rusqlite::Result<Value> {
    let mut q = c.prepare(
        "SELECT account, model, kind, SUM(answers), SUM(read_tokens), SUM(reused_tokens), SUM(written_tokens),
                SUM(COALESCE(dollars, 0.0)), MAX(unknown_price)
         FROM usage_ledger WHERE day>=?1 AND day<?2
         GROUP BY account, model, kind
         ORDER BY (SUM(read_tokens) + SUM(reused_tokens) + SUM(written_tokens)) DESC, model ASC",
    )?;
    let by_model: Vec<Value> = q
        .query_map(params![start, end], |r| {
            let unknown: i64 = r.get(8)?;
            let kind: String = r.get(2)?;
            let dollars: Option<f64> = if unknown != 0 && kind != "free" { None } else { Some(r.get(7)?) };
            Ok(json!({
                "account": r.get::<_, String>(0)?,
                "model": r.get::<_, String>(1)?,
                "kind": kind,
                "answers": r.get::<_, u64>(3)?,
                "read": r.get::<_, u64>(4)?,
                "reused": r.get::<_, u64>(5)?,
                "written": r.get::<_, u64>(6)?,
                "dollars": dollars,
                "unknown_price": unknown != 0,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut q = c.prepare(
        "SELECT account, kind, SUM(answers), SUM(read_tokens), SUM(reused_tokens), SUM(written_tokens),
                SUM(COALESCE(dollars, 0.0)), MAX(unknown_price)
         FROM usage_ledger WHERE day>=?1 AND day<?2
         GROUP BY account, kind
         ORDER BY account ASC, kind ASC",
    )?;
    let by_account: Vec<Value> = q
        .query_map(params![start, end], |r| {
            let unknown: i64 = r.get(7)?;
            let kind: String = r.get(1)?;
            let dollars: Option<f64> = if unknown != 0 && kind != "free" { None } else { Some(r.get(6)?) };
            Ok(json!({
                "account": r.get::<_, String>(0)?,
                "kind": kind,
                "answers": r.get::<_, u64>(2)?,
                "read": r.get::<_, u64>(3)?,
                "reused": r.get::<_, u64>(4)?,
                "written": r.get::<_, u64>(5)?,
                "dollars": dollars,
                "unknown_price": unknown != 0,
            }))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(json!({"by_model": by_model, "by_account": by_account}))
}

pub(crate) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    body: Result<Json<Query>, JsonRejection>,
) -> Response {
    if let Err(e) = crate::check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    if !agent_spaces::same_desktop(peer, &headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"Open Usage on the computer running Eva."})),
        )
            .into_response();
    }
    let Ok(Json(query)) = body else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if !matches!(query.days, 7 | 30 | 90) || query.agent.len() > 128 {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let result = tokio::task::spawn_blocking(move || {
        let c = st.db.open_conn().ok()?;
        let mut out = report(&c, &query, Utc::now().date_naive()).ok()?;
        let cache = eva_turns::plan_usage::QuotaCache::load(&st.db.data_dir());
        let plans: Vec<_> = cache.accounts.into_values().collect();
        out["plans"] = json!(plans);
        Some(out)
    })
    .await;
    if let Ok(Some(report)) = result {
        Json(report).into_response()
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":"Could not read local usage. Try again."})),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_goes_on_counting_after_eva_was_started_again() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("test.db")).unwrap();
        let meter = Meter::with(of_chat(&db, "eva", "one"), chat_name("eva", "one"));
        meter.observer()(Some(&Usage { prompt_tokens: 900, completion_tokens: 40, total_tokens: 940, cached_tokens: 100 }), None);
        meter.finish(&db, "eva");
        // What was in memory is gone.
        let again = LiveMeter::default();
        resume(&db, &chat_name("eva", "one"), &again);
        let tokens = again.now().tokens;
        assert_eq!((tokens.read, tokens.reused, tokens.written, tokens.requests), (800, 100, 40, 1));
        let other = LiveMeter::default();
        resume(&db, &work_name("one"), &other);
        assert_eq!(other.now().tokens, Default::default());
        // A deleted chat leaves nothing.
        db.open_conn().unwrap().execute("INSERT INTO threads(id,dot_id,title,created_at,updated_at) VALUES('one','eva','','','')", []).unwrap();
        assert!(db.delete_thread("eva", "one").unwrap());
        db.purge_deleted_threads(0).unwrap();
        let left: u32 = db.open_conn().unwrap().query_row("SELECT count(*) FROM usage_of", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn daily_counts_scope_agents_handle_missing_usage_and_expire() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("test.db")).unwrap();
        let mut c = db.open_conn().unwrap();
        let today = Utc::now().date_naive();
        let meter = Meter::default();
        let count = meter.observer();
        count(Some(&eva_harness::Usage {
            prompt_tokens: 19,
            completion_tokens: 6,
            total_tokens: 25,
            ..Default::default()
        }), None);
        count(None, None);
        count(Some(&eva_harness::Usage {
            prompt_tokens: 0,
            completion_tokens: 0,
            total_tokens: 100,
            ..Default::default()
        }), None);
        let mut skills = vec![SkillSource::new("review", "Audit", |p| {
            if p == Some("bad") {
                Err("No".into())
            } else {
                Ok("test".into())
            }
        })];
        meter.track(&mut skills);
        (skills[0].read)(None).unwrap();
        (skills[0].read)(Some("attachment")).unwrap();
        assert!((skills[0].read)(Some("bad")).is_err());
        let d = meter.totals.lock().unwrap();
        save(&mut c, "one", today - Days::new(90), &d).unwrap();
        save(&mut c, "one", today - Days::new(7), &d).unwrap();
        save(&mut c, "one", today, &d).unwrap();
        save(&mut c, "two", today, &d).unwrap();
        save(&mut c, "one", today, &d).unwrap();
        c.execute("INSERT INTO messages(dot_id,sender,model_used,content,created_at,turn_id,turn_outcome)
         VALUES('one','user','','private content',?1,'id','done'),('one','assistant','local','private',?1,'id',NULL),
               ('two','user','','sensitive',?1,'other','stopped')",[today.to_string()]).unwrap();
        let get = |agent: &str, days| {
            report(
                &c,
                &Query {
                    agent: agent.into(),
                    days,
                },
                today,
            )
            .unwrap()
        };
        let data = get("one", 7);
        let date = today.to_string();
        assert_eq!(data["daily"].as_object().unwrap().len(), 7);
        assert_eq!(
            data["daily"][&date],
            json!({"turns":1,"replies":6,"measured":2,"incoming":38,"outgoing":12})
        );
        assert_eq!(data["outcomes"], json!({"done":1}));
        assert_eq!(data["skills"], json!([["review", 2]]));
        assert_eq!(data["models"], json!([["local", 1]]));
        assert!(!data.to_string().contains("private"));
        // Work and the chats in folders have no such messages, and count too.
        answered(&db, "one", "local");
        answered(&db, "(folder)", "demo-model");
        answered(&db, "one", "");
        assert_eq!(get("one", 7)["models"], json!([["local", 2]]));
        assert_eq!(get("", 7)["models"], json!([["local", 2], ["demo-model", 1]]));
        assert_eq!(get("one", 30)["skills"], json!([["review", 3]]));
        assert_eq!(get("", 90)["skills"], json!([["review", 4]]));
        assert_eq!(get("", 7)["daily"][&date]["turns"], 2);
        let oldest: String = c
            .query_row("SELECT min(day) FROM agent_usage", [], |row| row.get(0))
            .unwrap();
        assert_eq!(oldest, (today - Days::new(7)).to_string());
    }

    #[test]
    fn ledger_report_keeps_free_plan_and_paid_apart_and_flags_unknown_price() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("test.db")).unwrap();
        record_ledger(&db, "Codex", "gpt-5.4", "plan", 10_000, 40_000, 2_000, Some(0.065));
        record_ledger(&db, "OpenRouter", "claude-sonnet-4-6", "paid", 5_000, 0, 1_000, Some(0.03));
        record_ledger(&db, "This computer", "demo-32b", "free", 9_000, 0, 500, Some(0.0));
        record_ledger(&db, "Custom", "unlisted-model", "paid", 3_000, 0, 200, None);

        let c = db.open_conn().unwrap();
        let today = Utc::now().date_naive();
        let data = report(&c, &Query { agent: String::new(), days: 7 }, today).unwrap();
        let by_model = data["by_model"].as_array().unwrap();
        assert_eq!(by_model.len(), 4);
        let by_account = data["by_account"].as_array().unwrap();
        assert_eq!(by_account.len(), 4);
        let codex = by_account.iter().find(|r| r["account"] == "Codex").unwrap();
        assert_eq!(codex["kind"], "plan");
        assert!((codex["dollars"].as_f64().unwrap() - 0.065).abs() < 1e-9);
        let custom = by_account.iter().find(|r| r["account"] == "Custom").unwrap();
        assert_eq!(custom["unknown_price"], true);
        assert!(custom["dollars"].is_null());
    }
}

//! Daily totals for the local Usage view. No prompts, answers, tool
//! arguments, credentials, site addresses or per-account data are collected.
use crate::{agent_spaces, db::EvaDb, AppState};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Extension, Json,
};
use chrono::{Days, NaiveDate, Utc};
use eva_harness::UsageObserver;
use eva_turns::SkillSource;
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
    skills: BTreeMap<String, u64>,
}

/// Shared by all calls that contribute to one turn, including fallback
/// attempts and read-only workers. Write once after the workers finish.
#[derive(Default)]
pub(crate) struct Meter(Arc<Mutex<Totals>>);

impl Meter {
    pub(crate) fn observer(&self) -> UsageObserver {
        let totals = Arc::clone(&self.0);
        Arc::new(move |usage| {
            if let Ok(mut t) = totals.lock() {
                let d = &mut t.model;
                d.replies += 1;
                if let Some(u) = usage.filter(|u| u.prompt_tokens > 0 || u.completion_tokens > 0) {
                    if u.prompt_tokens > u32::MAX as u64 || u.completion_tokens > u32::MAX as u64 {
                        return;
                    }
                    d.measured += 1;
                    d.incoming += u.prompt_tokens;
                    d.outgoing += u.completion_tokens;
                }
            }
        })
    }

    pub(crate) fn track(&self, sources: &mut [SkillSource]) {
        for source in sources {
            let totals = Arc::clone(&self.0);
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

    pub(crate) fn finish(self, db: &EvaDb, id: &str) {
        let Ok(t) = self.0.lock() else { return };
        if t.model.replies == 0 && t.skills.is_empty() {
            return;
        }
        // A locked statistics table must not prevent a chat reply.
        if let Ok(mut c) = db.open_conn() {
            let _ = c.busy_timeout(std::time::Duration::from_millis(100));
            let _ = save(&mut c, id, Utc::now().date_naive(), &t);
        }
    }
}

fn save(c: &mut Connection, id: &str, today: NaiveDate, t: &Totals) -> rusqlite::Result<()> {
    let tx = c.transaction()?;
    let day = today.to_string();
    let d = &t.model;
    tx.execute(
        "DELETE FROM agent_usage WHERE day<?1",
        [(today - Days::new(89)).to_string()],
    )?;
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
        "SELECT substr(model_used,1,120),count(*)
       FROM messages WHERE turn_id IS NOT NULL AND sender='assistant' AND model_used!=''
       AND created_at>=?1 AND created_at<?2 AND (?3='' OR dot_id=?3)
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
    Ok(json!({"daily":daily,"skills":skills,"models":models,"outcomes":outcomes}))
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
        report(&c, &query, Utc::now().date_naive()).ok()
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
        }));
        count(None);
        count(Some(&eva_harness::Usage {
            prompt_tokens: 0,
            completion_tokens: 0,
            total_tokens: 100,
        }));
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
        let d = meter.0.lock().unwrap();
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
        assert_eq!(get("one", 30)["skills"], json!([["review", 3]]));
        assert_eq!(get("", 90)["skills"], json!([["review", 4]]));
        assert_eq!(get("", 7)["daily"][&date]["turns"], 2);
        let oldest: String = c
            .query_row("SELECT min(day) FROM agent_usage", [], |row| row.get(0))
            .unwrap();
        assert_eq!(oldest, (today - Days::new(7)).to_string());
    }
}

//! What each agent did last and does next, for the Agents page and Today. Facts only: a chat
//! that was really held, a routine that is switched on, and approvals that wait.
use crate::custom_routines::{compute_next_run_at, list_records, RoutineClock};
use crate::db::EvaDb;
use serde_json::{json, Map, Value};

pub(super) fn all(db: &EvaDb, routines_on: bool, clock: &dyn RoutineClock) -> Result<Value, String> {
    let mut agents = Map::new();
    let mut set = |id: String, key: &str, value: Value| {
        agents.entry(id).or_insert_with(|| json!({}))[key] = value;
    };
    let conn = db.open_conn()?;
    let mut last = conn
        .prepare(
            "SELECT t.dot_id,t.id,t.title,MAX(t.updated_at) FROM threads t
             WHERE t.id NOT IN (SELECT thread_id FROM custom_routines)
               AND EXISTS (SELECT 1 FROM messages m WHERE m.thread_id=t.id AND m.sender='user')
             GROUP BY t.dot_id",
        )
        .map_err(|e| e.to_string())?;
    let chats = last
        .query_map([], |r| {
            Ok((r.get(0)?, json!({"thread_id": r.get::<_, String>(1)?, "title": r.get::<_, String>(2)?, "at": r.get::<_, String>(3)?})))
        })
        .map_err(|e| e.to_string())?;
    for chat in chats {
        let (id, chat) = chat.map_err(|e| e.to_string())?;
        set(id, "chat", chat);
    }
    let mut waiting = conn
        .prepare("SELECT source_dot,COUNT(*) FROM approvals WHERE status='pending' GROUP BY source_dot")
        .map_err(|e| e.to_string())?;
    let counts = waiting
        .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)?)))
        .map_err(|e| e.to_string())?;
    for count in counts {
        let (id, count) = count.map_err(|e| e.to_string())?;
        set(id, "waiting", json!(count));
    }
    if routines_on {
        let mut next: Map<String, Value> = Map::new();
        for routine in list_records(db)? {
            let Some(at) = compute_next_run_at(db, &routine, clock) else { continue };
            let when = |v: &Value| v["at"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
            let row = json!({"id": routine.id, "name": routine.name, "at": at});
            if next.get(&routine.agent).is_none_or(|known| when(&row) < when(known)) {
                next.insert(routine.agent, row);
            }
        }
        for (id, routine) in next {
            set(id, "routine", routine);
        }
    }
    Ok(Value::Object(agents))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::custom_routines::{create_routine, RoutineSchedule, ScheduleKind, SystemLocalClock, ValidatedRoutine};

    fn routine(name: &str, agent: &str, kind: ScheduleKind, enabled: bool) -> ValidatedRoutine {
        ValidatedRoutine {
            name: name.into(),
            prompt: "Write a short brief.".into(),
            agent: agent.into(),
            schedule: RoutineSchedule { kind, time: Some("08:00".into()), hours: None, when: None, on: None },
            enabled,
            plugins: vec![],
            sites: vec![],
            model: None,
            browser: Default::default(),
            send_result: None,
            free_search: None,
            apps_only: None,
        }
    }

    #[test]
    fn agent_cards_show_real_chats_next_routines_and_nothing_made_up() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let clock = SystemLocalClock;
        assert_eq!(all(&db, true, &clock).unwrap(), json!({}));

        // An empty chat and a routine's own chat are not conversations with the owner.
        db.create_thread("forge", "Never used").unwrap();
        let chat = db.create_thread("eva", "Plan my week").unwrap();
        db.append_message_in_thread("eva", &chat.id, "user", "", "Hello").unwrap();
        let brief = create_routine(&db, routine("Morning brief", "scout", ScheduleKind::Daily, true), &clock).unwrap();
        let thread = list_records(&db).unwrap().into_iter().find(|r| r.id == brief.id).unwrap().thread_id;
        db.append_message_in_thread("scout", &thread, "user", "", "Go").unwrap();
        create_routine(&db, routine("Switched off", "forge", ScheduleKind::Daily, false), &clock).unwrap();

        let life = all(&db, true, &clock).unwrap();
        assert_eq!(life["eva"]["chat"]["thread_id"], chat.id);
        assert_eq!(life["scout"]["routine"]["name"], "Morning brief");
        assert!(life["scout"].get("chat").is_none(), "{life}");
        assert!(life.get("forge").is_none(), "{life}");
        // With custom routines switched off, no next time is promised.
        assert!(all(&db, false, &clock).unwrap().get("scout").is_none());
    }
}

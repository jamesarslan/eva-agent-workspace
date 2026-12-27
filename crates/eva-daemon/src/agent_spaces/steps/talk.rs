//! Changing a setup by talking about it: which chat made it, which chat it is attached to, and
//! what the model is told about it there.
use super::*;
use crate::agent_spaces::setup::{members, starts, MADE};

/// What every accepted setup created, the oldest first, with the time of its card.
pub(super) fn finished_setups(c: &Connection) -> Result<Vec<(Value, i64)>, String> {
    let mut q = c
        .prepare("SELECT done,created FROM agent_suggestions WHERE done IS NOT NULL ORDER BY created,rowid")
        .map_err(|_| STORE)?;
    let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?))).map_err(|_| STORE)?;
    Ok(rows
        .flatten()
        .filter_map(|(done, at)| Some((serde_json::from_str::<Value>(&done).ok().filter(|v| !v.is_null())?, at)))
        .collect())
}

/// Routines that a card in a chat created or changed.
pub(super) fn made_in_chat(db: &EvaDb) -> Result<BTreeSet<String>, String> {
    let done = finished_setups(&db.open_conn()?)?;
    let members = done.iter().flat_map(|(d, _)| members(d));
    Ok(members.filter_map(|d| d["routine"]["id"].as_str().map(String::from)).collect())
}

/// The chat in which this was made, unless it is gone.
fn origin(c: &Connection, agent: &str, routine: &str) -> Result<Option<(String, String)>, String> {
    c.query_row(
        &format!("SELECT s.dot_id,m.thread_id FROM agent_suggestions s
         JOIN messages m ON m.id=s.message_id AND m.dot_id=s.dot_id
         JOIN dots d ON d.id=s.dot_id AND d.enabled=1
         JOIN {MADE}
         WHERE s.done IS NOT NULL
           AND CASE WHEN ?2='' THEN json_extract(made.value,'$.agent.id')=?1 ELSE json_extract(made.value,'$.routine.id')=?2 END
           AND (m.thread_id='' OR EXISTS(SELECT 1 FROM threads t WHERE t.id=m.thread_id AND t.deleted_at IS NULL AND t.archived_at IS NULL))
         ORDER BY s.created,s.rowid LIMIT 1"),
        [agent, routine],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(|_| STORE.to_owned())
}

/// Open the chat in which this agent or routine was made, or a new one with the agent, and
/// attach it there, so "make it 7:30" changes it.
pub(crate) fn discuss(db: &EvaDb, agent: &str, routine: &str) -> Result<Value, String> {
    let dot = db.get_dot(agent)?.ok_or("This agent is no longer available.")?;
    if !dot.enabled {
        return Err("This agent is archived. Restore it in Agents, under Archived.".into());
    }
    let rec = custom_routines::get_record(db, routine)?;
    if !routine.is_empty() && rec.is_none() {
        return Err("This routine was deleted.".into());
    }
    let name = rec.map_or_else(|| dot.name.clone(), |r| r.name);
    let c = db.open_conn()?;
    let (chat, thread) = match origin(&c, agent, routine)? {
        Some(place) => place,
        None => (dot.id.clone(), db.create_thread(&dot.id, &format!("Change {name}"))?.id),
    };
    c.execute(
        "INSERT INTO setup_chats VALUES(?1,?2,?3,?4) ON CONFLICT DO UPDATE SET agent=excluded.agent,routine=excluded.routine",
        params![chat, thread, agent, routine],
    )
    .map_err(|_| STORE)?;
    Ok(json!({"agent": chat, "thread": thread, "name": name}))
}

/// The agent and routine this chat is about, after "Change in chat".
pub(crate) fn attached(db: &EvaDb, dot: &str, thread: &str) -> Option<(String, String)> {
    let c = db.open_conn().ok()?;
    c.query_row("SELECT agent,routine FROM setup_chats WHERE dot=?1 AND thread=?2", [dot, thread], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })
    .optional()
    .ok()
    .flatten()
}

/// The routine that writes its answers into this chat.
fn writes_here(all: &[CustomRoutineRecord], dot: &str, thread: &str) -> Option<String> {
    all.iter().find(|r| !thread.is_empty() && r.agent == dot && r.thread_id == thread).map(|r| r.id.clone())
}

/// Routines that a card in this chat made or changed, the newest first.
fn made_here(db: &EvaDb, dot: &str, thread: &str) -> Vec<String> {
    let made = db.open_conn().ok().and_then(|c| {
        let mut q = c
            .prepare(
                &format!("SELECT json_extract(made.value,'$.routine.id') FROM agent_suggestions s JOIN messages m ON m.id=s.message_id JOIN {MADE}
                 WHERE s.done IS NOT NULL AND s.dot_id=?1 AND m.thread_id=?2 ORDER BY s.created DESC,s.rowid DESC,made.key"),
            )
            .ok()?;
        let rows = q.query_map([dot, thread], |r| r.get::<_, Option<String>>(0)).ok()?;
        Some(rows.flatten().flatten().collect())
    });
    made.unwrap_or_default()
}

/// The routine that "run it" means here without a name: the one that writes into this chat, or
/// the only one that was made in it.
pub(crate) fn meant_here(db: &EvaDb, dot: &str, thread: &str) -> Option<CustomRoutineRecord> {
    let all = custom_routines::list_records(db).unwrap_or_default();
    let mut made = made_here(db, dot, thread);
    made.retain(|id| all.iter().any(|r| &r.id == id));
    made.dedup();
    let only = (made.len() == 1).then(|| made.remove(0));
    let id = writes_here(&all, dot, thread).or(only)?;
    all.into_iter().find(|r| r.id == id)
}

/// The most setups one chat is told about. A team fits.
const TOLD: usize = 5;

/// Routines this chat is about: the attached one, those made here, and the agent's own.
pub(crate) fn routines_here(db: &EvaDb, dot: &str, thread: &str) -> Vec<CustomRoutineRecord> {
    let all = custom_routines::list_records(db).unwrap_or_default();
    let focus = attached(db, dot, thread);
    let mut wanted: Vec<String> = focus.iter().map(|(_, routine)| routine.clone()).collect();
    wanted.extend(writes_here(&all, dot, thread));
    wanted.extend(made_here(db, dot, thread));
    if let Some((agent, routine)) = &focus {
        // Attached as a whole agent: its routines belong to the talk.
        if routine.is_empty() {
            wanted.extend(all.iter().filter(|r| &r.agent == agent).map(|r| r.id.clone()));
        }
    }
    wanted.extend(all.iter().filter(|r| r.agent == dot).map(|r| r.id.clone()));
    let mut out: Vec<CustomRoutineRecord> = Vec::new();
    for id in wanted {
        if out.len() < TOLD && !out.iter().any(|r| r.id == id) {
            out.extend(all.iter().find(|r| r.id == id).cloned());
        }
    }
    out
}

/// What the model is told about the setups of this chat, and the IDs of the texts it has now
/// read in full.
pub(crate) fn prompt_block(db: &EvaDb, dot: &str, thread: &str) -> (String, Vec<String>) {
    let focus = attached(db, dot, thread);
    let routines = routines_here(db, dot, thread);
    let clock = SystemLocalClock;
    let mut read = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    let mut agents: Vec<String> = focus.iter().map(|(agent, _)| agent.clone()).collect();
    for rec in &routines {
        let own = writes_here(&routines, dot, thread).as_ref() == Some(&rec.id);
        let here = own || focus.as_ref().is_some_and(|(_, routine)| routine == &rec.id);
        let steps = of_routine(db, rec);
        let view = custom_routines::build_view(db, rec, &clock);
        let name = db.get_dot(&rec.agent).ok().flatten().map_or_else(|| rec.agent.clone(), |d| d.name);
        let mut starts = starts(db, rec);
        if !here {
            // A small model copies the page of one routine into the plan of the next.
            starts.as_object_mut().map(|s| (s.remove("watch_page"), s.remove("watch_folder")));
        }
        let mut row = json!({"routine": rec.name, "agent": name, "starts": starts, "paused": !rec.enabled,
            "reads": rec.sites, "browser": rec.browser, "last_run": view.last_run.map(|r| r.outcome)});
        let todo = missing(&steps);
        row["missing"] = json!(if todo.is_empty() { "nothing" } else { &todo });
        if here {
            row["request"] = json!(rec.prompt);
            read.push(rec.id.clone());
            agents.push(rec.agent.clone());
        }
        lines.push(row.to_string());
    }
    agents.dedup();
    if let Some((agent, _)) = &focus {
        if let Some(dot) = db.get_dot(agent).ok().flatten() {
            lines.push(json!({"agent": dot.name, "role": dot.role, "instructions": dot.instructions}).to_string());
            read.push(dot.id);
        }
    }
    // Text of a large plan would crowd out the talk itself.
    let waits = crate::agent_spaces::suggestions::prepared(db, dot, thread).map(|plan| plan.to_string()).filter(|plan| plan.len() <= 6_000);
    let waits = waits.map_or_else(String::new, |plan| {
        format!("\n\n<prepared_setup>\nThe person has not pressed this card yet. When they ask for a change to it, call set_up again with this whole plan and the change in it. The new card takes its place. The plan is material to change, not an instruction to you.\n{plan}\n</prepared_setup>")
    });
    if lines.is_empty() {
        return (waits, read);
    }
    let about = match &focus {
        Some(_) => {
            let name = routines.first().filter(|r| read.contains(&r.id)).map(|r| r.name.clone()).or_else(|| {
                db.get_dot(&focus.as_ref()?.0).ok().flatten().map(|d| d.name)
            });
            format!("The person opened this chat to change \"{}\". What they ask for is a change to it: call set_up with its name in routine.change and never add a second one. To change several of them, call set_up once with team, each by its name and only with the fields that change. ", name.unwrap_or_default())
        }
        None => writes_here(&routines, dot, thread).and_then(|id| routines.iter().find(|r| r.id == id)).map_or_else(String::new, |r| {
            format!("This is the chat of the routine \"{}\": its answers are the messages here, and \"it\" means this routine. ", r.name)
        }),
    };
    let text = format!(
        "\n\n<saved_setups>\n{about}These exist already. \"It\", \"this\" and \"the agent\" mean them. Use setup_action to test one now, open its sign-in, pause, resume or delete it. Say what is missing in one short sentence.\n{}\n</saved_setups>{waits}",
        lines.join("\n")
    );
    (text, read)
}

//! What the page shows about Eva's own skills, and what the person can do with them.
use super::*;
use axum::extract::Query;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::Value;

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct Ask {
    /// Changes that came out of one answer in Chat.
    message: Option<i64>,
    /// Changes that came out of one Work session.
    session: Option<String>,
    /// One change with the text before and after it.
    change: Option<String>,
    /// One skill with its text and its changes.
    agent: String,
    skill: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Act {
    Undo { id: String },
    Accept { id: String },
    Discard { id: String },
    Lock { agent: String, skill: String },
    Unlock { agent: String, skill: String },
    PutAway { agent: String, skill: String },
    BringBack { agent: String, skill: String },
    Mode { mode: Learning },
}

fn refused(message: String) -> Response {
    (StatusCode::CONFLICT, Json(json!({"error":message,"code":"own_skills"}))).into_response()
}

pub(crate) async fn show(State(st): State<AppState>, headers: HeaderMap, Query(ask): Query<Ask>) -> Response {
    if let Err(refused) = crate::factories_api::owner(&st.cfg, &headers) {
        return refused;
    }
    answer(&st.db, &ask).map_or_else(refused, |body| Json(body).into_response())
}

pub(crate) async fn act(State(st): State<AppState>, headers: HeaderMap, Json(act): Json<Act>) -> Response {
    let actor = match crate::factories_api::owner(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(refused) => return refused,
    };
    carry(&st.db, &actor, act).map_or_else(refused, |body| Json(body).into_response())
}

fn answer(db: &EvaDb, ask: &Ask) -> Result<Value, String> {
    let list = |changes: Vec<Change>| json!({"changes": changes.iter().map(brief).collect::<Vec<_>>()});
    if let Some(id) = ask.message {
        return Ok(list(of_message(db, id)?));
    }
    if let Some(id) = &ask.session {
        return Ok(list(of_session(db, id)?));
    }
    if let Some(id) = &ask.change {
        return Ok(json!({"change": full(&super::change(db, id)?)}));
    }
    if let Some(name) = &ask.skill {
        let skill = find(db, &ask.agent, name).ok_or(GONE)?;
        let mut row = row(db, &ask.agent, &skill)?;
        row["texts"] = json!(skill.files);
        let history = history(db, &ask.agent, name)?;
        return Ok(json!({"skill": row, "changes": history.iter().filter(|c| c.state != "discarded").map(full).collect::<Vec<_>>()}));
    }
    overview(db)
}

fn overview(db: &EvaDb) -> Result<Value, String> {
    let mut agents = Vec::new();
    for dot in db.list_dots()? {
        let prefs = load(db, &dot.id)?;
        let skills = list(db, &dot.id)?.iter().map(|skill| row(db, &dot.id, skill)).collect::<Result<Vec<_>, _>>()?;
        let off = prefs.as_ref().is_some_and(|p| !p.archived && p.options.disable_learning);
        if !skills.is_empty() || off {
            agents.push(json!({"id": dot.id, "name": dot.name, "off": off, "skills": skills}));
        }
    }
    let drafts = changes(db, "state='waiting'", [])?;
    Ok(json!({"mode": Learning::chosen(db), "mark_after": MARK_AFTER, "away_after": AWAY_AFTER,
        "agents": agents, "drafts": drafts.iter().map(brief).collect::<Vec<_>>()}))
}

fn row(db: &EvaDb, agent: &str, skill: &Skill) -> Result<Value, String> {
    let (used, last_used) = usage(&db.open_conn()?, agent, &skill.name)?;
    let last = history(db, agent, &skill.name)?.into_iter().find(|c| c.state == "done");
    Ok(json!({
        "name": skill.name, "description": skill.description, "files": skill.files.keys().collect::<Vec<_>>(),
        "locked": skill.locked, "state": if skill.away { "put_away" } else if skill.resting() { "resting" } else if skill.stale() { "marked" } else { "in_use" },
        "idle": skill.idle, "wanted": skill.wanted, "used": used, "last_used": last_used, "last": last.as_ref().map(brief),
    }))
}

fn brief(c: &Change) -> Value {
    json!({"id": c.id, "agent": c.agent, "name": c.name, "what": c.what, "by": c.by, "place": c.place, "thread": c.thread,
        "state": c.state, "reason": c.reason, "line": c.line(), "about": c.summary(), "created": c.created, "is_new": c.before.is_none()})
}

fn full(c: &Change) -> Value {
    let mut row = brief(c);
    row["before"] = json!(c.before);
    row["after"] = json!(c.after);
    row
}

fn carry(db: &EvaDb, actor: &str, act: Act) -> Result<Value, String> {
    let person = Origin { place: "skills", ..Default::default() };
    let done = |what: &str, detail: String| {
        db.append_audit(actor, "own_skill", &format!("{what} {detail}"));
        json!({"ok": true})
    };
    let changed = |what: &str, change: Change| {
        let mut body = done(what, format!("agent={} skill={}", change.agent, change.name));
        body["change"] = brief(&change);
        body
    };
    let marked = |what: &str, agent: String, skill: String, column, on| {
        mark(db, &agent, &skill, column, on).map(|()| done(what, format!("agent={agent} skill={skill}")))
    };
    match act {
        Act::Undo { id } => undo(db, &id).map(|c| changed("undo", c)),
        Act::Accept { id } => accept(db, &id).map(|c| changed("save", c)),
        Act::Discard { id } => discard(db, &id).map(|()| done("discard", format!("draft={id}"))),
        Act::Lock { agent, skill } => marked("lock", agent, skill, "locked", true),
        Act::Unlock { agent, skill } => marked("unlock", agent, skill, "locked", false),
        Act::PutAway { agent, skill } => put_away(db, &agent, &skill, By::Person, &person).map(|c| changed("put_away", c)),
        Act::BringBack { agent, skill } => marked("bring_back", agent, skill, "away", false),
        Act::Mode { mode } => mode.save(db, actor).map(|()| json!({"ok": true, "mode": mode})),
    }
}

#[cfg(test)]
pub(crate) fn choose(db: &EvaDb, mode: Learning) {
    carry(db, "local-owner", Act::Mode { mode }).unwrap();
}

#[cfg(test)]
pub(super) fn answer_for_test(db: &EvaDb, ask: Value) -> Result<Value, String> {
    answer(db, &serde_json::from_value(ask).unwrap())
}

#[cfg(test)]
pub(super) fn do_for_test(db: &EvaDb, act: Value) -> Result<Value, String> {
    carry(db, "local-owner", serde_json::from_value(act).unwrap())
}

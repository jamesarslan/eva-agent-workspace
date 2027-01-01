//! A skill given to one agent or one project with a press on its card. An agent with its own list
//! of skills gets it on that list. For every other agent, and for a project, the name is kept here,
//! so a newer version of the skill stays given.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum To {
    Agent(String),
    Project(String),
}

const GONE: &str = "This agent or project is no longer there. Refresh the page.";
const BUSY: &str = "This agent is answering. Wait for it to finish, then press again.";

pub(super) fn init(c: &rusqlite::Connection) -> Result<(), String> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS market_skill_given(
            name TEXT NOT NULL COLLATE NOCASE, kind TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY(name,kind,id)
        );",
    ).map_err(|_| STORAGE.into())
}

impl To {
    fn parts(&self) -> (&'static str, &str) {
        match self {
            Self::Agent(id) => ("agent", id),
            Self::Project(id) => ("project", id),
        }
    }
    /// The name the person knows.
    pub(super) fn label(&self, db: &EvaDb) -> Result<String, String> {
        match self {
            Self::Agent(id) => db.get_dot(id)?.filter(|a| a.enabled).map(|a| a.name),
            Self::Project(id) => crate::projects::get_project(db, id)?.map(|p| p.name),
        }
        .ok_or_else(|| GONE.into())
    }
}

/// Give the installed skill, or take it back. Returns whom it was about.
pub(super) fn set(db: &EvaDb, skill: &Summary, to: &To, on: bool) -> Result<String, String> {
    let label = to.label(db)?;
    let mut c = db.open_conn()?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORAGE)?;
    set_in(&t, skill, to, on)?;
    t.commit().map_err(|_| STORAGE)?;
    Ok(label)
}

pub(super) fn set_in(t: &rusqlite::Transaction<'_>, skill: &Summary, to: &To, on: bool) -> Result<(), String> {
    let prefs = match to {
        To::Agent(id) => agent_spaces::read(t, id)?,
        To::Project(_) => None,
    };
    if prefs.as_ref().is_some_and(|p| p.archived) {
        return Err(GONE.into());
    }
    let (kind, id) = to.parts();
    match prefs.filter(|p| p.options.tools.is_some()) {
        Some(mut prefs) => {
            let busy = t
                .query_row("SELECT EXISTS(SELECT 1 FROM messages WHERE dot_id=?1 AND turn_outcome='running')", [id], |r| r.get::<_, bool>(0))
                .map_err(|_| STORAGE)?;
            if busy {
                return Err(BUSY.into());
            }
            if let Some(tools) = &mut prefs.options.tools {
                tools.skills.retain(|key| *key != skill.key);
                if on {
                    tools.skills.push(skill.key.clone());
                }
                if !tools.valid_selection() {
                    return Err("This agent already has as many skills as it can use.".into());
                }
            }
            agent_spaces::saved::change(t, id, &prefs.options)?;
        }
        None if on => {
            t.execute("INSERT OR IGNORE INTO market_skill_given(name,kind,id) VALUES (?1,?2,?3)", params![skill.name, kind, id]).map_err(|_| STORAGE)?;
        }
        None => {}
    }
    if !on {
        t.execute("DELETE FROM market_skill_given WHERE name=?1 AND kind=?2 AND id=?3", params![skill.name, kind, id]).map_err(|_| STORAGE)?;
    }
    Ok(())
}

/// Skills by lower-case name that this agent has without its own list, or that it has in this project.
pub(super) fn names(db: &EvaDb, agent: Option<&str>, project: Option<&str>) -> BTreeSet<String> {
    let find = || -> Result<BTreeSet<String>, String> {
        let c = db.open_conn()?;
        let mut q = c
            .prepare("SELECT lower(name) FROM market_skill_given WHERE kind='agent' AND id=?1 OR kind='project' AND id=?2")
            .map_err(|_| STORAGE)?;
        let rows = q.query_map([agent.unwrap_or_default(), project.unwrap_or_default()], |r| r.get(0)).map_err(|_| STORAGE)?;
        rows.collect::<Result<_, _>>().map_err(|_| STORAGE.into())
    };
    find().unwrap_or_default()
}

/// Everybody who has a skill this way: the skill's key, "agent" or "project", its id and its name.
pub(super) fn all(c: &rusqlite::Connection) -> Result<Vec<(String, String, String, String)>, String> {
    let mut q = c
        .prepare(
            "SELECT s.summary, g.kind, g.id, coalesce(d.name, p.name, g.id) FROM market_skill_given g JOIN market_skills s ON s.name=g.name
             LEFT JOIN dots d ON g.kind='agent' AND d.id=g.id LEFT JOIN projects p ON g.kind='project' AND p.id=g.id ORDER BY 2,4",
        )
        .map_err(|_| STORAGE)?;
    let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map_err(|_| STORAGE)?;
    rows.map(|row| {
        let (summary, kind, id, name) = row.map_err(|_| STORAGE)?;
        Ok((serde_json::from_str::<Summary>(&summary).map_err(|_| STORAGE)?.key, kind, id, name))
    }).collect()
}

pub(super) fn forget(t: &rusqlite::Connection, name: &str) -> Result<(), String> {
    t.execute("DELETE FROM market_skill_given WHERE name=?1", [name]).map(|_| ()).map_err(|_| STORAGE.into())
}

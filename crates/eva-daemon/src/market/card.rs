//! A signed Chat owner can act on the checked results under a saved answer.
//! The browser names a message. The database supplies the targets and candidates.
use super::*;
use given::To;
use std::path::Path;

const STALE: &str = "This skill card is no longer available here. Ask again in the current chat.";
const TARGET: &str = "Choose the agent or project shown on this skill card.";
const CHANGED: &str = "This project or its access changed. Check the project on the computer running Eva.";

pub(super) fn supported(action: &Action) -> bool {
    matches!(action, Action::Find { .. } | Action::Found { .. } | Action::Holders { .. }
        | Action::Add { .. } | Action::Take { .. })
}

struct Card {
    agent: String,
    project: Option<String>,
    notices: Value,
    index: usize,
}

impl Card {
    fn read(c: &rusqlite::Connection, message: i64) -> Result<Self, String> {
        let (agent, project, folder, saved): (String, Option<String>, Option<String>, String) = c.query_row(
            "SELECT m.dot_id, t.project_id, p.folder, m.notices FROM messages m
             JOIN threads t ON t.id=m.thread_id AND t.dot_id=m.dot_id
             JOIN dots d ON d.id=m.dot_id AND d.enabled=1
             LEFT JOIN projects p ON p.id=t.project_id AND p.shown=1 AND p.sandbox_enabled=0
             WHERE m.id=?1 AND m.sender='assistant' AND t.archived_at IS NULL AND t.deleted_at IS NULL",
            [message], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        ).optional().map_err(|_| STORAGE)?.ok_or(STALE)?;
        let notices: Value = serde_json::from_str(&saved).map_err(|_| STALE)?;
        let index = notices.as_array().ok_or(STALE)?.iter()
            .position(|n| n["kind"] == crate::find_skill::NOTICE && n["data"]["query"].is_string())
            .ok_or(STALE)?;
        let shown = notices[index]["data"]["project"]["id"].as_str();
        let prefs = agent_spaces::read(c, &agent)?;
        if prefs.as_ref().is_some_and(|p| p.archived) || shown != project.as_deref() {
            return Err(STALE.into());
        }
        if let Some(id) = &project {
            let path = Path::new(folder.as_deref().ok_or(CHANGED)?);
            if !path.is_dir() || !crate::projects::is_canonical_folder(path)
                || prefs.as_ref().is_some_and(|p| !p.options.project.is_empty() && p.options.project != *id)
            {
                return Err(CHANGED.into());
            }
        }
        Ok(Self { agent, project, notices, index })
    }

    fn data(&self) -> &Value {
        &self.notices[self.index]["data"]
    }

    fn item(&self, id: &str) -> Result<(), String> {
        self.data()["items"].as_array().is_some_and(|items| items.iter().any(|item| item["id"] == id))
            .then_some(()).ok_or_else(|| STALE.into())
    }

    fn target(&self, to: &To) -> Result<(), String> {
        match to {
            To::Agent(id) if *id == self.agent => Ok(()),
            To::Project(id) if Some(id) == self.project.as_ref() => Ok(()),
            _ => Err(TARGET.into()),
        }
    }
}

pub(super) fn run(db: &EvaDb, message: i64, action: Action, actor: &str) -> Result<Value, String> {
    let mut c = db.open_conn()?;
    let card = Card::read(&c, message)?;
    match action {
        Action::Find { query } if card.data()["query"] == query && card.data()["items"].is_null() => {
            // No lock over the network. Bind only the results of this exact offered search.
            let reply = super::run(db, Action::Find { query }, actor)?;
            let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORAGE)?;
            let mut current = Card::read(&t, message)?;
            if current.data() != card.data() || current.agent != card.agent {
                return Err(STALE.into());
            }
            let data = &mut current.notices[current.index]["data"];
            data["items"] = reply["items"].clone();
            data["problems"] = reply["problems"].clone();
            t.execute("UPDATE messages SET notices=?1 WHERE id=?2",
                params![current.notices.to_string(), message]).map_err(|_| STORAGE)?;
            t.commit().map_err(|_| STORAGE)?;
            Ok(reply)
        }
        Action::Found { id } => {
            card.item(&id)?;
            let mut reply = super::run(db, Action::Found { id }, actor)?;
            // The desktop library's separate install and replace actions are unavailable here.
            if let Some(fields) = reply.as_object_mut() { fields.remove("token"); }
            Ok(reply)
        }
        Action::Holders { ids } if ids.len() <= 6 => {
            for id in &ids { card.item(id)?; }
            let mut reply = find::state(db, &ids)?;
            let agent = format!("agent:{}", card.agent);
            let project = card.project.map(|id| format!("project:{id}"));
            for id in ids {
                if let Some(to) = reply["items"].get_mut(&id).and_then(|row| row["to"].as_array_mut()) {
                    to.retain(|v| *v == agent || project.as_ref().is_some_and(|p| v == p));
                }
            }
            Ok(reply)
        }
        Action::Add { id, to } => change(db, message, card, actor, &id, &to, true),
        Action::Take { id, to } => change(db, message, card, actor, &id, &to, false),
        _ => Err(STALE.into()),
    }
}

fn change(db: &EvaDb, message: i64, card: Card, actor: &str, id: &str, to: &To, on: bool) -> Result<Value, String> {
    card.item(id)?;
    card.target(to)?;
    let label = to.label(db)?;
    let (package, summary) = if on {
        find::for_add(db, id)?
    } else {
        let package = find::package(db, id)?;
        let summary = package.summary(None)?;
        (package, summary)
    };
    // Recheck the live chat and target, then install and assign as one change.
    let mut c = db.open_conn()?;
    let t = c.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_| STORAGE)?;
    let current = Card::read(&t, message)?;
    current.item(id)?;
    current.target(to)?;
    let installed: Option<String> = t.query_row("SELECT digest FROM market_skills WHERE name=?1 COLLATE NOCASE",
        [&summary.name], |r| r.get(0)).optional().map_err(|_| STORAGE)?;
    match installed {
        Some(digest) if digest == summary.digest => {}
        None if on => insert(&t, &package, &summary)?,
        _ => return Err("The library changed. Review the current skill on the computer running Eva.".into()),
    }
    given::set_in(&t, &summary, to, on)?;
    t.commit().map_err(|_| STORAGE)?;
    db.append_audit(actor, if on { "add_skill" } else { "take_skill" }, &format!("digest={} to={label}", summary.digest));
    Ok(json!({"ok":true,"summary":summary,"label":label}))
}

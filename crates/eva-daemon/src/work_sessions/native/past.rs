//! Earlier chats in a Work session with Eva Native: search in this project's chats with the agent,
//! and reading on in the chat that started the session. As in Chat, both are for the owner only and
//! only while the agent may use its recall.
use super::*;
use crate::agent_spaces::{recall::HistoryTool, Preferences};
use eva_harness::Tool;

pub(super) fn tools(live: &LiveWorkSession, cfg: &EvaConfig, dot: &str, agent: Option<&Preferences>) -> Vec<Box<dyn Tool>> {
    let writer = live.inner.lock().ok().and_then(|inner| inner.grant_owner.clone());
    let owner = writer.is_some_and(|actor| crate::memory::memory_owner(cfg, &actor));
    let Some(agent) = agent.filter(|agent| owner && !agent.archived && agent.options.recall) else { return Vec::new() };
    let mut db = live.db.clone();
    // Both tools check these two themselves: the owner writes here, and the agent may look back.
    db.direct_chat = true;
    db.agent = Some(agent.clone());
    let origin = crate::open_folder::origin(&db, &live.id).filter(|(who, _)| who == dot).map(|(_, chat)| chat);
    let (dot, project) = (dot.to_string(), live.project_id.clone().unwrap_or_default());
    let read = crate::chat_references::ReadChat {
        db: db.clone(), dot: dot.clone(), project: project.clone(), thread: live.id.clone(), origin: origin.clone(),
    };
    let search = HistoryTool { db, dot, project, thread: origin.unwrap_or_default() };
    read.offer().into_iter().chain([Box::new(search) as Box<dyn Tool>]).collect()
}

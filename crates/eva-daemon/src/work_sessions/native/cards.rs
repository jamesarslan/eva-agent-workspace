//! Cards under an answer of Eva Native in Work. A tool leaves a notice with a kind, one sentence and
//! what the card shows, just as in Chat. It becomes one `card` event after the answer, so it is there
//! again when the session is opened later. The web interface draws it in `ui/message-cards.js`.
use super::*;
use crate::connect_card::ConnectApp;
use crate::db::MessageNotice;
use crate::find_skill::FindSkill;
use eva_harness::Tool;
use std::sync::Mutex;

const PROMPT: &str = "\n\nWhen the work cannot be done without an app, a search, a browser or a skill you do not have, call connect_app or find_skill in this turn to show its card, then say in one sentence what is missing. The app for a browser is Playwright. Offer nothing the work can do without.";

#[derive(Clone, Default)]
pub(super) struct Cards(pub(super) Arc<Mutex<Vec<MessageNotice>>>);

impl Cards {
    /// A person has to answer a card, so a session of a Work plan has none.
    pub(super) fn offered(live: &LiveWorkSession) -> bool {
        live.assignment.is_none()
    }

    pub(super) fn prompt(live: &LiveWorkSession) -> &'static str {
        if Self::offered(live) { PROMPT } else { "" }
    }

    /// The tools that show a card. `ready`: the apps the agent can use now, which need none.
    pub(super) fn tools(&self, live: &LiveWorkSession, prompt: &str, ready: Vec<(String, String)>) -> Vec<Box<dyn Tool>> {
        if !Self::offered(live) {
            return Vec::new();
        }
        let said = said(live, prompt);
        let project = live.project_id.clone().map(|id| (id, live.project_name.clone()));
        vec![
            Box::new(FindSkill { db: live.db.clone(), notices: Arc::clone(&self.0), said: said.clone(), project, can_write: true }),
            Box::new(ConnectApp::new(&live.db, &self.0, said).with_apps(ready)),
        ]
    }

    pub(super) fn show(&self, live: &LiveWorkSession) {
        for notice in self.0.lock().map(|mut list| std::mem::take(&mut *list)).unwrap_or_default() {
            live.append_event("card", json!(notice));
        }
    }
}

/// The person's own messages of this session, the newest first.
fn said(live: &LiveWorkSession, now: &str) -> Vec<String> {
    let earlier = live.db.open_conn().and_then(|conn| {
        let mut rows = conn
            .prepare("SELECT payload_json FROM work_session_events WHERE session_id = ?1 AND kind = 'user_message' ORDER BY seq DESC LIMIT 30")
            .map_err(|e| e.to_string())?;
        let found = rows.query_map([&live.id], |r| r.get::<_, String>(0)).map_err(|e| e.to_string())?;
        Ok(found.flatten().collect::<Vec<_>>())
    });
    let earlier = earlier.unwrap_or_default().into_iter().filter_map(|raw| {
        serde_json::from_str::<Value>(&raw).ok()?["message"].as_str().map(str::to_string)
    });
    std::iter::once(now.to_string()).chain(earlier.filter(|text| text != now)).collect()
}

//! Another mode for a chat while its turn runs. The page sends the mode with each message; a change
//! in between counts from the next step, and answers what waits when the new mode allows it.
use crate::agent_spaces::access::Access;
use crate::asking_off::{self, Peer, Scope};
use crate::db::EvaDb;
use crate::AppState;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct ChosenState {
    modes: HashMap<Scope, Access>,
    generations: HashMap<Scope, u64>,
}

/// The mode chosen for a turn that runs, by its chat, plus a per-chat generation bumped on mode
/// and approval resets so stale pending cards cannot persist scoped grants.
#[derive(Clone, Default)]
pub(crate) struct Chosen(Arc<Mutex<ChosenState>>);

impl Chosen {
    fn with<T>(&self, act: impl FnOnce(&mut ChosenState) -> T) -> T {
        act(&mut self.0.lock().unwrap_or_else(|e| e.into_inner()))
    }
    pub(crate) fn of(&self, scope: &Scope) -> Option<Access> {
        self.with(|state| state.modes.get(scope).copied())
    }
    /// A new turn brings its own mode along.
    pub(crate) fn forget(&self, scope: &Scope) {
        self.with(|state| state.modes.remove(scope));
    }
    pub(crate) fn choose(&self, scope: &Scope, access: Access) {
        self.with(|state| {
            state.modes.insert(scope.clone(), access);
            let generation = state.generations.entry(scope.clone()).or_insert(0);
            *generation = generation.wrapping_add(1);
        });
    }
    pub(crate) fn generation(&self, scope: &Scope) -> u64 {
        self.with(|state| state.generations.get(scope).copied().unwrap_or(0))
    }
    pub(crate) fn bump(&self, scope: &Scope) {
        self.with(|state| {
            let generation = state.generations.entry(scope.clone()).or_insert(0);
            *generation = generation.wrapping_add(1);
        });
    }
}

/// The mode for the next turn of a chat. What a person chose stays with the chat, so one that is
/// opened again never asks less than before. `sent` came with the message, and `free` says that
/// another mode than the strictest could be chosen: at the level Safe nobody chose that one.
pub(crate) fn for_turn(db: &EvaDb, dot: &str, thread: &str, sent: Access, free: bool) -> Access {
    match (sent, word(sent)) {
        (_, Some(word)) => {
            if free {
                keep(db, dot, thread, word);
            }
            sent
        }
        (Access::Usual, _) => {
            let kept = db.get_thread(thread).ok().flatten().filter(|chat| chat.dot_id == dot).and_then(|chat| chat.asks);
            kept.map(|word| Access::parse(Some(&word))).filter(|kept| word(*kept).is_some()).unwrap_or(sent)
        }
        _ => sent,
    }
}

fn word(access: Access) -> Option<&'static str> {
    match access {
        Access::Strict => Some("strict"),
        Access::Ask => Some("ask"),
        Access::Edits => Some("edits"),
        Access::Smart => Some("smart"),
        _ => None,
    }
}

fn keep(db: &EvaDb, dot: &str, thread: &str, word: &str) {
    if let Ok(conn) = db.open_conn() {
        if conn
            .execute("UPDATE threads SET asks=?3 WHERE id=?2 AND dot_id=?1 AND asks IS NOT ?3", [dot, thread, word])
            .unwrap_or(0)
            > 0
        {
            let _ = db.clear_scoped_chat_session_allows(dot, thread);
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Choice {
    dot_id: String,
    #[serde(default)]
    thread_id: String,
    mode: String,
}

/// `POST /api/chat-mode`: one of `strict`, `ask`, `edits` and `smart`. It ends "Allow everything".
pub(crate) async fn api_choose(State(st): State<AppState>, peer: Peer, headers: HeaderMap, Json(choice): Json<Choice>) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !asking_off::owner_here(&st.cfg, peer, &headers, &actor) {
        return asking_off::refuse(StatusCode::FORBIDDEN, "not_the_owner_here", "Only you, signed in on the computer that runs Eva, can change this.");
    }
    let access = Access::parse(Some(&choice.mode));
    if word(access).is_none() || choice.dot_id.trim().is_empty() {
        return asking_off::refuse(StatusCode::BAD_REQUEST, "bad_request", "Choose strict, ask, edits or smart for one chat.");
    }
    let scope = Scope::chat(&choice.dot_id, &choice.thread_id);
    if st.db.ask_again(&scope) {
        st.db.append_audit(&actor, "asking_on", &format!("chat {} changed to {}", choice.thread_id, choice.mode));
    }
    st.db.chosen_access.choose(&scope, access);
    if let Some(word) = word(access) {
        keep(&st.db, &choice.dot_id, &choice.thread_id, word);
    }
    let db = st.db.clone();
    let _ = tokio::task::spawn_blocking(move || crate::approvals_exec::answer_waiting(&db, &scope, access.mode())).await;
    Json(json!({"mode": choice.mode})).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_that_is_opened_again_never_asks_less_than_it_did() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("test.db")).unwrap();
        let chat = db.create_thread_in_project("eva", "Demo", None).unwrap().id;
        let turn = |sent, free| for_turn(&db, "eva", &chat, sent, free);
        assert_eq!(turn(Access::Usual, true), Access::Usual, "nobody chose a mode");
        // At the level Safe the page sends the strictest one, which nobody chose.
        assert_eq!((turn(Access::Strict, false), turn(Access::Usual, true)), (Access::Strict, Access::Usual));
        for chosen in [Access::Strict, Access::Ask, Access::Edits, Access::Smart] {
            assert_eq!((turn(chosen, true), turn(Access::Usual, true)), (chosen, chosen));
        }
        turn(Access::Ask, true);
        assert_eq!(db.get_thread(&chat).unwrap().unwrap().asks.as_deref(), Some("ask"));
        // A phone or a bot sends none, and the full access of an agent is no choice for one chat.
        assert_eq!((turn(Access::Each, true), turn(Access::Full, true), turn(Access::Usual, true)), (Access::Each, Access::Full, Access::Ask));
        assert_eq!(for_turn(&db, "scout", &chat, Access::Usual, true), Access::Usual, "a chat of another agent");
    }
}

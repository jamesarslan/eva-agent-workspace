//! What this Eva does when another Eva of the same owner asks: a few fixed things, by id, and the
//! questions and work of `look` and `work`.
//! Every request came through SSH and the `eva` command of this computer's owner.
pub(super) mod look;
pub(crate) mod work;

use crate::agent_spaces::copy::{Bundle, No, Outline};
use crate::custom_routines::{self, SystemLocalClock};
use super::here::Here;
use crate::AppState;
use axum::http::StatusCode;
use eva_machines::other_eva::{id_ok, line, ASK_AGAIN, look::{Found, Look}, work::{No as NoWork, Work}};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;

/// Who did it, in the activity log of this Eva and for the sessions that were started this way.
pub(super) const ACTOR: &str = "another-eva";
/// This Eva does not know the request. The one that asked is newer and tells its owner to update.
pub(super) const UNKNOWN: &str = "unknown";
/// Work, and a look at a terminal, is taken only from the `eva` command here, not from somebody with
/// the sign-in token.
pub(super) const ONLY_BY_COMMAND: &str = "only_by_command";

/// In a request of an Eva whose owner said yes to free work here. Without it everything asks as usual.
pub(super) const FREELY: &str = "freely";
/// In a request of an Eva that reads today's answers, see [`CAN_WHOLE`](eva_machines::other_eva::work::CAN_WHOLE).
/// Sent only to one that says the same of itself, because an older one refuses a word that it does
/// not know.
pub(super) const WHOLE: &str = "whole";
/// The owner took the yes back here, so the Eva that asks has to ask them first.
pub(super) const ASKS_FIRST: &str = "asks_first";

/// The words of [`Overview::can`](eva_machines::other_eva::Overview::can) that are true of this Eva.
pub(super) fn can(local_work: bool) -> Vec<String> {
    let local = if local_work { work::LOCAL } else { &[] };
    look::CAN.iter().chain(local).chain(work::CHAT).chain(&[line::CAN]).map(|word| word.to_string()).collect()
}

/// A request from another Eva, read and checked.
pub(super) enum Asked {
    Fixed(Ask),
    Look(Look),
    Work(Work),
}

impl Asked {
    /// Or what to answer to a request that is none.
    pub fn read(body: Value) -> Result<Self, Value> {
        let word = body["do"].as_str().unwrap_or_default().to_string();
        let read = match word.as_str() {
            "" => None,
            word if Look::VERBS.contains(&word) => serde_json::from_value(body).ok().filter(Look::ok).map(Self::Look),
            word if Work::VERBS.contains(&word) => serde_json::from_value(body).ok().filter(Work::ok).map(Self::Work),
            word if Ask::VERBS.contains(&word) => serde_json::from_value(body).ok().map(Self::Fixed),
            _ => return Err(json!({"no": UNKNOWN})),
        };
        read.ok_or_else(|| json!({"no": No::Unreadable}))
    }

    /// Copies, work and the text of a terminal need the computer's own socket. This is the answer
    /// when they came another way. The other requests can do no more than the sign-in token already may.
    pub fn only_by_socket(&self) -> Option<Value> {
        match self {
            Self::Fixed(ask) => ask.is_copy().then(|| json!({"no": No::NotAllowed})),
            // The sign-in opens the chats here as well.
            Self::Work(ask) if ask.is_chat() => None,
            Self::Look(Look::ScreenText { .. }) | Self::Work(_) => Some(json!({"no": ONLY_BY_COMMAND})),
            Self::Look(_) => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Ask {
    RoutineOn { id: String },
    RoutineOff { id: String },
    RoutineRun { id: String },
    SessionStop { id: String },
    /// The owner took their yes to free work back there.
    AskAgain,
    /// The owner opens this Eva from there. See `open_eva`.
    Open,
    /// The `eva` command here did a step of connecting computers with each other. For the activity
    /// log only; `eva other-eva --introduce` has done the work.
    Introduced { done: bool },
    AgentSend { id: String },
    AgentCheck { outline: Value },
    AgentReceive { copy: Value, stamp: String },
}

impl Ask {
    const VERBS: [&str; 10] =
        ["routine_on", "routine_off", "routine_run", "session_stop", ASK_AGAIN, "agent_send", "agent_check", "agent_receive", "open", "introduced"];

    fn is_copy(&self) -> bool {
        matches!(self, Self::AgentSend { .. } | Self::AgentCheck { .. } | Self::AgentReceive { .. })
    }

    fn id(&self) -> Option<&str> {
        match self {
            Self::RoutineOn { id }
            | Self::RoutineOff { id }
            | Self::RoutineRun { id }
            | Self::SessionStop { id }
            | Self::AgentSend { id } => Some(id),
            Self::AgentCheck { .. } | Self::AgentReceive { .. } | Self::AskAgain | Self::Open | Self::Introduced { .. } => None,
        }
    }
}

/// Everything that arrives from another Eva. `by_command` says that it came through the `eva`
/// command of this computer and not with the sign-in token.
pub(super) async fn received(st: AppState, mut body: Value, by_command: bool) -> Value {
    // Only an explicit true carries the other owner's free-work choice.
    // A false value or a malformed field must never grant it by its presence.
    let mut says = |word| body.as_object_mut().is_some_and(|ask| ask.remove(word) == Some(Value::Bool(true)));
    let (freely, whole) = (says(FREELY), says(WHOLE));
    let ask = match Asked::read(body) {
        Ok(ask) => ask,
        Err(no) => return no,
    };
    if let Some(no) = ask.only_by_socket().filter(|_| !by_command) {
        return no;
    }
    if freely && super::free::here(&st.db).is_none() {
        return json!({"no": ASKS_FIRST});
    }
    answer(st, ask, freely, whole).await
}

pub(super) async fn answer(st: AppState, ask: Asked, freely: bool, whole: bool) -> Value {
    match ask {
        Asked::Fixed(ask) => fixed(st, ask).await,
        Asked::Look(ask) => envelope(&look::answer(&st.cfg, &st.db, ask).await.map(Found::fit)),
        Asked::Work(ask) => {
            // Whoever knows the chats reads the answers of today.
            let whole = whole || ask.is_chat();
            match Here::of(&st, freely).map(|here| here.shown(whole)) {
            // The connection can break while this goes on. It still has to end, and to be written down.
            Some(here) => match tokio::spawn(here.work(ACTOR.into(), ask)).await {
                Ok(done) if whole => envelope(&done),
                Ok(done) => envelope(&done.map(|done| done.as_before()).map_err(NoWork::as_before)),
                Err(_) => json!({"no": No::Failed}),
            },
            None => json!({"no": No::Failed}),
            }
        }
    }
}

/// How the answer to a question or to work is sent.
pub(super) fn envelope(answer: &Result<impl Serialize, impl Serialize>) -> Value {
    match answer {
        Ok(answer) => json!({"ok": true, "answer": answer}),
        Err(no) => json!({"no": no}),
    }
}

async fn fixed(st: AppState, ask: Ask) -> Value {
    if ask.id().is_some_and(|id| !id_ok(id)) {
        return json!({"no": No::Gone});
    }
    let done = match ask {
        Ask::SessionStop { id } => stop(&st, &id).await,
        other => tokio::task::spawn_blocking(move || now(&st, other)).await.unwrap_or(Err(No::Failed)),
    };
    done.unwrap_or_else(|no| json!({"no": no}))
}

async fn stop(st: &AppState, id: &str) -> Result<Value, No> {
    let manager = Arc::clone(st.work_sessions.as_ref().ok_or(No::Gone)?);
    if manager.get_live(id).is_none() {
        return Err(No::Gone);
    }
    // The connection can break while the agent stops. The session still has to end completely.
    let id = id.to_string();
    let ended = tokio::spawn(async move { manager.end_session(ACTOR, &id).await.map(drop) });
    ended.await.map_err(|_| No::Failed)?.map_err(|_| No::Failed)?;
    Ok(json!({"ok": true}))
}

fn now(st: &AppState, ask: Ask) -> Result<Value, No> {
    let (cfg, db) = (&st.cfg, &st.db);
    match ask {
        Ask::RoutineOn { id } => switch(st, &id, true),
        Ask::RoutineOff { id } => switch(st, &id, false),
        Ask::RoutineRun { id } => {
            let loader = crate::harness_chat::default_plugin_loader(&db.data_dir());
            match custom_routines::run_now(cfg, db, &id, &SystemLocalClock, loader, ACTOR) {
                Ok(_) => Ok(json!({"ok": true})),
                Err((StatusCode::NOT_FOUND, _)) => Err(No::Gone),
                Err((StatusCode::CONFLICT, _)) => Err(No::AlreadyRunning),
                Err(_) => Err(No::Failed),
            }
        }
        Ask::AskAgain => {
            crate::asking_off::others_ask_again(st);
            db.append_audit(ACTOR, "asking_on", "sessions of other Evas");
            Ok(json!({"ok": true}))
        }
        Ask::AgentSend { id } => {
            let copy = Bundle::pack(db, &id)?;
            db.append_audit(ACTOR, "agent_copy_read", &format!("agent={id}"));
            Ok(json!({"ok": true, "copy": copy}))
        }
        Ask::AgentCheck { outline } => {
            let plan = Outline::read(outline)?.plan(cfg, db, &SystemLocalClock)?;
            Ok(json!({"ok": true, "plan": plan}))
        }
        Ask::AgentReceive { copy, stamp } => {
            let received = Bundle::read(db, copy)?.receive(cfg, db, &SystemLocalClock, &stamp)?;
            super::note_received(db, ACTOR, &received);
            Ok(json!({"ok": true, "received": received}))
        }
        Ask::Introduced { done } => {
            eva_local::invalidate_machines_cache();
            db.append_audit(ACTOR, "computers_connected", if done { "A key was added for another computer, or a computer was saved" } else { "It was asked for and did not work" });
            Ok(json!({"ok": true}))
        }
        Ask::Open => Ok(crate::open_eva::there::answer(st)),
        Ask::SessionStop { .. } => Err(No::Failed),
    }
}

fn switch(st: &AppState, id: &str, on: bool) -> Result<Value, No> {
    match custom_routines::switch(&st.db, id, on, ACTOR) {
        Ok(true) => Ok(json!({"ok": true})),
        Ok(false) => Err(No::Gone),
        Err(_) => Err(No::Failed),
    }
}

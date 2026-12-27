//! A follow-up for this particular answer. The page keeps its queue until the harness
//! has taken the words between steps. This never stops a tool or answers an approval.
use super::{open, registry, Shown};
use crate::{activity::TurnRecorder, asking_off, db::EvaDb, AppState};
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use eva_harness::{HarnessError, Message, Session};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request {
    #[serde(default)]
    thread_id: String,
    turn_id: String,
    submission_id: String,
    message: String,
}

#[derive(Default)]
pub(super) struct Inbox {
    waiting: Option<(Request, oneshot::Sender<Value>)>,
    seen: HashSet<String>,
}

pub(crate) struct Input<'a> {
    live: Arc<Mutex<Shown>>,
    recorder: &'a TurnRecorder,
}

/// Only a direct native chat with a live stream can make this offer.
pub(crate) fn offer<'a>(dot: &str, thread: &str, recorder: &'a TurnRecorder) -> Option<Input<'a>> {
    let live = registry().get(&(dot.into(), thread.into())).cloned()?;
    {
        let mut shown = open(&live);
        if shown.finished || shown.started["turn_id"] != recorder.id() {
            return None;
        }
        shown.steering = Some(Inbox::default());
    }
    recorder.news("steer", json!({"turn_id": recorder.id(), "ready": true}));
    Some(Input { live, recorder })
}

impl Drop for Input<'_> {
    fn drop(&mut self) {
        // A turn out of steps or stopped by the person releases the sender with accepted=false.
        open(&self.live).steering = None;
    }
}

fn submit(dot: &str, input: Request) -> Option<oneshot::Receiver<Value>> {
    let live = registry().get(&(dot.into(), input.thread_id.clone())).cloned()?;
    let mut shown = open(&live);
    if shown.finished
        || shown.started["turn_id"] != input.turn_id
        || shown.latest.iter().any(|(name, data)| {
            *name == "activity"
                && (matches!(data["state"].as_str(), Some("approval" | "questions"))
                    || data["running"] == false
                    || data["pending_questions"].as_array().is_some_and(|q| !q.is_empty()))
        })
    {
        return None;
    }
    let inbox = shown.steering.as_mut()?;
    if inbox.waiting.is_some() || !inbox.seen.insert(input.submission_id.clone()) {
        return None;
    }
    let (done, result) = oneshot::channel();
    inbox.waiting = Some((input, done));
    Some(result)
}

pub(crate) async fn send(
    State(st): State<AppState>,
    peer: asking_off::Peer,
    headers: HeaderMap,
    Path(dot): Path<String>,
    Json(input): Json<Request>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    if !asking_off::owner_here(&st.cfg, peer, &headers, &actor) {
        return asking_off::refuse(
            StatusCode::FORBIDDEN,
            "not_the_owner_here",
            "Only the owner at this computer can add to a running turn.",
        );
    }
    if input.submission_id.trim().is_empty() || input.submission_id.len() > 128 || input.message.trim().is_empty() {
        return asking_off::refuse(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Choose a queued message with text.",
        );
    }
    let accepted = match submit(&dot, input) {
        Some(result) => result.await.ok(),
        None => None,
    };
    Json(accepted.unwrap_or_else(|| json!({"accepted": false}))).into_response()
}

impl Input<'_> {
    pub(crate) fn take(&mut self, db: &EvaDb, session: &mut Session, actor: &str) -> Result<bool, HarnessError> {
        let next = open(&self.live)
            .steering
            .as_mut()
            .and_then(|inbox| inbox.waiting.take());
        let Some((request, done)) = next else { return Ok(false) };
        if self.recorder.cancel().is_stopped() {
            return Ok(false);
        }
        let safe = db.secrets_vault.obfuscate_if_enabled(db, request.message.trim());
        let message = db.secrets_vault.scrub_output(&safe.text);
        // Keep one question and one answer for history, editing and retry. The native session
        // records the exact place where the new words arrived, after all pending tool results.
        let mut connection = db.open_conn().map_err(HarnessError::Session)?;
        let tx = connection
            .transaction()
            .map_err(|e| HarnessError::Session(e.to_string()))?;
        let content: String = tx
            .query_row(
                "UPDATE messages SET content = CASE WHEN content='' THEN ?1 ELSE content || char(10,10) || ?1 END
             WHERE turn_id=?2 AND sender='user' AND turn_outcome='running' RETURNING content",
                rusqlite::params![message, self.recorder.id()],
                |row| row.get(0),
            )
            .map_err(|e| HarnessError::Session(e.to_string()))?;
        db.append_audit_on(&tx, actor, "chat_steer", &format!("turn={}", self.recorder.id()))
            .map_err(HarnessError::Session)?;
        let end = session.end()?;
        session.append_message(Message::user(message))?;
        if let Err(e) = tx.commit() {
            session.back_to(end)?;
            return Err(HarnessError::Session(e.to_string()));
        }
        let ack = json!({"accepted": true, "turn_id": self.recorder.id(), "submission_id": request.submission_id, "content": content});
        self.recorder.news("steered", ack.clone());
        let _ = done.send(ack);
        Ok(true)
    }
}

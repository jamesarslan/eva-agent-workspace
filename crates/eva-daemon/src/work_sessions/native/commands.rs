//! What the "/" commands of a terminal do in a session of Eva Native.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{json, Value};

use super::super::{adopt, HarnessKind, LiveWorkSession, WorkSessionError, WorkSessionManager};
use crate::config::EvaConfig;
use crate::harness_chat::quiet::{ask, undo_in_progress, Quiet, UndoGuard, BUSY};

const ONLY_NATIVE: &str = "This works in sessions of Eva Native only.";
const OVER: &str = "This session is not open any more. Send a message to go on with it first.";

impl WorkSessionManager {
    pub(crate) fn data_dir(&self) -> std::path::PathBuf {
        self.db.data_dir()
    }

    /// The models that a message in a chat of this agent would get.
    pub(crate) fn chat_lanes(&self, cfg: &EvaConfig, agent: &str, choice: Option<&str>) -> Result<Vec<eva_router::Lane>, String> {
        let mut db = self.db.clone();
        db.agent = crate::agent_spaces::load(&db, agent)?;
        let choice = choice.filter(|choice| choice.starts_with("lane:"));
        let own = if choice.is_none() { crate::agent_spaces::routes::own(cfg, &db, db.agent.as_ref()) } else { None };
        match own {
            Some(own) => own,
            None => crate::local::native_lanes_for_chat(cfg, &db, choice),
        }
    }

    pub(crate) fn is_native(&self, id: &str) -> bool {
        self.live_handle(id).is_some_and(|live| live.harness == HarnessKind::Eva)
    }

    fn native(&self, id: &str) -> Result<(Arc<LiveWorkSession>, Quiet), WorkSessionError> {
        let session = self.get_session(id)?;
        if session.harness != HarnessKind::Eva.as_str() {
            return Err(WorkSessionError::conflict("native_only", ONLY_NATIVE));
        }
        let live = self.live_handle(id).ok_or_else(|| WorkSessionError::conflict("session_not_live", OVER))?;
        let quiet = Quiet::work(&self.db.data_dir(), id, &live.cwd);
        Ok((live, quiet))
    }

    /// The same, but not while a turn runs or a message waits.
    fn idle_native(&self, id: &str) -> Result<(Arc<LiveWorkSession>, Quiet), WorkSessionError> {
        let (live, quiet) = self.native(id)?;
        let busy = {
            let inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.running_turn || !inner.queue.is_empty()
        };
        if busy { Err(WorkSessionError::conflict("busy", BUSY)) } else { Ok((live, quiet)) }
    }

    fn is_working_answer(&self, id: &str, answer: &str) -> bool {
        let Ok(ans) = answer.parse::<i64>() else {
            return false;
        };
        let Ok(conn) = self.db.open_conn() else {
            return false;
        };
        let last_user: Option<i64> = conn
            .query_row(
                "SELECT MAX(seq) FROM work_session_events WHERE session_id = ?1 AND kind = 'user_message'",
                [id],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        let last_end: Option<i64> = conn
            .query_row(
                "SELECT MAX(seq) FROM work_session_events WHERE session_id = ?1 AND kind = 'turn_end'",
                [id],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        last_user.is_some_and(|u| ans >= u) && !last_end.is_some_and(|e| e > ans)
    }

    pub(crate) fn native_change(&self, id: &str, lines: bool) -> Result<Value, WorkSessionError> {
        let session = self.get_session(id)?;
        if session.harness != HarnessKind::Eva.as_str() {
            return Ok(json!({"change": null, "busy": false}));
        }
        let live = self.live_handle(id);
        let (running, queued) = live.as_ref().map_or((false, false), |live| {
            let inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            (inner.running_turn, !inner.queue.is_empty())
        });
        let busy = running || queued || undo_in_progress(&format!("work:{id}"));
        let cwd = live
            .as_ref()
            .map(|live| live.cwd.clone())
            .unwrap_or_else(|| PathBuf::from(&session.cwd));
        let mut change = Quiet::work(&self.db.data_dir(), id, &cwd)
            .change(lines, |text| self.db.secrets_vault.scrub_output(text));
        if let Some(ch) = change.as_mut() {
            if running && self.is_working_answer(id, &ch.answer) {
                ch.working = true;
            }
        }
        Ok(json!({"change": change, "busy": busy}))
    }

    pub(crate) fn native_undo(
        &self,
        actor: &str,
        id: &str,
        redo: bool,
        look: bool,
        expected: Option<&str>,
        also: &[String],
    ) -> Result<Value, WorkSessionError> {
        let session = self.get_session(id)?;
        if session.harness != HarnessKind::Eva.as_str() {
            return Err(WorkSessionError::conflict("native_only", ONLY_NATIVE));
        }
        if session.open_in_terminal {
            return Err(WorkSessionError::conflict("open_in_terminal", adopt::OPEN));
        }
        let live = self.live_handle(id);
        if let Some(live) = &live {
            let busy = {
                let inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
                inner.running_turn || !inner.queue.is_empty()
            };
            if busy {
                return Err(WorkSessionError::conflict("busy", BUSY));
            }
        }
        let _guard = (!look).then(|| UndoGuard::begin(format!("work:{id}")));
        let cwd = live
            .as_ref()
            .map(|live| live.cwd.clone())
            .unwrap_or_else(|| PathBuf::from(&session.cwd));
        let quiet = Quiet::work(&self.db.data_dir(), id, &cwd);
        let done = quiet.undo(redo, look, expected, also, |text| self.db.secrets_vault.scrub_output(text))?;
        if done.changed_files > 0 {
            let action = if redo { "files_redone" } else { "files_undone" };
            self.db.append_audit(actor, action, &format!("session={id} files={}", done.changed_files));
            if let (Some(live), Some(change)) = (&live, &done.change) {
                live.append_event("status", json!({"state": "files", "change": change.id, "undone": change.undone}));
            }
        }
        Ok(done.body)
    }

    pub(crate) fn native_context(&self, id: &str) -> Result<Value, WorkSessionError> {
        let (live, quiet) = self.native(id)?;
        Ok(json!({"parts": quiet.parts().map_err(not_now)?, "gauges": live.numbers.now()}))
    }

    pub(crate) fn native_aside(&self, cfg: &EvaConfig, id: &str, question: &str) -> Result<Value, WorkSessionError> {
        let (live, quiet) = self.native(id)?;
        let answers = answers(&live, cfg)?;
        Ok(json!({"answer": quiet.aside(question, &answers).map_err(not_now)?}))
    }

    pub(crate) fn native_shorten(&self, cfg: &EvaConfig, actor: &str, id: &str, focus: Option<&str>) -> Result<Value, WorkSessionError> {
        let (live, quiet) = self.idle_native(id)?;
        let done = quiet.shorten(&answers(&live, cfg)?, focus).map_err(not_now)?;
        self.db.append_audit(actor, "work_session_shorten", &format!("session={id}"));
        if let Some(done) = done {
            live.numbers.shortened(done.after);
            live.append_event("status", json!({"state": "info", "text": "The history is shorter now."}));
        }
        Ok(crate::cli_api::shortened(done))
    }

    #[cfg(test)]
    pub(crate) fn mount_test_live(&self, id: &str, running: bool, queued: bool) {
        let row = self.get_session(id).unwrap();
        let live = self.build_live(&row, "local-owner", None).unwrap();
        {
            let mut inner = live.inner.lock().unwrap();
            inner.status = if running { "running" } else { "idle" }.into();
            inner.running_turn = running;
            if queued {
                inner.queue.push_back(super::super::QueuedMessage {
                    id: "q1".into(),
                    mode: "queue".into(),
                    message: "waiting".into(),
                    submission_id: None,
                    created_at: String::new(),
                    held: false,
                    goes_on: false,
                    files: Vec::new(),
                    own: Default::default(),
                });
            }
        }
        self.insert_live(&live);
    }
}

fn answers<'a>(live: &'a Arc<LiveWorkSession>, cfg: &EvaConfig) -> Result<impl Fn(&str, &[(String, String)], &str) -> Option<String> + Sync + 'a, WorkSessionError> {
    let choice = live.choice();
    let (lanes, _) = super::super::session_lineup(cfg, &live.db, &live.id, &choice.preset, true).map_err(not_now)?;
    let mut lanes = choice.with_chosen_effort(lanes);
    crate::agent_profiles::lent::check_accounts(&live.db, &mut lanes).map_err(not_now)?;
    Ok(move |system: &str, history: &[(String, String)], asked: &str| {
        ask(&lanes, "eva", system, history, asked).map(|said| live.db.secrets_vault.scrub_output(&said))
    })
}

fn not_now(why: impl Into<String>) -> WorkSessionError {
    let why = why.into();
    WorkSessionError::conflict(if why == BUSY { "busy" } else { "not_now" }, why)
}

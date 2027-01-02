//! How much a Work session does without asking, and how to change that while it runs.
use super::{
    check_trust_ceiling, HarnessKind, LiveWorkSession, TrustMode, WorkSessionError, WorkSessionManager,
};
use crate::work_policy::{access_label, access_options, TrustModeOption};
use rusqlite::params;
use serde_json::{json, Value};

const FIXED: &str = "This session's access cannot change. Start a new session to choose another one.";
const REVIEWED: &str = "This session does a reviewed job. Start a new session to give it more access.";

impl LiveWorkSession {
    pub(super) fn trust_mode(&self) -> TrustMode {
        *self.access.read().unwrap_or_else(|p| p.into_inner())
    }

    /// The choices for a session that runs, and from when a change counts.
    fn choices(&self, level: eva_worklevel::WorkLevel) -> (Vec<TrustModeOption>, &'static str) {
        let options = access_options(self.harness, level);
        match self.harness {
            HarnessKind::Eva if self.native_tools => (options, "Switch Read only between turns. Other modes count from the next step."),
            HarnessKind::Omp => (options, "Counts from the next edit or command. What OMP reads without asking stays as it was when this session started."),
            HarnessKind::Codex | HarnessKind::Claude => (options, "Counts from your next message."),
            HarnessKind::Acp(_) => (options, "Counts from the next step it asks about. To and from the way that only reads, it counts from your next message."),
            HarnessKind::Eva | HarnessKind::Freehand => (Vec::new(), FIXED),
        }
    }

    fn access_state(&self) -> Value {
        let level = eva_worklevel::current_level(&self.db.data_dir());
        let (options, counts) = self.choices(level);
        let now = self.trust_mode();
        let effective = now.clamped_to(level);
        json!({"trust_mode": now.as_str(), "effective_trust_mode": effective.as_str(), "level": level.as_str(),
            "access": access_label(self.harness, self.native_tools, effective),
            "options": options, "counts": counts, "everything": self.everything().is_some()})
    }

    /// A job that was reviewed before it started keeps the limits of that review.
    fn review_allows(&self, mode: TrustMode) -> Result<(), WorkSessionError> {
        let Some(assignment) = &self.assignment else { return Ok(()) };
        let role = assignment.role(&self.db).map_err(|m| WorkSessionError::conflict("assignment_changed", m))?;
        let asks = role.is_some_and(|role| role.prefs.options.ask_changes);
        if mode == TrustMode::Turbo || asks && matches!(mode, TrustMode::Edits | TrustMode::ExperiencedEngineer) {
            return Err(WorkSessionError::conflict("reviewed_job", REVIEWED));
        }
        Ok(())
    }
}

impl WorkSessionManager {
    pub(crate) fn session_access(&self, id: &str) -> Result<Value, WorkSessionError> {
        Ok(self.running(id)?.access_state())
    }

    /// Change the access of a session that runs. The computer's level stays the limit.
    pub(crate) fn change_access(&self, actor: &str, id: &str, raw: &str) -> Result<Value, WorkSessionError> {
        let live = self.running(id)?;
        let mode = TrustMode::parse(raw).map_err(|m| WorkSessionError::bad_request("invalid_trust_mode", m))?;
        let level = self.current_work_level();
        check_trust_ceiling(mode, level).map_err(WorkSessionError::Forbidden)?;
        let (options, _) = live.choices(level);
        if !options.iter().any(|option| option.id == mode.as_str() && option.allowed) {
            return Err(WorkSessionError::conflict("access_fixed", FIXED));
        }
        live.review_allows(mode)?;
        // The driver builds its tool set at the start of a turn. Hold the same
        // lock that takes a message from the queue until the new mode is in force.
        // Never expand a queued read-only request to a task with write access.
        let mut inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut access = live.access.write().unwrap_or_else(|p| p.into_inner());
        let changed = *access != mode;
        if changed && (*access == TrustMode::ReadOnly || mode == TrustMode::ReadOnly)
            && (inner.running_turn || !inner.queue.is_empty() || !inner.pending_approvals.is_empty()
                || !inner.pending_questions.is_empty() || !inner.parked.is_empty() || inner.goal_running()
                || !inner.going.between_requests())
        {
            return Err(WorkSessionError::conflict("access_busy",
                "Finish or stop the turn and clear any waiting messages before switching Read only."));
        }
        // One mode counts at a time, so another choice ends "Allow everything".
        let save = |mut conn: rusqlite::Connection| -> rusqlite::Result<bool> {
            let tx = conn.transaction()?;
            let revoked = crate::asking_off::revoke(&tx, &live.scope())?;
            if changed {
                tx.execute("UPDATE work_sessions SET trust_mode = ?1 WHERE id = ?2", params![mode.as_str(), id])?;
            }
            tx.commit()?;
            Ok(revoked)
        };
        let revoked = save(self.db.open_conn().map_err(WorkSessionError::Internal)?)
            .map_err(|e| WorkSessionError::Internal(e.to_string()))?;
        *access = mode;
        if changed || revoked {
            inner.clear_grants();
        }
        drop(access);
        drop(inner);
        if revoked {
            self.db.append_audit(actor, "asking_on", &format!("work/{id} changed to {}", mode.as_str()));
            live.show_asking();
        }
        if changed {
            let label = access_label(live.harness, live.native_tools, mode);
            live.append_event("status", json!({"state": "access_changed", "trust_mode": mode.as_str(),
                "access": label, "text": format!("Access changed to {label}.")}));
            self.db.append_audit(actor, "work_session_access", &format!("session={id} trust_mode={}", mode.as_str()));
        }
        Ok(live.access_state())
    }

    fn running(&self, id: &str) -> Result<std::sync::Arc<LiveWorkSession>, WorkSessionError> {
        self.get_live(id).filter(|live| live.is_live())
            .ok_or_else(|| WorkSessionError::conflict("not_running", "Resume this session first."))
    }
}

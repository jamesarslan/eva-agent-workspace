//! Copy an OMP conversation into a second session, or save it as a web page.
use super::*;

const EXPORT_FAILED: &str = "OMP could not save this conversation as a page. Try again.";
const MOST: u64 = 64 * 1024 * 1024;
const COPIED: &str = "This is a copy. The first session stays as it is. Both work in the same folder.";
const ASKS_MORE: &str = "The access choice of the first session was for that session only, so this copy uses the access saved for the project.";

impl WorkSessionManager {
    /// A second session with the same conversation, folder and choices. The first one stays as
    /// it is.
    pub(crate) async fn copy_omp_session(self: &Arc<Self>, actor: &str, id: &str) -> Result<WorkSession, WorkSessionError> {
        let refuse = |text: &str| Err(WorkSessionError::conflict("copy_unavailable", text));
        let row = self.get_session(id)?;
        let source = row.harness_session_id.clone().unwrap_or_default();
        if row.harness != "omp" || !row.model_connection.is_empty() || row.assignment.is_some() || source.is_empty() {
            return refuse("Eva can copy only a session with OMP's own sign-in that did not come from a plan.");
        }
        if self.live_handle(id).is_some_and(|live| live.status() != "idle") {
            return refuse("Wait for the current turn to finish, then copy the session.");
        }
        if !db_has_prior_turns(&self.db, id) {
            return refuse("Send a message first. There is no conversation to copy yet.");
        }
        let copy = format!("ws_{}", &Uuid::new_v4().simple().to_string()[..10]);
        let trust = self.copy_trust(&row).map_err(WorkSessionError::Internal)?;
        let mut extras = omp_extras::Extras::load(&self.db, id).map_err(WorkSessionError::Internal)?;
        extras.copy_of = source;
        self.save_copy(&row, &copy, trust).map_err(WorkSessionError::Internal)?;
        let started = match extras.save(&self.db, &copy) {
            Ok(()) => self.resume_session(actor, &copy).await,
            Err(error) => Err(WorkSessionError::Internal(error)),
        };
        match started {
            Ok(session) => {
                self.db.append_audit(actor, "work_session_copy", &format!("session={copy} from={id}"));
                Ok(session)
            }
            Err(error) => {
                self.forget_copy(&copy);
                Err(error)
            }
        }
    }

    /// Access chosen for one session does not reach its copy. The project's saved access counts
    /// there when it asks more.
    fn copy_trust(&self, row: &WorkSession) -> Result<TrustMode, String> {
        let first = TrustMode::parse(&row.trust_mode)?;
        let once: bool = self.db.open_conn()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_session_events
             WHERE session_id = ?1 AND kind = 'status' AND json_extract(payload_json, '$.session_only') = 1)",
            params![row.id], |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        if !once {
            return Ok(first);
        }
        let profile = match row.project_id.as_deref() {
            Some(project) => db_get_profile(&self.db, project)?,
            None => None,
        };
        let saved = profile.and_then(|p| TrustMode::parse(&p.trust_mode).ok())
            .unwrap_or_else(|| TrustMode::default_for_level(self.current_work_level()));
        Ok(first.min(saved))
    }

    fn save_copy(&self, first: &WorkSession, copy: &str, trust: TrustMode) -> Result<(), String> {
        let mut conn = self.db.open_conn()?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let now = now_iso();
        let title = truncate_title(&format!("Copy of {}", first.title), 80);
        let note = if trust.as_str() == first.trust_mode { COPIED.to_owned() } else { format!("{COPIED} {ASKS_MORE}") };
        tx.execute(
            "INSERT INTO work_sessions (id, project_id, project_name, cwd, harness, preset, trust_mode, advisor,
                worktree, sandbox_enabled, sandbox_backend, status, harness_session_id, title, created_at, updated_at,
                model_override, model_effort)
             SELECT ?1, project_id, project_name, cwd, harness, preset, ?6, advisor,
                worktree, sandbox_enabled, sandbox_backend, 'interrupted', ?2, ?3, ?4, ?4, model_override, model_effort
             FROM work_sessions WHERE id = ?5",
            params![copy, Uuid::new_v4().to_string(), title, now, first.id, trust.as_str()],
        ).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
             SELECT ?1, seq, kind, payload_json, created_at FROM work_session_events WHERE session_id = ?2",
            params![copy, first.id],
        ).map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at)
             SELECT ?1, COALESCE(MAX(seq), 0) + 1, 'status', ?2, ?3 FROM work_session_events WHERE session_id = ?1",
            params![copy, json!({"state":"info", "text":note}).to_string(), now],
        ).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    fn forget_copy(&self, copy: &str) {
        if let Ok(conn) = self.db.open_conn() {
            for sql in ["DELETE FROM work_session_events WHERE session_id = ?1", "DELETE FROM work_sessions WHERE id = ?1"] {
                let _ = conn.execute(sql, params![copy]);
            }
        }
    }

    /// The conversation as one web page, made by OMP.
    pub(crate) async fn export_omp_session(&self, id: &str) -> Result<Vec<u8>, WorkSessionError> {
        let failed = || WorkSessionError::conflict("export_failed", EXPORT_FAILED);
        let (live, client) = self.omp_session(id).await?;
        if live.sandbox_enabled {
            return Err(WorkSessionError::conflict("export_failed",
                "A sandboxed session cannot save a page outside its folder. Type /export to save it in the project folder."));
        }
        // A private folder that goes away with this request, also when the browser leaves first.
        let dir = tempfile::Builder::new().prefix("omp-page-").tempdir_in(self.db.data_dir()).map_err(|_| failed())?;
        let file = dir.path().join("session.html");
        client.call("export_html", json!({"outputPath":file}), Some(Duration::from_secs(120))).await.map_err(|_| failed())?;
        if std::fs::metadata(&file).map_or(true, |m| m.len() > MOST) {
            return Err(failed());
        }
        std::fs::read(&file).map_err(|_| failed())
    }
}

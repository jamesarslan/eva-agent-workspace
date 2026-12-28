//! Name, archive and delete Work sessions, and remember which model a session uses.
use super::*;

const MAX_TITLE: usize = 80;
const SEARCH_LIMIT: usize = 40;

/// One Work session matching a search query, with the newest matching line.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct FoundWorkSession {
    pub id: String,
    pub title: String,
    pub project_name: String,
    pub cwd: String,
    pub status: String,
    pub kept_by: String,
    pub open_in_terminal: bool,
    pub line: String,
    pub created_at: String,
}

pub(super) fn schema(conn: &Connection) -> Result<(), String> {
    for (name, kind) in [
        ("archived", "INTEGER NOT NULL DEFAULT 0"),
        ("current_model", "TEXT NOT NULL DEFAULT ''"),
        ("current_effort", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if conn.prepare(&format!("SELECT {name} FROM work_sessions LIMIT 0")).is_err() {
            conn.execute(&format!("ALTER TABLE work_sessions ADD COLUMN {name} {kind}"), [])
                .map_err(|e| format!("Could not prepare the saved Work sessions: {e}"))?;
        }
    }
    Ok(())
}

/// The name of a session that nobody named and that has no message yet.
pub(super) fn unnamed(project: &str, harness: &str) -> String {
    format!("{project} ({harness})")
}


impl session_choice::Choice {
    /// The lanes of Eva Native with the thinking level that was chosen for this session.
    pub(super) fn with_chosen_effort(&self, mut lanes: Vec<Lane>) -> Vec<Lane> {
        if let Some(level) = crate::server_effort::for_session(&self.agent_model) {
            lanes.iter_mut().for_each(|lane| crate::server_effort::choose(lane, level));
        }
        lanes
    }

    /// How hard the model of a turn thinks, and why. A level that nobody chose for this session comes
    /// from the settings of the model.
    pub(super) fn effort_in_words(&self, effort: &eva_turns::Effort) -> String {
        let chosen_here = crate::server_effort::for_session(&self.agent_model).is_some();
        if chosen_here || effort.source != eva_turns::EffortSource::Chosen || !effort.instead_of.is_empty() {
            return effort.to_string();
        }
        format!("{}, set for this model", eva_router::effort_name(&effort.level))
    }
}

impl LiveWorkSession {
    /// Keep the model and thinking level the agent reports, so a page can show them at any time.
    pub(super) fn note_model(&self, model: &str, effort: &str) {
        self.note_model_for(model, effort, None);
    }

    /// A retry from an earlier turn cannot overwrite the choice for the next message.
    pub(super) fn note_model_for(&self, model: &str, effort: &str, choice: Option<&session_choice::Choice>) {
        if model.is_empty() {
            return;
        }
        if let Ok(conn) = self.db.open_conn() {
            let _ = conn.execute(
                "UPDATE work_sessions SET current_model = ?1, current_effort = ?2
                 WHERE id = ?3 AND (current_model <> ?1 OR current_effort <> ?2)
                   AND (?4 IS NULL OR (preset = ?4 AND model_effort = ?5))",
                params![model, effort, self.id, choice.map(|c| &c.preset),
                    choice.and_then(|c| crate::server_effort::for_session(&c.agent_model)).unwrap_or_default()],
            );
        }
    }
}

impl WorkSessionManager {
    /// The first message names a session that has no name. `message` has no secrets left in it.
    pub(super) fn name_from_message(&self, id: &str, message: &str) {
        let title = truncate_title(&crate::secrets::without_locks(message), 60);
        if title.is_empty() || title.starts_with('/') {
            return;
        }
        if let Ok(conn) = self.db.open_conn() {
            let _ = conn.execute(
                "UPDATE work_sessions SET title = ?1
                 WHERE id = ?2 AND title = project_name || ' (' || harness || ')'",
                params![title, id],
            );
        }
    }

    fn change_row(&self, sql: &str, value: &dyn rusqlite::ToSql, id: &str) -> Result<WorkSession, WorkSessionError> {
        self.db
            .open_conn()
            .and_then(|conn| conn.execute(sql, params![value, id]).map_err(|e| e.to_string()))
            .map_err(|e| WorkSessionError::Internal(format!("Could not change this session: {e}")))?;
        self.get_session(id)
    }

    pub fn rename_session(&self, actor: &str, id: &str, title: &str) -> Result<WorkSession, WorkSessionError> {
        self.get_session(id)?;
        let title = truncate_title(&self.db.secrets_vault.scrub_output(title), MAX_TITLE);
        if title.is_empty() {
            return Err(WorkSessionError::bad_request("empty_title", "Give the session a name."));
        }
        let row = self.change_row("UPDATE work_sessions SET title = ?1 WHERE id = ?2", &title, id)?;
        if work_copy::valid_id(id) {
            let file = self.db.data_dir().join("work-native").join(format!("{id}.jsonl"));
            if file.is_file() {
                let _ = eva_harness::name_session(&file, &title);
            }
        }
        self.db.append_audit(actor, "work_session_rename", &format!("session={id}"));
        Ok(row)
    }

    /// Find Work sessions (including put-away, archived, and adopted terminal chats) whose messages
    /// or title hold every word of `query`, newest first.
    pub fn search_sessions(&self, query: &str) -> Result<Vec<FoundWorkSession>, String> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        self.follow_terminals();
        let conn = self.db.open_conn()?;
        let mut stmt = conn
            .prepare(&format!("{SESSION_SELECT} ORDER BY updated_at DESC"))
            .map_err(|e| e.to_string())?;
        let mut events_stmt = conn
            .prepare(
                "SELECT payload_json, created_at FROM work_session_events
                 WHERE session_id = ?1 AND kind IN ('user_message', 'assistant_text')
                 ORDER BY seq DESC",
            )
            .map_err(|e| e.to_string())?;
        let session_rows = stmt.query_map([], row_to_session).map_err(|e| e.to_string())?;
        let mut found = Vec::new();
        for mut session in session_rows.flatten() {
            let mut hit: Option<(String, String)> = None;
            let rows = events_stmt
                .query_map(params![&session.id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| e.to_string())?;
            for row in rows.flatten() {
                let Ok(payload) = serde_json::from_str::<Value>(&row.0) else { continue };
                let content = payload["message"].as_str().or_else(|| payload["text"].as_str()).unwrap_or("");
                if content.is_empty() {
                    continue;
                }
                let lower = content.to_lowercase();
                if words.iter().all(|w| lower.contains(w.as_str())) {
                    hit = Some((crate::chat_history::matching_line(content, &words), row.1));
                    break;
                }
            }
            if hit.is_none() {
                let title_lower = session.title.to_lowercase();
                if words.iter().all(|w| title_lower.contains(w.as_str())) {
                    hit = Some((session.title.clone(), session.updated_at.clone()));
                }
            }
            if let Some((line, created_at)) = hit {
                self.with_terminal(&mut session);
                found.push(FoundWorkSession {
                    id: session.id,
                    title: session.title,
                    project_name: session.project_name,
                    cwd: session.cwd,
                    status: session.status,
                    kept_by: session.kept_by,
                    open_in_terminal: session.open_in_terminal,
                    line,
                    created_at,
                });
                if found.len() == SEARCH_LIMIT {
                    break;
                }
            }
        }
        Ok(found)
    }

    pub fn archive_session(&self, actor: &str, id: &str, archived: bool) -> Result<WorkSession, WorkSessionError> {
        let current = self.get_session(id)?;
        if current.live {
            return Err(WorkSessionError::conflict("session_open", "End this session before you archive it."));
        }
        if archived && current.open_in_terminal {
            return Err(WorkSessionError::conflict(
                "open_in_terminal",
                "This chat is open in a terminal. Close it there first.",
            ));
        }
        let data_dir = self.db.data_dir();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.db
            .open_conn()
            .and_then(|conn| {
                conn.execute("UPDATE work_sessions SET archived = ?1 WHERE id = ?2", params![archived, id])
                    .map_err(|e| e.to_string())
            })
            .map_err(|e| WorkSessionError::Internal(format!("Could not change this session: {e}")))?;
        if let Some(file) = eva_agent::chats::file_of(&data_dir, id) {
            let _ = eva_agent::chats::set_archived(&file, archived, now);
        } else if !archived {
            // For DB-only sessions (no `.jsonl` sidecar), restore refreshes `updated_at` only if
            // the age rule would still keep the session put away after clearing `archived`.
            let updated = self.get_session(id)?;
            if updated.archived {
                let refreshed = now_iso();
                let _ = self.change_row("UPDATE work_sessions SET updated_at = ?1 WHERE id = ?2", &refreshed, id);
            }
        }
        self.db.append_audit(actor, "work_session_archive", &format!("session={id} archived={archived}"));
        self.get_session(id)
    }

    pub fn list_archived(&self, limit: usize) -> Result<Vec<WorkSession>, WorkSessionError> {
        let conn = self.db.open_conn().map_err(WorkSessionError::Internal)?;
        self.list_archived_in(&conn, limit, true)
    }

    pub(crate) fn has_archived_in(&self, conn: &Connection) -> Result<bool, WorkSessionError> {
        Ok(!self.list_archived_in(conn, 1, false)?.is_empty())
    }

    fn list_archived_in(
        &self,
        conn: &Connection,
        limit: usize,
        follow: bool,
    ) -> Result<Vec<WorkSession>, WorkSessionError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        if follow {
            self.follow_terminals();
        }
        let ctx = self.put_away_context();
        let meta_archived = ctx.meta_archived_ids();
        let use_in = meta_archived.len() <= MAX_SQL_IN_IDS;
        let mut params_vec = Vec::new();
        let sql_cutoff = match ctx.put_away_after {
            eva_agent::chats::PutAwayAfter::Days(chat_days) => {
                let min_days = eva_agent::chats::DEFAULT_RUN_DAYS.min(chat_days);
                // Add one day so any RFC3339 timestamp with a positive offset (+14:00) that is
                // old enough in UTC still matches `updated_at <= ?1`.
                let cutoff_secs = ctx
                    .now
                    .saturating_sub(u64::from(min_days) * 86_400)
                    .saturating_add(86_400);
                let cutoff = utc_rfc3339(cutoff_secs);
                params_vec.push(cutoff.clone());
                Some(cutoff)
            }
            eva_agent::chats::PutAwayAfter::Never => None,
        };
        let id_or = if use_in && !meta_archived.is_empty() {
            let start = params_vec.len() + 1;
            let clause = id_in_clause(start, meta_archived.len());
            params_vec.extend(meta_archived.iter().cloned());
            format!(" OR id IN ({clause})")
        } else {
            String::new()
        };
        let sql = match (sql_cutoff.is_some(), use_in) {
            (true, true) => format!(
                "{SESSION_SELECT} WHERE status NOT IN ('needs_you','running','starting') \
                 AND (archived = 1 OR updated_at <= ?1{id_or}) ORDER BY updated_at DESC"
            ),
            (false, true) => format!(
                "{SESSION_SELECT} WHERE status NOT IN ('needs_you','running','starting') \
                 AND (archived = 1{id_or}) ORDER BY updated_at DESC"
            ),
            (_, false) => format!(
                "{SESSION_SELECT} WHERE status NOT IN ('needs_you','running','starting') ORDER BY updated_at DESC"
            ),
        };
        let params_slice = if use_in { &params_vec[..] } else { &[][..] };
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| WorkSessionError::Internal(e.to_string()))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(params_slice.iter()), row_to_session)
            .map_err(|e| WorkSessionError::Internal(e.to_string()))?;
        let mut out = Vec::with_capacity(limit.min(256));
        for row in rows {
            let Ok(s) = row else { continue };
            if !use_in
                && !s.archived
                && !meta_archived.contains(&s.id)
                && sql_cutoff.as_deref().is_none_or(|c| s.updated_at.as_str() > c)
            {
                continue;
            }
            let mut enriched = self.enrich_session(s);
            if ctx.is_put_away(&enriched) {
                enriched.archived = true;
                out.push(enriched);
                if out.len() >= limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Delete what Eva saved about a closed session. The project folder and the agent's own
    /// history stay as they are. A work copy can hold unfinished work, so it must be gone first.
    pub async fn delete_session(&self, actor: &str, id: &str) -> Result<(), WorkSessionError> {
        // A session that is being resumed would get an agent, and then no session to stop it in.
        let _guard = self.resume_lock.lock().await;
        let session = self.get_session(id)?;
        if session.live || self.get_live(id).is_some() {
            return Err(WorkSessionError::conflict("session_open", "End this session before you delete it."));
        }
        let data = self.db.data_dir();
        if work_copy::own_folder(&data, &session).is_some_and(|folder| folder.exists()) {
            return Err(WorkSessionError::conflict(
                "work_copy_left",
                "This session still has its work copy. Check and remove the copy first, then delete the session.",
            ));
        }
        // A terminal that has this conversation open would go on writing into a file that is gone.
        let _held = hold_to_delete(&data.join("work-native"), id).await?;
        let delete = || -> Result<(), String> {
            let mut conn = self.db.open_conn()?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            for sql in [
                "DELETE FROM work_session_events WHERE session_id = ?1",
                "DELETE FROM learning_runs WHERE thread_id = 'work:' || ?1",
                "DELETE FROM work_goals WHERE session_id = ?1",
                "DELETE FROM usage_of WHERE conversation = 'work/' || ?1",
                "DELETE FROM work_sessions WHERE id = ?1",
            ] {
                tx.execute(sql, params![id]).map_err(|e| e.to_string())?;
            }
            tx.commit().map_err(|e| e.to_string())
        };
        delete().map_err(|e| WorkSessionError::Internal(format!("Could not delete this session: {e}")))?;
        if work_copy::valid_id(id) {
            let _ = eva_harness::delete_session_file(&data.join("work-native").join(format!("{id}.jsonl")));
            let model_root = data.join("model-sessions");
            if std::fs::symlink_metadata(&model_root)
                .is_ok_and(|m| m.file_type().is_dir() && !m.file_type().is_symlink())
            {
                let _ = eva_harness::remove_dir_no_links(&model_root.join(id));
            }
            crate::work_files::forget(&self.db, id);
        }
        self.db.append_audit(actor, "work_session_delete", &format!("session={id}"));
        Ok(())
    }
}

/// The right to write into a conversation that is to be deleted. After the end of a session Eva
/// itself still has it for a moment, until the last step is written, so that is waited for.
async fn hold_to_delete(folder: &std::path::Path, id: &str) -> Result<eva_harness::Held, WorkSessionError> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let by = match eva_harness::hold(folder, id, "eva-d") {
            Ok(held) => return Ok(held),
            Err(in_use) => in_use.by,
        };
        // The name is empty where it cannot be read, as on Windows.
        if by != "eva-d" && !by.is_empty() {
            return Err(WorkSessionError::conflict("open_in_terminal", "This chat is open in a terminal. Close it there first."));
        }
        if std::time::Instant::now() >= until {
            return Err(if by.is_empty() {
                WorkSessionError::conflict("open_in_terminal", "This chat is still in use. If it is open in a terminal, close it there first.")
            } else {
                WorkSessionError::conflict("still_ending", "Eva is still finishing this chat. Try again in a moment.")
            });
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

//! Conversations that `eva` keeps in a folder, as Work sessions. The terminal and eva-d share only
//! the file of a conversation: the terminal needs no running Eva, and eva-d reads what is new.

use super::*;
use crate::cli_api::steps::Told;
use eva_harness::{glance, HarnessEvent, Message, SessionRecord, StopReason};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime};

pub(crate) const OPEN: &str = "This chat is open in a terminal. Go on there, or close it there first.";
pub(crate) const NO_PROJECT: &str = "This folder is not a project yet. Add it as a project, or go on in the terminal: type eva -c in the folder.";
/// The conversation came from a terminal, and eva-d has not worked on it.
const TERMINAL: &str = "terminal";

/// How long each file was, and when it changed, as it was read last.
#[derive(Default)]
pub(super) struct Followed {
    files: StdMutex<HashMap<String, (u64, SystemTime)>>,
    /// Somebody goes through all of them now.
    busy: AtomicBool,
}

/// `read_to` is how much of the file the events hold already. It is empty while eva-d works on the
/// conversation: what is in the file then has its events.
pub(super) fn schema(conn: &Connection) -> Result<(), String> {
    for (name, kind) in [
        ("kept_by", "TEXT NOT NULL DEFAULT ''"),
        ("read_to", "INTEGER"),
        ("terminal_done", "INTEGER"),
    ] {
        if conn.prepare(&format!("SELECT {name} FROM work_sessions LIMIT 0")).is_err() {
            conn.execute(&format!("ALTER TABLE work_sessions ADD COLUMN {name} {kind}"), [])
                .map_err(|e| format!("Could not prepare the chats of the terminal: {e}"))?;
        }
    }
    Ok(())
}

fn folder(db: &EvaDb) -> PathBuf {
    db.data_dir().join("work-native")
}

fn time(ms: u64) -> String {
    let at = i64::try_from(ms).ok().and_then(chrono::DateTime::from_timestamp_millis);
    at.map_or_else(now_iso, |at| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

/// Whether a terminal has this conversation open.
fn at_a_terminal(db: &EvaDb, id: &str) -> bool {
    eva_harness::holder(folder(db), id).is_some_and(|who| who != "eva-d")
}

/// A turn of eva-d. Its events come from the turn itself and not from the file.
pub(super) struct OwnTurn<'a>(&'a EvaDb, String);

impl<'a> OwnTurn<'a> {
    pub(super) fn begin(db: &'a EvaDb, id: &str) -> Self {
        write(db, "UPDATE work_sessions SET read_to = NULL, kept_by = '', terminal_done = 0 WHERE id = ?1", params![id]);
        Self(db, id.into())
    }
}

impl Drop for OwnTurn<'_> {
    fn drop(&mut self) {
        let long = std::fs::metadata(folder(self.0).join(format!("{}.jsonl", self.1))).map_or(0, |file| file.len());
        write(self.0, "UPDATE work_sessions SET read_to = ?1 WHERE id = ?2", params![long as i64, self.1]);
    }
}

fn write(db: &EvaDb, sql: &str, values: &[&dyn rusqlite::ToSql]) {
    let done = db.open_conn().and_then(|conn| conn.execute(sql, values).map_err(|e| e.to_string()));
    if let Err(e) = done {
        eprintln!("work_sessions: could not note how far a chat was read: {e}");
    }
}

/// Note that the events hold the file up to `to`, when nobody moved that since it was `was`. A turn
/// of eva-d can begin and end while somebody reads the file, and it has its own events.
pub(super) fn moved(conn: &Connection, id: &str, was: Option<u64>, to: u64) -> rusqlite::Result<bool> {
    let sql = "UPDATE work_sessions SET read_to = ?1 WHERE id = ?2 AND read_to IS ?3";
    Ok(conn.execute(sql, params![to as i64, id, was.map(|at| at as i64)])? == 1)
}

/// What the page shows of one record.
fn shown(record: SessionRecord) -> Option<(u64, &'static str, Value)> {
    let (at, event) = match record {
        SessionRecord::Message { timestamp_ms, message: Message::User { content, .. }, .. } => {
            if content.as_str().starts_with(eva_harness::FROM_EVA) {
                return None;
            }
            return Some((timestamp_ms, "user_message", json!({"mode": "send", "message": content.to_string()})));
        }
        SessionRecord::Message { timestamp_ms, message: Message::Assistant { content, .. }, .. } if !content.trim().is_empty() => {
            return Some((timestamp_ms, "assistant_text", json!({"text": content.to_string()})));
        }
        SessionRecord::Event { timestamp_ms, event } => (timestamp_ms, event),
        _ => return None,
    };
    let step = Told::default().hears(&event, None, Instant::now());
    let (kind, payload) = match event {
        HarnessEvent::ToolStarted { tool_call_id, name, summary } => {
            let kind = step.map(|step| step["kind"].clone());
            ("tool_start", json!({"tool_call_id": tool_call_id, "tool_name": name, "summary": summary, "title": summary, "kind": kind}))
        }
        HarnessEvent::ToolFinished { tool_call_id, name, ok, summary, .. } => {
            let mut end = json!({"tool_call_id": tool_call_id, "tool_name": name, "is_error": !ok, "ok": ok, "summary": summary, "text": summary});
            if let (Some(Value::Object(step)), Some(end)) = (step, end.as_object_mut()) {
                end.extend(step.into_iter().filter(|(key, _)| key != "id"));
            }
            ("tool_end", end)
        }
        HarnessEvent::TodoUpdated { items } => ("todo_update", json!({"items": items})),
        HarnessEvent::TurnFinished { reason, .. } => {
            ("turn_end", json!({"status": if reason == StopReason::Cancelled { "cancelled" } else { "completed" }}))
        }
        _ => return None,
    };
    Some((at, kind, payload))
}

/// Fold records into whether the last turn finished without being cancelled and with no newer
/// user message after it. Returns `(done, saw_relevant_record)`.
fn last_turn_ended(records: &[SessionRecord], mut done: bool) -> (bool, bool) {
    let mut saw = false;
    for record in records {
        match record {
            SessionRecord::Message { message: Message::User { .. }, .. } => {
                done = false;
                saw = true;
            }
            SessionRecord::Event { event: HarnessEvent::TurnFinished { reason, .. }, .. } => {
                done = *reason != StopReason::Cancelled;
                saw = true;
            }
            _ => {}
        }
    }
    (done, saw)
}

/// The records from `from` on, and where the last whole one ends. `None` when no record begins
/// there: the file was cut, because a message was taken back.
fn read(file: &Path, from: u64) -> std::io::Result<Option<(Vec<SessionRecord>, u64)>> {
    let mut open = std::fs::File::open(file)?;
    open.seek(SeekFrom::Start(from.saturating_sub(1)))?;
    let mut rows = BufReader::new(open);
    let mut row = Vec::new();
    if from > 0 && (rows.read_until(b'\n', &mut row)? != 1 || row != b"\n") {
        return Ok(None);
    }
    let (mut records, mut end) = (Vec::new(), from);
    loop {
        row.clear();
        let long = rows.read_until(b'\n', &mut row)?;
        // The terminal may be in the middle of a row.
        if !row.ends_with(b"\n") {
            return Ok(Some((records, end)));
        }
        end += long as u64;
        records.extend(std::str::from_utf8(&row).ok().and_then(|row| SessionRecord::read(row.trim()).ok()));
    }
}

impl WorkSessionManager {
    /// Take in what the terminals wrote. Nobody waits for it: whoever comes while it runs goes on
    /// with what is there.
    pub(crate) fn follow_terminals(&self) {
        if self.followed.busy.swap(true, Ordering::AcqRel) {
            return;
        }
        for entry in std::fs::read_dir(folder(&self.db)).into_iter().flatten().flatten() {
            let path = entry.path();
            let id = path.file_stem().and_then(|name| name.to_str()).unwrap_or("").to_string();
            if path.extension().is_some_and(|end| end == "jsonl") && work_copy::valid_id(&id) {
                self.follow_file(&path, &id);
            }
        }
        self.followed.busy.store(false, Ordering::Release);
    }

    /// The same for the one conversation that somebody looks at.
    pub(crate) fn follow_terminal(&self, id: &str) {
        let path = folder(&self.db).join(format!("{id}.jsonl"));
        if work_copy::valid_id(id) {
            self.follow_file(&path, id);
        }
    }

    fn follow_file(&self, path: &Path, id: &str) {
        let mut followed = self.followed.files.lock().unwrap_or_else(|p| p.into_inner());
        let Ok(now) = std::fs::metadata(path).and_then(|file| Ok((file.len(), file.modified()?))) else { return };
        if followed.get(id) == Some(&now) {
            return;
        }
        match self.take_in(path, id) {
            Ok(true) => {
                followed.insert(id.into(), now);
            }
            Ok(false) => {}
            Err(e) => eprintln!("work_sessions: could not read the chat {id} of the terminal: {e}"),
        }
    }

    /// Says whether everything in the file has its events now.
    fn take_in(&self, path: &Path, id: &str) -> Result<bool, String> {
        let live = self.get_live(id);
        let own = live.as_ref().is_some_and(|live| live.running_turn());
        if own || eva_harness::holder(folder(&self.db), id).as_deref() == Some("eva-d") {
            return Ok(false);
        }
        let mut conn = self.db.open_conn()?;
        let mut row: Option<(Option<u64>, String, Option<i64>)> = conn
            .query_row("SELECT read_to, kept_by, terminal_done FROM work_sessions WHERE id = ?1", params![id], |r| {
                Ok((r.get::<_, Option<i64>>(0)?.map(|at| at.max(0) as u64), r.get(1)?, r.get(2)?))
            })
            .optional()
            .map_err(|e| e.to_string())?;
        if row.is_none() && self.adopt(&conn, path, id)? {
            row = Some((Some(0), TERMINAL.into(), Some(0)));
        }
        let Some((read_to, kept_by, mut terminal_done)) = row else { return Ok(true) };
        let long = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
        let Some(mut from) = read_to else {
            // eva-d wrote all of it, also when it was cut off in the middle.
            return moved(&conn, id, None, long).map_err(|e| e.to_string());
        };
        // Rows adopted before `terminal_done` existed need one scan of the file to derive it.
        if terminal_done.is_none() && kept_by == TERMINAL && live.is_none() {
            let derived = read(path, 0)
                .map_err(|e| e.to_string())?
                .is_some_and(|(all, _)| last_turn_ended(&all, false).0);
            let value = i64::from(derived);
            conn.execute("UPDATE work_sessions SET terminal_done = ?1 WHERE id = ?2", params![value, id])
                .map_err(|e| e.to_string())?;
            terminal_done = Some(value);
        }
        let mut found = read(path, from).map_err(|e| e.to_string())?.filter(|_| from <= long);
        let again = found.is_none();
        if again {
            // What eva-d did has events that no file holds, so those stay as they are.
            from = if kept_by == TERMINAL && live.is_none() { 0 } else { long };
            found = read(path, from).map_err(|e| e.to_string())?;
        }
        let Some((records, end)) = found else { return Ok(true) };
        let base_done = if again && from == 0 { false } else { terminal_done.unwrap_or(0) != 0 };
        let (next_done, saw_turn) = last_turn_ended(&records, base_done);
        let update_done = live.is_none() && ((again && from == 0) || saw_turn);
        let mut events: Vec<_> = records.into_iter().filter_map(shown).collect();
        if let Some(live) = &live {
            if !moved(&conn, id, read_to, end).map_err(|e| e.to_string())? {
                return Ok(false);
            }
            events.into_iter().for_each(|(_, kind, payload)| drop(live.append_event(kind, payload)));
            return Ok(end == long);
        }
        events.iter_mut().for_each(|(_, _, payload)| self.db.secrets_vault.scrub_event(payload));
        let mut save = || -> rusqlite::Result<bool> {
            let tx = conn.transaction()?;
            if !moved(&tx, id, read_to, end)? {
                return Ok(false);
            }
            if again && from == 0 {
                tx.execute("DELETE FROM work_session_events WHERE session_id = ?1", params![id])?;
            }
            let mut seq: i64 = tx.query_row("SELECT COALESCE(MAX(seq), 0) FROM work_session_events WHERE session_id = ?1", params![id], |r| r.get(0))?;
            for (at, kind, payload) in &events {
                seq += 1;
                tx.execute(
                    "INSERT INTO work_session_events (session_id, seq, kind, payload_json, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, seq, kind, payload.to_string(), time(*at)],
                )?;
            }
            if let Some((at, ..)) = events.last() {
                tx.execute("UPDATE work_sessions SET updated_at = ?1 WHERE id = ?2", params![time(*at), id])?;
            }
            if update_done {
                tx.execute("UPDATE work_sessions SET terminal_done = ?1 WHERE id = ?2", params![i64::from(next_done), id])?;
            }
            tx.commit()?;
            Ok(true)
        };
        Ok(save().map_err(|e| e.to_string())? && end == long)
    }

    /// Give a conversation of a terminal its row. One without a message gets none, and neither
    /// does a file that eva-d made: its session was deleted.
    fn adopt(&self, conn: &Connection, path: &Path, id: &str) -> Result<bool, String> {
        let Some(chat) = glance(path) else { return Ok(false) };
        let (Some(title), Some(cwd)) = (chat.title, chat.workspace) else { return Ok(false) };
        if chat.model.as_deref() == Some(eva_agent::chats::NO_MODEL) {
            return Ok(false);
        }
        // As projects are named. A folder that is gone keeps its name.
        let cwd = projects::canonicalize_clean(PathBuf::from(&cwd)).map_or(cwd, |path| path.to_string_lossy().into_owned());
        let title = truncate_title(&self.db.secrets_vault.scrub_output(&title), 60);
        let name = Path::new(&cwd).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let begun = read(path, 0).ok().flatten().and_then(|(records, _)| records.into_iter().find_map(|record| match record {
            SessionRecord::Header { timestamp_ms, model, settings, .. } => {
                Some((timestamp_ms, model, settings.get("lane").cloned(), settings.get("account").cloned()))
            }
            _ => None,
        }));
        let (begun, model, lane, account) = begun.unwrap_or((chat.used_ms, String::new(), None, None));
        // The model that it had, or the one that Eva takes for Chat.
        let preset = lane
            .filter(|lane| eva_work_lanes(&self.cfg).any(|there| there.id == *lane))
            .map(|lane| format!("lane:{lane}"))
            .or_else(|| {
                let account = account.as_deref().map(str::trim).filter(|id| {
                    eva_turns::plan::id(id).is_some()
                        || eva_plugins::profiles::valid_id(id)
                        || (*id == crate::agent_profiles::lent::USUAL
                            && !eva_work_lanes(&self.cfg).any(|there| there.id == *id)
                            && !crate::local::shareable_providers(&self.db).iter().any(|p| p.is_called(id)))
                })?;
                let trimmed = model.trim();
                let session_model = strip_provider_prefix(trimmed).trim();
                let has_model = !trimmed.is_empty() && trimmed != eva_agent::chats::NO_MODEL && !session_model.is_empty();
                Some(if has_model { format!("lane:{account}/{session_model}") } else { format!("lane:{account}") })
            })
            .unwrap_or_else(|| NATIVE_CHAT_DEFAULT.to_string());
        let mode = TrustMode::default_for_level(self.current_work_level());
        conn.execute(
            "INSERT INTO work_sessions (id, project_name, cwd, harness, preset, trust_mode, status, title, created_at, updated_at, kept_by, read_to, terminal_done)
             VALUES (?1, ?2, ?3, 'eva', ?4, ?5, 'interrupted', ?6, ?7, ?8, ?9, 0, 0)",
            params![id, name, cwd, preset, mode.as_str(), title, time(begun), time(chat.used_ms), TERMINAL],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Adopt a terminal `.jsonl` file (including a fresh one created for `eva run --background`)
    /// for a saved, non-sandboxed project while preserving model, effort, permissions, login rules,
    /// and folder identity. Performs all checks before writing to SQLite.
    pub(super) fn adopt_for_handoff(
        &self,
        id: &str,
        req: &HandoffRequest,
    ) -> Result<(), WorkSessionError> {
        let path = folder(&self.db).join(format!("{id}.jsonl"));
        if !path.is_file() {
            return Err(WorkSessionError::not_found(
                "That terminal conversation file was not found.",
            ));
        }
        if at_a_terminal(&self.db, id) {
            return Err(WorkSessionError::conflict("open_in_terminal", OPEN));
        }
        let chat = glance(&path).ok_or_else(|| {
            WorkSessionError::conflict("handoff_failed", "Could not read the terminal conversation.")
        })?;
        let records = read(&path, 0)
            .map_err(|e| WorkSessionError::Internal(e.to_string()))?
            .map(|(r, _)| r)
            .unwrap_or_default();

        let mut first_ts: Option<u64> = None;
        let mut latest_header: Option<(String, String, std::collections::BTreeMap<String, String>)> = None;
        for record in &records {
            if let SessionRecord::Header { timestamp_ms, workspace, model, settings } = record {
                first_ts.get_or_insert(*timestamp_ms);
                latest_header = Some((workspace.clone(), model.clone(), settings.clone()));
            }
        }
        let begun = first_ts.unwrap_or(chat.used_ms);
        let raw_cwd = latest_header
            .as_ref()
            .map(|(w, _, _)| w.as_str())
            .filter(|w| !w.trim().is_empty())
            .or(chat.workspace.as_deref())
            .ok_or_else(|| WorkSessionError::bad_request("no_folder", "That conversation has no folder."))?;
        let cwd = projects::canonicalize_clean(PathBuf::from(raw_cwd))
            .map_err(|_| WorkSessionError::conflict("folder_changed", format!("The folder '{raw_cwd}' does not exist.")))?;
        native::check_folder(&cwd)
            .map_err(|m| WorkSessionError::conflict("folder_changed", m))?;

        let existing = db_get_session(&self.db, id).map_err(WorkSessionError::Internal)?;
        if let Some(row) = &existing {
            if row.status == "ended" {
                return Err(WorkSessionError::conflict(
                    "session_ended",
                    "This work session has already ended.",
                ));
            }
            if row.harness != "eva" {
                return Err(WorkSessionError::conflict(
                    "handoff_failed",
                    "Only Eva Native terminal conversations can be handed off.",
                ));
            }
            if row.sandbox_enabled {
                return Err(WorkSessionError::conflict(
                    "native_tools_unavailable",
                    "This session uses an OS sandbox and cannot be handed off with project tools.",
                ));
            }
            if row.advisor {
                return Err(WorkSessionError::conflict(
                    "native_tools_unavailable",
                    "Advisor sessions cannot be handed off with project tools.",
                ));
            }
            if !row.native_tools && row.kept_by != TERMINAL {
                return Err(WorkSessionError::conflict(
                    "native_tools_unavailable",
                    "This session was started without project tools and cannot be upgraded via handoff.",
                ));
            }
            if !eva_agent::chats::same_folder(Path::new(&row.cwd), &cwd) {
                return Err(WorkSessionError::conflict("folder_changed", native::MOVED));
            }
        }

        // Resolve the saved project without ever granting native tools to a non-project,
        // hidden project, or sandboxed project, and without rebinding an existing project_id.
        let project = if let Some(pid) = existing.as_ref().and_then(|r| r.project_id.as_deref()) {
            let p = projects::get_project(&self.db, pid)
                .map_err(WorkSessionError::Internal)?
                .ok_or_else(|| WorkSessionError::conflict("folder_changed", native::MOVED))?;
            if !p.shown {
                return Err(WorkSessionError::conflict(
                    "native_tools_unavailable",
                    "This project is no longer shown, so it cannot continue in the background with project tools.",
                ));
            }
            if p.sandbox_enabled {
                return Err(WorkSessionError::conflict(
                    "native_tools_unavailable",
                    "This project has OS sandboxing enabled, so Eva Native cannot continue it in the background with project tools.",
                ));
            }
            if !eva_agent::chats::same_folder(Path::new(&p.folder), &cwd) {
                return Err(WorkSessionError::conflict("folder_changed", native::MOVED));
            }
            p
        } else {
            let all_projects = projects::list_projects(&self.db).map_err(WorkSessionError::Internal)?;
            let matching: Vec<_> = all_projects
                .into_iter()
                .filter(|p| eva_agent::chats::same_folder(Path::new(&p.folder), &cwd))
                .collect();
            if matching.iter().any(|p| p.sandbox_enabled) {
                return Err(WorkSessionError::conflict(
                    "native_tools_unavailable",
                    "This project has OS sandboxing enabled, so Eva Native cannot continue it in the background with project tools.",
                ));
            }
            let mut eligible: Vec<_> = matching.into_iter().filter(|p| p.shown && !p.sandbox_enabled).collect();
            match eligible.len() {
                0 => {
                    return Err(WorkSessionError::conflict("no_project", NO_PROJECT));
                }
                1 => eligible.pop().unwrap(),
                _ => {
                    return Err(WorkSessionError::conflict(
                        "ambiguous_project",
                        "More than one saved project matches this folder.",
                    ));
                }
            }
        };

        let bounds = bounds::Bounds::of(&self.db, Some(&cwd), None).map_err(WorkSessionError::Internal)?;
        if bounds.sandbox {
            return Err(WorkSessionError::conflict(
                "native_tools_unavailable",
                "This folder belongs to a sandboxed project, so Eva Native cannot continue it in the background with project tools.",
            ));
        }

        let worktree_cwd = existing
            .as_ref()
            .filter(|r| r.worktree)
            .map(|r| Path::new(r.cwd.as_str()));
        let roots = native::Roots::open(Path::new(&project.folder), worktree_cwd)
            .map_err(|m| WorkSessionError::conflict("folder_changed", m))?;
        let identity = roots.key();
        if let Some(row) = existing.as_ref().filter(|r| !r.native_identity.is_empty()) {
            if row.native_identity != identity {
                return Err(WorkSessionError::conflict("folder_changed", native::MOVED));
            }
            if !row.worktree && Path::new(&project.folder) != Path::new(&row.cwd) {
                return Err(WorkSessionError::conflict("folder_changed", native::MOVED));
            }
        }

        // Resolve and verify model preset & login restrictions without silent fallbacks.
        let (preset, mut lanes) = self.resolve_handoff_preset(
            req.preset.as_deref(),
            latest_header.as_ref().map(|(_, m, s)| (m.as_str(), s)),
            existing.as_ref(),
        )?;
        crate::agent_profiles::lent::check_accounts(&self.db, &mut lanes)
            .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?;
        let first_lane = lanes
            .first()
            .ok_or_else(|| WorkSessionError::conflict("model_unavailable", native::REVIEW))?;
        if matches!(first_lane.kind, LaneKind::Codex { .. }) {
            let base = first_lane.id.split('/').next().unwrap_or(&first_lane.id);
            if eva_plugins::profiles::valid_id(base) {
                crate::agent_profiles::lent::lane(&self.cfg, &self.db, &first_lane.id)
                    .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?;
            }
        }

        // Resolve and validate thinking level / effort without silently dropping it.
        let effort = resolve_handoff_effort(
            req.model_effort.as_deref(),
            latest_header.as_ref().and_then(|(_, _, s)| s.get("thinking").map(String::as_str)),
            existing.as_ref().map(|r| r.model_effort.as_str()),
            first_lane,
        )?;

        // Resolve and enforce trust mode & ceilings without silent escalation.
        let work_level = self.current_work_level();
        let sidecar_asks = eva_harness::beside(&path, "asks");
        let trust_mode = resolve_handoff_trust(
            req.trust_mode.as_deref(),
            sidecar_asks.as_deref(),
            existing.as_ref(),
            &bounds,
            work_level,
        )?;

        // All validations succeeded. Now persist atomically.
        let conn = self.db.open_conn().map_err(WorkSessionError::Internal)?;
        let effective_cwd = existing
            .as_ref()
            .filter(|r| r.worktree)
            .map(|r| r.cwd.clone())
            .unwrap_or_else(|| project.folder.clone());
        let shown_model = crate::local::menu::called::model_name(&self.db, first_lane);
        if existing.is_none() {
            let title = chat
                .title
                .or_else(|| req.prompt.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
                .unwrap_or_else(|| "Background task".into());
            let title = truncate_title(&self.db.secrets_vault.scrub_output(&title), 60);
            conn.execute(
                "INSERT INTO work_sessions (
                    id, project_id, project_name, cwd, harness, preset, trust_mode, status,
                    title, created_at, updated_at, kept_by, read_to, native_tools, native_identity,
                    model_effort, current_model, current_effort
                 ) VALUES (?1, ?2, ?3, ?4, 'eva', ?5, ?6, 'interrupted', ?7, ?8, ?9, '', 0, 1, ?10, ?11, ?12, ?11)",
                params![
                    id,
                    project.id,
                    project.name,
                    effective_cwd,
                    preset,
                    trust_mode.as_str(),
                    title,
                    time(begun),
                    time(chat.used_ms),
                    identity,
                    effort,
                    shown_model,
                ],
            )
            .map_err(|e| WorkSessionError::Internal(e.to_string()))?;
        } else {
            conn.execute(
                "UPDATE work_sessions
                 SET project_id = COALESCE(project_id, ?1),
                     project_name = ?2,
                     cwd = ?3,
                     preset = ?4,
                     trust_mode = ?5,
                     native_tools = 1,
                     native_identity = CASE WHEN native_identity = '' THEN ?6 ELSE native_identity END,
                     model_effort = ?7,
                     current_model = ?8,
                     current_effort = ?7,
                     kept_by = ''
                 WHERE id = ?9",
                params![
                    project.id,
                    project.name,
                    effective_cwd,
                    preset,
                    trust_mode.as_str(),
                    identity,
                    effort,
                    shown_model,
                    id,
                ],
            )
            .map_err(|e| WorkSessionError::Internal(e.to_string()))?;
        }
        drop(conn);
        self.follow_terminal(id);
        Ok(())
    }

    pub(super) fn resolve_handoff_preset(
        &self,
        requested: Option<&str>,
        header: Option<(&str, &std::collections::BTreeMap<String, String>)>,
        existing: Option<&WorkSession>,
    ) -> Result<(String, Vec<Lane>), WorkSessionError> {
        let requested = requested.map(str::trim).filter(|s| !s.is_empty());
        if let Some(preset) = requested {
            let lanes = native_tool_lanes(&self.cfg, &self.db, preset)
                .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?;
            return Ok((preset.to_string(), lanes));
        }
        if let Some((raw_model, settings)) = header {
            let trimmed_model = raw_model.trim();
            let has_model = !trimmed_model.is_empty() && trimmed_model != eva_agent::chats::NO_MODEL;
            let session_model = strip_provider_prefix(trimmed_model).trim();
            if let Some(lane_id) = settings.get("lane").map(String::as_str).filter(|s| !s.trim().is_empty()) {
                let preset = format!("lane:{}", lane_id.trim());
                let lanes = native_tool_lanes(&self.cfg, &self.db, &preset)
                    .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?;
                let lane = lanes
                    .first()
                    .ok_or_else(|| WorkSessionError::conflict("model_unavailable", native::REVIEW))?;
                if settings.get("sign_in").map(String::as_str) == Some("api_key") && !lane_uses_api_key(lane) {
                    return Err(WorkSessionError::conflict(
                        "model_unavailable",
                        format!("This conversation used model '{lane_id}' with an API key, which is no longer active in Eva."),
                    ));
                }
                if let Some(provider) = header_provider(trimmed_model) {
                    if !lane_matches_provider(lane, provider) {
                        return Err(WorkSessionError::conflict(
                            "model_unavailable",
                            format!("This conversation used lane '{lane_id}' with another provider, so Eva cannot continue it in the background without switching providers."),
                        ));
                    }
                }
                if let Some(recorded_server) = settings.get("server").map(String::as_str).filter(|s| !s.trim().is_empty()) {
                    match &lane.kind {
                        LaneKind::OpenAi { base_url, .. }
                            if base_url.trim_end_matches('/') == recorded_server.trim().trim_end_matches('/') => {}
                        _ => {
                            return Err(WorkSessionError::conflict(
                                "model_unavailable",
                                format!("This conversation used server '{recorded_server}', which differs from lane '{lane_id}'."),
                            ));
                        }
                    }
                }
                if has_model {
                    let lane_model = lane_model_name(lane);
                    if !lane_model.is_empty() && lane_model != session_model {
                        return Err(WorkSessionError::conflict(
                            "model_unavailable",
                            format!("This conversation used model '{session_model}', which does not match lane '{lane_id}' ('{lane_model}')."),
                        ));
                    }
                }
                return Ok((preset, lanes));
            }
            if let Some(account_id) = settings.get("account").map(String::as_str).filter(|s| !s.trim().is_empty()) {
                let account_id = account_id.trim();
                if let Some(provider) = header_provider(trimmed_model) {
                    if provider != HeaderProvider::ChatGpt {
                        return Err(WorkSessionError::conflict(
                            "model_unavailable",
                            format!("This conversation used account '{account_id}' with another provider, so Eva cannot continue it in the background without switching models."),
                        ));
                    }
                }
                let target = if !has_model || session_model.is_empty() {
                    account_id.to_string()
                } else {
                    format!("{account_id}/{session_model}")
                };
                let expected = crate::agent_profiles::lent::lane(&self.cfg, &self.db, &target)
                    .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?;
                let preset = format!("lane:{target}");
                let lanes = native_tool_lanes(&self.cfg, &self.db, &preset)
                    .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?;
                let resolved = lanes
                    .first()
                    .filter(|_| lanes.len() == 1)
                    .ok_or_else(|| WorkSessionError::conflict("model_unavailable", native::REVIEW))?;
                if !same_account_lane(resolved, &expected) {
                    return Err(WorkSessionError::conflict(
                        "model_unavailable",
                        format!("This conversation used ChatGPT account '{account_id}', which conflicts with another configured lane in Eva."),
                    ));
                }
                return Ok((preset, lanes));
            }
            if has_model {
                return Err(WorkSessionError::conflict(
                    "model_unavailable",
                    "This conversation uses a model that is not configured as an Eva lane, so Eva cannot continue it in the background without switching models.",
                ));
            }
        }
        if let Some(row) = existing.filter(|r| !r.preset.trim().is_empty() && r.kept_by != TERMINAL) {
            let lanes = native_tool_lanes(&self.cfg, &self.db, &row.preset)
                .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?;
            return Ok((row.preset.clone(), lanes));
        }
        let preset = NATIVE_CHAT_DEFAULT.to_string();
        let lanes = native_tool_lanes(&self.cfg, &self.db, &preset)
            .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?;
        Ok((preset, lanes))
    }

    /// Only in a project can eva-d go on with a conversation. The folder may have become one.
    pub(super) fn join_project(&self, row: WorkSession) -> WorkSession {
        if row.kept_by != TERMINAL || row.native_tools {
            return row;
        }
        let project = projects::list_projects(&self.db).into_iter().flatten().find(|p| p.shown && !p.sandbox_enabled && eva_agent::chats::same_folder(Path::new(&p.folder), Path::new(&row.cwd)));
        let Some(project) = project else { return row };
        let Ok(roots) = native::Roots::open(Path::new(&project.folder), None) else { return row };
        write(
            &self.db,
            "UPDATE work_sessions SET project_id = ?1, project_name = ?2, native_tools = 1, native_identity = ?3 WHERE id = ?4",
            params![project.id, project.name, roots.key(), row.id],
        );
        db_get_session(&self.db, &row.id).ok().flatten().unwrap_or(row)
    }

    /// What only the lock and the project of a conversation say.
    pub(super) fn with_terminal(&self, s: &mut WorkSession) {
        if s.harness != "eva" {
            return;
        }
        // On Windows nobody can read who has it, and it can be a turn of eva-d.
        let own = self.get_live(&s.id).is_some_and(|live| live.running_turn());
        s.open_in_terminal = !own && at_a_terminal(&self.db, &s.id);
        if s.open_in_terminal || (s.kept_by == TERMINAL && !s.native_tools) {
            s.resumable = false;
        }
        if !s.live && s.status == "interrupted" && !s.open_in_terminal && s.terminal_done {
            s.status = "done".to_string();
        }
    }
}

/// Whether the terminal `.jsonl` file ended mid-turn (the last user message was either cancelled
/// or never followed by a `TurnFinished` event).
pub(super) fn terminal_turn_interrupted(db: &EvaDb, id: &str) -> bool {
    let path = folder(db).join(format!("{id}.jsonl"));
    let Ok(Some((records, _))) = read(&path, 0) else {
        return false;
    };
    let mut saw_user = false;
    let mut last_finish: Option<StopReason> = None;
    for record in records {
        match record {
            SessionRecord::Message { message: Message::User { .. }, .. } => {
                saw_user = true;
                last_finish = None;
            }
            SessionRecord::Event { event: HarnessEvent::TurnFinished { reason, .. }, .. } => {
                last_finish = Some(reason);
            }
            _ => {}
        }
    }
    saw_user && matches!(last_finish, None | Some(StopReason::Cancelled))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HeaderProvider {
    Vertex,
    ChatGpt,
    Local,
}

fn header_provider(raw: &str) -> Option<HeaderProvider> {
    if raw.starts_with("vertex:") {
        Some(HeaderProvider::Vertex)
    } else if raw.starts_with("chatgpt:") {
        Some(HeaderProvider::ChatGpt)
    } else if raw.starts_with("local:") {
        Some(HeaderProvider::Local)
    } else {
        None
    }
}

fn lane_matches_provider(lane: &Lane, provider: HeaderProvider) -> bool {
    match provider {
        HeaderProvider::Vertex => matches!(lane.kind, LaneKind::Vertex { .. }),
        HeaderProvider::ChatGpt => matches!(lane.kind, LaneKind::Codex { .. } | LaneKind::ChatGpt { .. }),
        HeaderProvider::Local => matches!(lane.kind, LaneKind::OpenAi { .. }),
    }
}

fn same_account_lane(resolved: &Lane, expected: &Lane) -> bool {
    match (&resolved.kind, &expected.kind) {
        (
            LaneKind::ChatGpt { folder: rf, account: ra, model: rm },
            LaneKind::ChatGpt { folder: ef, account: ea, model: em },
        ) => rf == ef && ra == ea && rm == em,
        (
            LaneKind::Codex { bin: rb, home: rh, model: rm },
            LaneKind::Codex { bin: eb, home: eh, model: em },
        ) => rb == eb && rh == eh && rm == em,
        _ => false,
    }
}

fn strip_provider_prefix(raw: &str) -> &str {
    raw.strip_prefix("vertex:")
        .or_else(|| raw.strip_prefix("chatgpt:"))
        .or_else(|| raw.strip_prefix("local:"))
        .unwrap_or(raw)
}

fn lane_model_name(lane: &Lane) -> &str {
    match &lane.kind {
        LaneKind::OpenAi { model, .. }
        | LaneKind::Vertex { model, .. }
        | LaneKind::Codex { model, .. }
        | LaneKind::ChatGpt { model, .. } => model.trim(),
        LaneKind::Cli { .. } => "",
    }
}

fn lane_uses_api_key(lane: &Lane) -> bool {
    match &lane.kind {
        LaneKind::Vertex { api_key, .. } => api_key.is_some(),
        LaneKind::OpenAi { api_key, .. } => !api_key.trim().is_empty(),
        LaneKind::ChatGpt { .. } | LaneKind::Codex { .. } | LaneKind::Cli { .. } => false,
    }
}

pub(super) fn normalize_effort(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower == "auto" {
        Some(crate::server_effort::MODELS_OWN.to_string())
    } else {
        Some(lower)
    }
}

fn resolve_handoff_effort(
    requested: Option<&str>,
    header_thinking: Option<&str>,
    existing_effort: Option<&str>,
    lane: &Lane,
) -> Result<String, WorkSessionError> {
    let explicit = requested.is_some();
    let candidate = normalize_effort(requested)
        .or_else(|| normalize_effort(header_thinking))
        .or_else(|| normalize_effort(existing_effort));
    let Some(level) = candidate else {
        return Ok(String::new());
    };
    if level == crate::server_effort::MODELS_OWN {
        let allowed = crate::model_catalog::lane_thinking_levels(lane);
        if allowed.iter().any(|l| l == &level) {
            return Ok(level);
        }
        return Ok(String::new());
    }
    if !eva_router::EFFORT_LEVELS.contains(&level.as_str()) {
        return Err(WorkSessionError::bad_request(
            "invalid_effort",
            format!("Unknown thinking level '{level}'."),
        ));
    }
    let allowed = crate::model_catalog::lane_thinking_levels(lane);
    if allowed.iter().any(|l| l == &level) {
        return Ok(level);
    }
    if let Some((addr, model)) = crate::server_effort::place(lane) {
        if eva_turns::known_thinking(&addr, &model) == eva_turns::Thinking::Unknown {
            return Ok(level);
        }
    }
    if explicit {
        return Err(WorkSessionError::bad_request(
            "invalid_effort",
            format!("This model does not support thinking level '{level}'."),
        ));
    }
    // Header came from another model or a default that this lane does not advertise.
    if allowed.is_empty() {
        Ok(String::new())
    } else {
        Err(WorkSessionError::conflict(
            "invalid_effort",
            format!("This conversation's thinking level '{level}' is not supported by the background model."),
        ))
    }
}

fn resolve_handoff_trust(
    requested: Option<&str>,
    sidecar_asks: Option<&str>,
    existing: Option<&WorkSession>,
    bounds: &bounds::Bounds,
    work_level: WorkLevel,
) -> Result<TrustMode, WorkSessionError> {
    let explicit_raw = requested.map(str::trim).filter(|s| !s.is_empty());
    let mode = if let Some(raw) = explicit_raw {
        let parsed = TrustMode::parse(raw)
            .map_err(|m| WorkSessionError::bad_request("invalid_trust_mode", m))?;
        if let Some(earlier) = bounds.earlier {
            if parsed > earlier {
                return Err(WorkSessionError::conflict(
                    "trust_mode_restricted",
                    "Requested permission mode is less restrictive than an earlier session for this conversation.",
                ));
            }
        }
        parsed
    } else if let Some(sidecar) = sidecar_asks.map(str::trim).filter(|s| !s.is_empty()) {
        let parsed = TrustMode::parse(sidecar)
            .map_err(|m| WorkSessionError::bad_request("invalid_trust_mode", m))?;
        bounds.earlier.map_or(parsed, |earlier| parsed.min(earlier))
    } else if let Some(row) = existing.filter(|r| r.kept_by != TERMINAL) {
        let parsed = TrustMode::parse(&row.trust_mode).unwrap_or(TrustMode::Strict);
        bounds.earlier.map_or(parsed, |earlier| parsed.min(earlier))
    } else {
        let chosen = bounds
            .earlier
            .or(bounds.usual)
            .map(|t| t.clamped_to(work_level))
            .unwrap_or_else(|| TrustMode::default_for_level(work_level));
        bounds.earlier.map_or(chosen, |earlier| chosen.min(earlier))
    };
    if let Err(refusal) = check_trust_ceiling(mode, work_level) {
        return Err(WorkSessionError::Forbidden(refusal));
    }
    Ok(mode)
}

/// Why nobody can write into this conversation from the page.
pub(super) fn refused(s: &WorkSession) -> Option<WorkSessionError> {
    if s.open_in_terminal {
        return Some(WorkSessionError::conflict("open_in_terminal", OPEN));
    }
    (s.kept_by == TERMINAL && !s.native_tools).then(|| WorkSessionError::conflict("no_project", NO_PROJECT))
}

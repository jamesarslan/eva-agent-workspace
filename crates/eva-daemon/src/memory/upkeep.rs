//! Keeps saved notes current. A note can be edited, replaced by a newer one,
//! set aside when nothing uses it, and brought back. Nothing here deletes a note.
use super::*;

/// Automatic notes that no request matched for this long are set aside.
const UNUSED_DAYS: i64 = 90;
const UPGRADE: &str = "scoped_notes_v2";

/// What happened to a line such as "Decision: ..." in a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Marked {
    Saved,
    Skipped,
    /// The location already holds `MAX_MARKED_NOTES` automatic notes.
    Full,
}

pub(super) fn upgrade(conn: &Connection) -> Result<(), String> {
    for (column, kind) in [
        ("origin", "TEXT NOT NULL DEFAULT ''"),
        ("created_at", "TEXT NOT NULL DEFAULT ''"),
        ("replaced_by", "TEXT"),
        ("stale_at", "TEXT"),
        ("kept_at", "TEXT"),
        ("rated_at", "TEXT"),
        ("recalled_count", "INTEGER NOT NULL DEFAULT 0"),
        ("last_recalled_at", "TEXT"),
        ("agent_helpful", "INTEGER NOT NULL DEFAULT 0"),
        ("agent_unhelpful", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        add_column(conn, "scoped_memories", column, kind)?;
    }
    // Older installs index whole words only. The stemmer also finds "lantern"
    // for "lanterns". The date tells later checks since when use is recorded.
    let first = conn.execute("INSERT OR IGNORE INTO memory_meta(key,value) VALUES (?1,?2)", params![UPGRADE, now_iso()])
        .map_err(|e| e.to_string())?;
    if first == 0 {
        return Ok(());
    }
    conn.execute_batch(
        "DROP TRIGGER IF EXISTS scoped_memories_au;
        UPDATE scoped_memories SET created_at=updated_at WHERE created_at='';
        DROP TABLE IF EXISTS scoped_memories_fts;
        CREATE VIRTUAL TABLE scoped_memories_fts USING fts5(
            title, body, tags, content='scoped_memories', content_rowid='seq',
            tokenize='porter unicode61 remove_diacritics 2'
        );
        CREATE TRIGGER scoped_memories_au AFTER UPDATE OF title, body, tags ON scoped_memories BEGIN
            INSERT INTO scoped_memories_fts(scoped_memories_fts, rowid, title, body, tags) VALUES('delete', old.seq, old.title, old.body, old.tags);
            INSERT INTO scoped_memories_fts(rowid, title, body, tags) VALUES (new.seq, new.title, new.body, new.tags);
        END;
        INSERT INTO scoped_memories_fts(scoped_memories_fts) VALUES('rebuild');",
    ).map_err(|e| format!("Could not upgrade the note search: {e}"))
}

pub(crate) fn add_column(conn: &Connection, table: &str, column: &str, kind: &str) -> Result<(), String> {
    let present: bool = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_info(?1) WHERE name=?2)", [table, column], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if !present {
        conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"), [])
            .map_err(|e| format!("Could not add {column} to {table}: {e}"))?;
    }
    Ok(())
}

impl EvaDb {
    pub(crate) fn remember_marked_line(&self, folder: Option<&Path>, text: &str) -> Result<bool, String> {
        Ok(self.save_marked_line(folder, text)? == Marked::Saved)
    }

    /// Save only the first explicitly marked line of a user request. A project
    /// that has no opt-in must never inherit the *write* policy of global memory.
    /// This path neither re-reads history nor calls a background model.
    pub(crate) fn save_marked_line(&self, folder: Option<&Path>, text: &str) -> Result<Marked, String> {
        let Some((tag, body)) = text.lines().next().and_then(|line| line.split_once(':')) else {
            return Ok(Marked::Skipped);
        };
        let Ok(kind) = normalize_memory_kind(tag) else { return Ok(Marked::Skipped) };
        let body = body.trim();
        if tag.trim().is_empty() || body.is_empty() || body.chars().count() > 400
            || self.secrets_vault.unsafe_for_memory(text)
        {
            return Ok(Marked::Skipped);
        }
        let sid = match folder {
            Some(path) => scope_id_for_normalized(&normalize_scope_path(path)),
            None => {
                let cfg = self.get_memory_plugin_config();
                if !cfg.global_memory_enabled || !cfg.auto_best_practices {
                    return Ok(Marked::Skipped);
                }
                "global".to_owned()
            }
        };
        self.set_unused_notes_aside()?;
        let mut db = self.open_conn()?;
        let conn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let allowed: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM memory_scopes WHERE id=?1 AND enabled=1 AND auto_practices=1)", [&sid], |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        if !allowed {
            return Ok(Marked::Skipped);
        }
        let now = now_iso();
        // Saying the same thing again makes it the current answer. That matters
        // when a different answer was saved in between.
        let known: Option<(String, bool)> = conn.query_row(
            "SELECT id, replaced_by IS NOT NULL OR stale_at IS NOT NULL FROM scoped_memories
             WHERE scope_id=?1 AND kind=?2 AND body=?3 ORDER BY seq DESC LIMIT 1",
            params![sid, kind, body], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional().map_err(|e| e.to_string())?;
        if let Some((id, inactive)) = known {
            conn.execute("UPDATE scoped_memories SET updated_at=?2, replaced_by=NULL, stale_at=NULL WHERE id=?1", params![id, now])
                .map_err(|e| e.to_string())?;
            conn.commit().map_err(|e| e.to_string())?;
            return Ok(if inactive { Marked::Saved } else { Marked::Skipped });
        }
        let count: usize = conn.query_row(
            "SELECT COUNT(*) FROM scoped_memories WHERE scope_id=?1 AND source='marked' AND id GLOB 'marked_*'
             AND replaced_by IS NULL AND stale_at IS NULL", [&sid], |r| r.get(0),
        ).map_err(|e| e.to_string())?;
        if count >= MAX_MARKED_NOTES {
            return Ok(Marked::Full);
        }
        let mut digest = Sha256::new();
        digest.update(format!("{sid}\n{kind}\n{body}").as_bytes());
        let hash = format!("{:x}", digest.finalize());
        // An edited note keeps its ID, so the original text may be free again.
        let changed = conn.execute(
            "INSERT OR IGNORE INTO scoped_memories (id,scope_id,kind,title,body,source,updated_at,created_at,origin)
             VALUES (?1,?2,?3,'From a message',?4,'marked',?5,?5,'owner')",
            params![format!("marked_{}", &hash[..24]), sid, kind, body, now],
        ).map_err(|e| e.to_string())?;
        conn.commit().map_err(|e| e.to_string())?;
        Ok(if changed != 0 { Marked::Saved } else { Marked::Skipped })
    }

    /// Leave automatic notes that no request matched for 90 days out of recall.
    /// Rules, decisions and notes written by hand always stay. Nothing is deleted.
    pub(crate) fn set_unused_notes_aside(&self) -> Result<usize, String> {
        let cutoff = (Utc::now() - chrono::Duration::days(UNUSED_DAYS)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        self.open_conn()?.execute(
            "UPDATE scoped_memories SET stale_at=?1
             WHERE source='marked' AND id GLOB 'marked_*' AND kind NOT IN ('constraint','decision')
             AND stale_at IS NULL AND replaced_by IS NULL
             AND MAX(updated_at, COALESCE(last_recalled_at,''), COALESCE(rated_at,''), COALESCE(kept_at,'')) < ?2
             AND (SELECT value FROM memory_meta WHERE key=?3) < ?2",
            params![now_iso(), cutoff, UPGRADE],
        ).map_err(|e| e.to_string())
    }

    /// Being shown is not a vote. It only keeps a note from counting as unused.
    pub(crate) fn notes_recalled(&self, ids: &[String]) {
        let Ok(conn) = self.open_conn() else { return };
        for id in ids {
            let _ = conn.execute(
                "UPDATE scoped_memories SET recalled_count=recalled_count+1, last_recalled_at=?2 WHERE id=?1",
                params![id, now_iso()],
            );
        }
    }

    #[cfg(test)]
    pub fn rate_scoped_memory(&self, id: &str, helpful: bool) -> Result<ScopedMemoryEntry, String> {
        self.rate_note(id, helpful, Origin::Owner)
    }

    /// A vote says nothing about when the note was written, so its date stays.
    pub(crate) fn rate_note(&self, id: &str, helpful: bool, voter: Origin) -> Result<ScopedMemoryEntry, String> {
        let column = match (voter, helpful) {
            (Origin::Owner, true) => "helpful_count",
            (Origin::Owner, false) => "unhelpful_count",
            (_, true) => "agent_helpful",
            (_, false) => "agent_unhelpful",
        };
        let conn = self.open_conn()?;
        let sql = format!("UPDATE scoped_memories SET {column}={column}+1, rated_at=?1 WHERE id=?2");
        if conn.execute(&sql, params![now_iso(), id.trim()]).map_err(|e| e.to_string())? == 0 {
            return Err(format!("Memory entry '{id}' was not found."));
        }
        self.saved_note(&conn, id)
    }

    fn saved_note(&self, conn: &Connection, id: &str) -> Result<ScopedMemoryEntry, String> {
        load_scoped_entry_by_id(conn, id.trim())?.map(|e| self.visible_note(e)).ok_or_else(|| NOT_FOUND.into())
    }

    /// Up to three notes of the same kind and place that may answer the same
    /// question. The person who saved the note decides whether it replaces them.
    pub(crate) fn similar_notes(&self, note: &ScopedMemoryEntry) -> Vec<ScopedMemoryEntry> {
        let find = || -> Result<Vec<ScopedMemoryEntry>, String> {
            let conn = self.open_conn()?;
            let mut stmt = conn.prepare(&format!(
                "SELECT {NOTE_COLUMNS} FROM scoped_memories m WHERE m.scope_id=?1 AND m.kind=?2 AND m.id!=?3
                 AND m.replaced_by IS NULL ORDER BY m.updated_at DESC, m.seq DESC LIMIT 300",
            )).map_err(|e| e.to_string())?;
            let rows = stmt.query_map(params![note.scope_id, note.kind, note.id], row_to_scoped_entry).map_err(|e| e.to_string())?;
            Ok(rows.flatten().map(|other| self.visible_note(other))
                .filter(|other| other.body != HIDDEN_NOTE && eva_recall::same_subject(&other.subject(), &note.subject()))
                .take(3).collect())
        };
        find().unwrap_or_default()
    }

    pub(super) fn edit_note(&self, id: &str, edit: Edit) -> Result<ScopedMemoryEntry, String> {
        let conn = self.open_conn()?;
        let old = load_scoped_entry_by_id(&conn, id.trim())?.ok_or(NOT_FOUND)?;
        let kind = normalize_memory_kind(edit.kind.as_deref().unwrap_or(&old.kind))?;
        let title = edit.title.unwrap_or(old.title);
        let body = edit.body.unwrap_or(old.body);
        let tags = edit.tags.unwrap_or(old.tags).iter().map(|t| t.trim()).filter(|t| !t.is_empty())
            .take(12).collect::<Vec<_>>().join(", ");
        let (title, body) = (title.trim(), body.trim());
        if title.is_empty() || body.is_empty() {
            return Err("Write a title and a note.".into());
        }
        if title.chars().count() > 160 || body.chars().count() > 1800 || tags.chars().count() > 240 {
            return Err("Keep the title under 160 characters, the note under 1,800 and the tags under 240.".into());
        }
        if self.secrets_vault.unsafe_for_memory(&format!("{title}\n{body}\n{tags}")) {
            return Err(PRIVATE_NOTE.into());
        }
        conn.execute(
            "UPDATE scoped_memories SET kind=?2, title=?3, body=?4, tags=?5, origin='owner', updated_at=?6 WHERE id=?1",
            params![old.id, kind, title, body, tags, now_iso()],
        ).map_err(|e| e.to_string())?;
        self.saved_note(&conn, &old.id)
    }

    /// Mark a note as replaced by another one, or bring it back into use.
    pub(crate) fn set_note_state(&self, id: &str, state: NoteState) -> Result<ScopedMemoryEntry, String> {
        let mut db = self.open_conn()?;
        let conn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let note = load_scoped_entry_by_id(&conn, id.trim())?.ok_or(NOT_FOUND)?;
        match state {
            NoteState::Active => {
                conn.execute("UPDATE scoped_memories SET replaced_by=NULL, stale_at=NULL, kept_at=?2 WHERE id=?1", params![note.id, now_iso()])
            }
            NoteState::Replaced { by } => {
                let newer = load_scoped_entry_by_id(&conn, by.trim())?.ok_or(NOT_FOUND)?;
                if newer.id == note.id || newer.scope_id != note.scope_id || newer.replaced_by.is_some() {
                    return Err("Choose another note in use at the same place.".into());
                }
                conn.execute("UPDATE scoped_memories SET replaced_by=?2 WHERE id=?1", params![note.id, newer.id])
            }
        }.map_err(|e| e.to_string())?;
        conn.commit().map_err(|e| e.to_string())?;
        self.saved_note(&self.open_conn()?, &note.id)
    }
}

const NOT_FOUND: &str = "This note is no longer there. Reload the list.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Edit {
    title: Option<String>,
    body: Option<String>,
    kind: Option<String>,
    tags: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum NoteState {
    Active,
    Replaced { by: String },
}

fn answer(result: Result<ScopedMemoryEntry, String>) -> Response {
    match result {
        Ok(entry) => Json(json!({ "ok": true, "entry": entry })).into_response(),
        Err(e) if e == NOT_FOUND => mem_err(StatusCode::NOT_FOUND, e),
        Err(e) => mem_err(StatusCode::BAD_REQUEST, e),
    }
}

pub(super) async fn edit(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(change): Json<Edit>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    answer(st.db.edit_note(&id, change))
}

pub(super) async fn set_state(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(state): Json<NoteState>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    answer(st.db.set_note_state(&id, state))
}

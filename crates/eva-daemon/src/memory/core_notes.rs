//! Core notes: short facts and preferences that go into every chat. The owner
//! can see, edit and delete each one, and take back a change an agent made.
use super::*;

/// Changes that can still be undone. Older ones make room for new ones.
const KEEP_CHANGES: usize = 50;
const CHANGED: &str = "This note changed again after that. Open Settings, then Memory, to edit it.";
const TOO_LONG: &str = "The note was not saved. Keep its name to 80 characters and its text to 240, then save it again.";
const MISSING: &str = "This note is no longer there. Reload the list.";

#[derive(Debug, Serialize)]
pub(super) struct CoreNote {
    #[serde(flatten)]
    note: CoreStateEntry,
    /// False when the note does not fit in the prompt any more.
    in_prompt: bool,
    /// The note may contain a secret, so its text is not shown.
    protected: bool,
}

pub(super) fn upgrade(conn: &Connection) -> Result<(), String> {
    upkeep::add_column(conn, "core_state", "origin", "TEXT NOT NULL DEFAULT ''")?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS core_state_changes (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            id TEXT UNIQUE NOT NULL,
            key TEXT NOT NULL,
            before TEXT,
            after TEXT,
            changed_at TEXT NOT NULL
        );",
    ).map_err(|e| e.to_string())
}

/// A longer note is refused, because its last words can matter most.
pub(crate) fn core_note_fits(key: &str, value: &str) -> Result<(), String> {
    let fits = key.trim().chars().count() <= 80 && value.trim().chars().count() <= 240;
    if fits { Ok(()) } else { Err(TOO_LONG.into()) }
}

fn load(conn: &Connection, key: &str) -> Result<Option<CoreStateEntry>, String> {
    conn.query_row("SELECT key,value,category,updated_at,origin FROM core_state WHERE key=?1", [key], entry)
        .optional().map_err(|e| e.to_string())
}

fn entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<CoreStateEntry> {
    Ok(CoreStateEntry { key: r.get(0)?, value: r.get(1)?, category: r.get(2)?, updated_at: r.get(3)?, origin: r.get(4)? })
}

fn line(note: &CoreStateEntry) -> String {
    format!("{}: {}\n", note.key, note.value.replace('\n', " "))
}

/// Notes in the order they claim room, with whether each one still fits.
fn fitted(mut notes: Vec<CoreStateEntry>) -> Vec<(CoreStateEntry, bool)> {
    notes.sort_by(|a, b| eva_recall::core_priority(&a.category).cmp(&eva_recall::core_priority(&b.category))
        .then_with(|| b.updated_at.cmp(&a.updated_at)).then_with(|| a.key.cmp(&b.key)));
    let mut used = "<memory>\n</memory>".len();
    notes.into_iter().map(|note| {
        let size = line(&note).len();
        let fits = used + size <= MAX_CORE_YAML_CHARS;
        if fits { used += size; }
        (note, fits)
    }).collect()
}

impl EvaDb {
    fn protected(&self, note: &CoreStateEntry) -> bool {
        self.secrets_vault.unsafe_for_memory(&format!("{}={}\n{}", note.key, note.value, note.category))
    }

    /// The key, or a stand-in when the key itself may contain a secret.
    fn shown_key(&self, note: &CoreStateEntry) -> String {
        if !self.secrets_vault.unsafe_for_memory(&note.key) {
            return note.key.clone();
        }
        let hash = format!("{:x}", Sha256::digest(note.key.as_bytes()));
        format!("protected-{}", &hash[..12])
    }

    fn stored_core(&self) -> Result<Vec<CoreStateEntry>, String> {
        let conn = self.open_conn()?;
        let mut stmt = conn.prepare("SELECT key,value,category,updated_at,origin FROM core_state ORDER BY category ASC, key ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], entry).map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    /// A database created before note protection can still contain a
    /// credential. Exclude it from recall without modifying the original.
    pub fn list_core_state(&self) -> Result<Vec<CoreStateEntry>, String> {
        Ok(self.stored_core()?.into_iter().filter(|note| !self.protected(note)).collect())
    }

    /// The `<memory>` block for a prompt, at most 2,000 characters. Rules go
    /// first. A long note that does not fit never keeps a shorter one out.
    pub fn render_core_memory_yaml(&self) -> String {
        let notes = fitted(self.list_core_state().unwrap_or_default());
        let lines: String = notes.iter().filter(|(_, fits)| *fits).map(|(note, _)| line(note)).collect();
        format!("<memory>\n{lines}</memory>")
    }

    #[cfg(test)]
    pub fn patch_core_state(&self, key: &str, value: &str, category: &str) -> Result<(), String> {
        self.save_core_note(key, value, category, Origin::Owner).map(|_| ())
    }

    /// Save a core note and return the ID that can undo it.
    pub(crate) fn save_core_note(&self, key: &str, value: &str, category: &str, origin: Origin) -> Result<Option<String>, String> {
        core_note_fits(key, value)?;
        let combined = format!("{}={}\n{category}", key.trim(), value.trim());
        if self.secrets_vault.unsafe_for_memory(&combined) {
            return Err(PRIVATE_NOTE.into());
        }
        self.change_core_note(key.trim(), |conn| write_core(conn, key, value, category, origin))
    }

    /// When this note would push another one out of the prompt, or not fit
    /// itself, a message that lists the notes an agent can replace instead.
    pub(crate) fn core_notes_full(&self, key: &str, value: &str, category: &str) -> Option<String> {
        let mut notes = self.list_core_state().unwrap_or_default();
        let left_out = |notes: Vec<CoreStateEntry>| fitted(notes).iter().filter(|(_, fits)| !fits).count();
        let before = left_out(notes.clone());
        notes.retain(|note| note.key != key.trim());
        let current: String = notes.iter().map(line).collect();
        notes.push(CoreStateEntry {
            key: key.trim().into(), value: value.trim().into(), category: category.into(),
            updated_at: now_iso(), origin: String::new(),
        });
        (left_out(notes) > before).then(|| format!(
            "Core memory is full, so nothing was saved. Replace one of these notes by using its key, or ask the person to delete one in Settings, Memory.\n{current}"
        ))
    }

    pub fn delete_core_state(&self, key: &str) -> Result<Option<String>, String> {
        let key = &self.stored_core()?.into_iter().find(|note| self.shown_key(note) == key).ok_or(MISSING)?.key;
        self.change_core_note(key, |conn| {
            match conn.execute("DELETE FROM core_state WHERE key=?1", [key]).map_err(|e| e.to_string())? {
                0 => Err(MISSING.into()),
                _ => Ok(()),
            }
        })
    }

    fn change_core_note(&self, key: &str, change: impl FnOnce(&Connection) -> Result<(), String>) -> Result<Option<String>, String> {
        let mut db = self.open_conn()?;
        let conn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let before = load(&conn, key)?;
        change(&conn)?;
        // Never copy an older note that may contain a secret.
        if before.as_ref().is_some_and(|note| self.protected(note)) {
            conn.commit().map_err(|e| e.to_string())?;
            return Ok(None);
        }
        let after = load(&conn, key)?.map(|note| note.value);
        let id = format!("undo_{}", &Uuid::new_v4().simple().to_string()[..16]);
        let before = before.map(|note| serde_json::to_string(&note)).transpose().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO core_state_changes(id,key,before,after,changed_at) VALUES (?1,?2,?3,?4,?5)",
            params![id, key, before, after, now_iso()],
        ).map_err(|e| e.to_string())?;
        conn.execute(
            "DELETE FROM core_state_changes WHERE seq <= (SELECT MAX(seq) FROM core_state_changes) - ?1", [KEEP_CHANGES],
        ).map_err(|e| e.to_string())?;
        conn.commit().map_err(|e| e.to_string())?;
        Ok(Some(id))
    }

    /// Leave out the Undo of a change that was already undone or is too old.
    pub(crate) fn drop_spent_undos(&self, messages: &mut [crate::db::ChatMessage]) {
        let mut notices = messages.iter_mut().flat_map(|m| &mut m.notices).filter(|n| n.undo.is_some()).peekable();
        if notices.peek().is_none() { return }
        let open = || -> Result<std::collections::HashSet<String>, rusqlite::Error> {
            let conn = self.open_conn().map_err(|_| rusqlite::Error::InvalidQuery)?;
            let mut stmt = conn.prepare("SELECT id FROM core_state_changes")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect()
        };
        let Ok(open) = open() else { return };
        for notice in notices {
            notice.undo = notice.undo.take().filter(|id| open.contains(id));
        }
    }

    /// Put back what a change replaced. Refuses when the note changed since.
    pub(crate) fn undo_core_note(&self, id: &str) -> Result<String, String> {
        let mut db = self.open_conn()?;
        let conn = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let change: Option<(String, Option<String>, Option<String>)> = conn.query_row(
            "SELECT key,before,after FROM core_state_changes WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).optional().map_err(|e| e.to_string())?;
        let Some((key, before, after)) = change else {
            return Err("This change was already undone, or is too old to undo.".into());
        };
        if load(&conn, &key)?.map(|note| note.value) != after {
            return Err(CHANGED.into());
        }
        conn.execute("DELETE FROM core_state WHERE key=?1", [&key]).map_err(|e| e.to_string())?;
        if let Some(note) = before.and_then(|json| serde_json::from_str::<CoreStateEntry>(&json).ok()) {
            conn.execute(
                "INSERT INTO core_state(key,value,category,updated_at,origin) VALUES (?1,?2,?3,?4,?5)",
                params![note.key, note.value, note.category, note.updated_at, note.origin],
            ).map_err(|e| e.to_string())?;
        }
        conn.execute("DELETE FROM core_state_changes WHERE id=?1", [id]).map_err(|e| e.to_string())?;
        conn.commit().map_err(|e| e.to_string())?;
        Ok(key)
    }

    pub(super) fn core_notes(&self) -> Result<Vec<CoreNote>, String> {
        let (protected, open): (Vec<_>, Vec<_>) = self.stored_core()?.into_iter().partition(|note| self.protected(note));
        let hidden = protected.into_iter().map(|note| CoreNote {
            note: CoreStateEntry { key: self.shown_key(&note), value: HIDDEN_NOTE.into(), ..note },
            in_prompt: false,
            protected: true,
        });
        Ok(fitted(open).into_iter().map(|(note, in_prompt)| CoreNote { note, in_prompt, protected: false }).chain(hidden).collect())
    }
}

pub(super) fn routes<S: Clone + Send + Sync + 'static>(state: MemoryApiState) -> Router<S> {
    Router::new()
        .route("/api/local/memory/core", get(list))
        .route("/api/local/memory/core/undo", post(undo))
        .route("/api/local/memory/core/{key}", put(save).delete(remove))
        .with_state(state)
}

async fn list(State(st): State<MemoryApiState>, headers: HeaderMap) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    match st.db.core_notes() {
        Ok(notes) => {
            let left_out = notes.iter().filter(|note| !note.in_prompt && !note.protected).count();
            Json(json!({ "notes": notes, "left_out": left_out })).into_response()
        }
        Err(e) => mem_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    value: String,
    category: String,
}

async fn save(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    AxumPath(key): AxumPath<String>,
    Json(note): Json<Save>,
) -> Response {
    let actor = match crate::factories_api::owner(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    if !matches!(note.category.as_str(), "constraint" | "style" | "preference" | "project" | "status" | "fact") {
        return mem_err(StatusCode::BAD_REQUEST, "Choose one of the listed note types.");
    }
    match st.db.save_core_note(&key, &note.value, &note.category, Origin::Owner) {
        Ok(undo) => {
            st.db.append_audit(&actor, "core_note_saved", "Saved a core note in Settings");
            Json(json!({ "ok": true, "undo": undo })).into_response()
        }
        Err(e) => mem_err(StatusCode::BAD_REQUEST, e),
    }
}

async fn remove(State(st): State<MemoryApiState>, headers: HeaderMap, AxumPath(key): AxumPath<String>) -> Response {
    let actor = match crate::factories_api::owner(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    match st.db.delete_core_state(&key) {
        Ok(undo) => {
            st.db.append_audit(&actor, "core_note_deleted", "Deleted a core note");
            Json(json!({ "ok": true, "undo": undo })).into_response()
        }
        Err(e) if e == MISSING => mem_err(StatusCode::NOT_FOUND, e),
        Err(e) => mem_err(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Undo {
    id: String,
}

async fn undo(State(st): State<MemoryApiState>, headers: HeaderMap, Json(change): Json<Undo>) -> Response {
    let actor = match crate::factories_api::owner(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e,
    };
    match st.db.undo_core_note(&change.id) {
        Ok(key) => {
            st.db.append_audit(&actor, "core_note_undone", "Undid a core note change");
            Json(json!({ "ok": true, "key": key })).into_response()
        }
        Err(e) => mem_err(StatusCode::CONFLICT, e),
    }
}

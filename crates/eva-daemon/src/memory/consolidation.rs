//! Reversible grouping for automatically saved notes. No summary, background job or note writes.
use super::*;
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Preference {
    enabled: bool,
}

#[derive(Default, Serialize)]
pub(super) struct Preview {
    scope_id: String,
    enabled: bool,
    marked_count: usize,
    eligible_count: usize,
    after_count: usize,
    repeated_count: usize,
    groups: Vec<Group>,
}

#[derive(Serialize)]
struct Group {
    kind: String,
    body: String,
    count: usize,
}

// Manual notes can have a caller-provided source, but always receive a mem_ ID.
// Only collapse ordinary spaces in plain prose. Preserve case, punctuation,
// tabs, quotes, paths, code and measurements. The original is always displayed.
pub(super) fn group_key(note: &ScopedMemoryEntry) -> Option<String> {
    let text = note.body.strip_suffix('.').unwrap_or(&note.body);
    if note.source != "marked"
        || !note.id.starts_with("marked_")
        || !text.starts_with(char::is_alphabetic)
        || !text.ends_with(char::is_alphabetic)
        || !text.chars().all(|c| c == ' ' || c.is_alphabetic())
    {
        return None;
    }
    let body = note
        .body
        .split_ascii_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    Some(format!("{}:{}:{body}", note.scope_id, note.kind))
}

impl EvaDb {
    pub(super) fn consolidation(
        &self,
        id: &str,
        change: Option<bool>,
    ) -> Result<Option<Preview>, String> {
        use rusqlite::TransactionBehavior::{Deferred, Immediate};
        let mut db = self.open_conn()?;
        let tx = db
            .transaction_with_behavior(if change.is_some() {
                Immediate
            } else {
                Deferred
            })
            .map_err(|e| e.to_string())?;
        let key = format!("group_marked:{id}");
        let enabled: Option<bool> = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM memory_meta WHERE key=?2 AND value='1')
             FROM memory_scopes WHERE id=?1",
                params![id, key],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(enabled) = enabled else {
            return Ok(None);
        };
        if let Some(new) = change.filter(|v| *v != enabled) {
            tx.execute(
                "INSERT INTO memory_meta (key,value) VALUES (?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, if new { "1" } else { "0" }],
            )
            .map_err(|e| e.to_string())?;
        }
        let mut result = Preview {
            scope_id: id.into(),
            enabled: change.unwrap_or(enabled),
            ..Preview::default()
        };
        // Same order as agent recall. Grouping never promotes a rejected copy.
        let mut stmt = tx.prepare(&format!(
            "SELECT {NOTE_COLUMNS} FROM scoped_memories m
             WHERE m.scope_id=?1 AND m.source='marked' AND m.id GLOB 'marked_*'
             ORDER BY (m.helpful_count-m.unhelpful_count) DESC, m.updated_at DESC, m.seq DESC LIMIT ?2",
        )).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![id, MAX_MARKED_NOTES], row_to_scoped_entry)
            .map_err(|e| e.to_string())?;
        let mut first = HashMap::new();
        for row in rows {
            result.marked_count += 1;
            let note = self.visible_note(row.map_err(|e| e.to_string())?);
            if note.body == HIDDEN_NOTE || note.unhelpful_count > note.helpful_count
                || note.replaced_by.is_some() || note.stale_at.is_some()
            {
                continue;
            }
            result.eligible_count += 1;
            let Some(key) = group_key(&note) else {
                continue;
            };
            let index = *first.entry(key).or_insert_with(|| {
                result.groups.push(Group {
                    kind: note.kind,
                    body: note.body,
                    count: 0,
                });
                result.groups.len() - 1
            });
            result.groups[index].count += 1;
            if result.groups[index].count > 1 {
                result.repeated_count += 1;
            }
        }
        drop(stmt);
        result.groups.retain(|group| group.count > 1);
        result.after_count = result.eligible_count - result.repeated_count;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(Some(result))
    }
}

pub(super) async fn preview(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    respond(st, headers, id, None)
}

pub(super) async fn update(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(change): Json<Preference>,
) -> Response {
    respond(st, headers, id, Some(change.enabled))
}

fn respond(st: MemoryApiState, headers: HeaderMap, id: String, change: Option<bool>) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    match st.db.consolidation(&id, change) {
        Ok(Some(result)) => Json(result).into_response(),
        Ok(None) => mem_err(StatusCode::NOT_FOUND, "Choose an existing memory location."),
        Err(_) => mem_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not check repeated notes. Try again.",
        ),
    }
}

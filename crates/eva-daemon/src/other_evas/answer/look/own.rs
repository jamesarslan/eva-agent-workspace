//! The sessions of Eva Native. They are in her own database, where eva-sessions does not look.
use super::hide;
use crate::db::EvaDb;
use crate::work_sessions::{status_is_live, HarnessKind};
use eva_machines::other_eva::look::{FoundSession, Sessions};
use eva_sessions::{Find, SCAN};
use std::cmp::Reverse;

/// All that fit and are not open. An open one stands with the work that goes on now.
pub(super) fn sessions(db: &EvaDb, find: &Find) -> Result<Vec<FoundSession>, String> {
    let name = HarnessKind::Eva.label();
    if find.harness.as_deref().is_some_and(|wanted| !wanted.eq_ignore_ascii_case(name) && !wanted.eq_ignore_ascii_case("eva")) {
        return Ok(Vec::new());
    }
    let before = match find.before.as_deref().map(place) {
        Some(None) => return Ok(Vec::new()),
        before => before.flatten(),
    };
    let words: Vec<String> = find.words.iter().flat_map(|w| w.split_whitespace()).map(str::to_lowercase).collect();
    let conn = db.open_conn()?;
    let sql = "SELECT id, title, cwd, status, updated_at FROM work_sessions WHERE harness = 'eva' ORDER BY updated_at DESC, id LIMIT ?1";
    let mut rows = conn.prepare(sql).map_err(|e| e.to_string())?;
    let text = |r: &rusqlite::Row<'_>| Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?]);
    let rows = rows.query_map([SCAN as i64], text).map_err(|e| e.to_string())?;
    let mut found = Vec::new();
    for row in rows {
        let [id, title, folder, status, updated]: [String; 5] = row.map_err(|e| e.to_string())?;
        let project = folder.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default();
        let about = format!("{title}\n{folder}").to_lowercase();
        let fits = find.project.as_deref().is_none_or(|wanted| wanted == project) && words.iter().all(|word| about.contains(word));
        let session = FoundSession {
            title: hide(db, &title),
            project: hide(db, project),
            // One that broke off can go on. After its end there is only its text.
            can_continue: status != "ended",
            running: false,
            harness: name.into(),
            updated: Some(updated),
            id,
        };
        if fits && !status_is_live(&status) && before.is_none_or(|before| place_of(&session) > before) {
            found.push(session);
        }
    }
    Ok(found)
}

/// One page of both kinds. The next one starts where this one ends, for both.
pub(super) fn together(page: Sessions, own: Vec<FoundSession>, limit: usize) -> Sessions {
    let mut sessions = page.sessions;
    sessions.extend(own);
    sessions.sort_by(|a, b| place_of(a).cmp(&place_of(b)));
    let more = sessions.len() > limit || page.next.is_some();
    sessions.truncate(limit);
    let next = sessions.last().map(place_of).filter(|_| more).map(|(Reverse(at), id)| format!("{at}-{id}"));
    Sessions { sessions, next }
}

/// Newest first, as eva-sessions sorts its own.
fn place_of(session: &FoundSession) -> (Reverse<i64>, &str) {
    let at = session.updated.as_deref().and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok());
    (Reverse(at.map_or(0, |at| at.timestamp())), &session.id)
}

/// The end of the page before: the second and the id of its last session.
fn place(before: &str) -> Option<(Reverse<i64>, &str)> {
    let (at, id) = before.rsplit_once('-')?;
    Some((Reverse(at.parse().ok()?), id))
}

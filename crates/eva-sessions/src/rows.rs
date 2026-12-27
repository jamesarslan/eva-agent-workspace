//! Sessions that a program keeps in a database. It is opened read-only.
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Row};
use serde_json::Value;

use crate::paths::{is_valid_session_id, stamp_millis, stamp_secs};
use crate::readers::{content_text, Start};

/// The rows of one Hermes chat, `?1` being the newest. A chat that became too long goes on in a
/// new row whose parent ended for that reason.
pub(crate) const HERMES_CHAIN: &str = "WITH RECURSIVE chain(id, back) AS (
    SELECT ?1, 0 UNION ALL
    SELECT p.id, back + 1 FROM chain JOIN sessions s ON s.id = chain.id JOIN sessions p ON p.id = s.parent_session_id
    WHERE p.end_reason = 'compression' AND back < 1000)";

pub(crate) fn open(database: &Path) -> rusqlite::Result<Connection> {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let con = Connection::open_with_flags(database, flags)?;
    con.busy_timeout(Duration::from_millis(500))?;
    Ok(con)
}

/// All sessions of a person with the Unix seconds of their last change, without their first
/// message.
pub(crate) fn sessions(harness: &str, database: &Path) -> Vec<(i64, Start)> {
    if !fs::metadata(database).is_ok_and(|meta| meta.is_file()) {
        return Vec::new();
    }
    let found = open(database).and_then(|con| match harness {
        "opencode" => opencode(&con),
        "Hermes" => hermes(&con),
        _ => Ok(Vec::new()),
    });
    let mut found = found.unwrap_or_default();
    found.retain(|(_, start)| is_valid_session_id(&start.session));
    found
}

fn opencode(con: &Connection) -> rusqlite::Result<Vec<(i64, Start)>> {
    let mut asked = con.prepare(
        "SELECT id, title, directory, time_created, time_updated FROM session
         WHERE parent_id IS NULL AND time_archived IS NULL",
    )?;
    let found = asked.query_map([], |row| {
        let created: i64 = row.get(3)?;
        let updated = row.get::<_, Option<i64>>(4)?.filter(|at| *at != 0);
        let start = Start {
            session: row.get(0)?,
            title: text(row, 1)?,
            folder: row.get(2)?,
            date: stamp_millis(created),
            ..Start::default()
        };
        Ok((updated.unwrap_or(created).div_euclid(1000), start))
    })?;
    Ok(found.flatten().collect())
}

/// Only what a person started in the terminal or in the app, and not what came from a messenger, a
/// schedule or another agent. Of a chat that goes on in a new row only the newest row counts.
fn hermes(con: &Connection) -> rusqlite::Result<Vec<(i64, Start)>> {
    let has = columns(con, "sessions");
    // Older versions have fewer columns.
    let or = |name: &str, instead: &str| {
        if has.contains(name) { format!("s.{name}") } else { instead.to_owned() }
    };
    let mut asked = con.prepare(&format!(
        "SELECT s.id, {title}, {cwd}, s.started_at, COALESCE({active}, s.ended_at, s.started_at)
         FROM sessions s LEFT JOIN sessions p ON p.id = s.parent_session_id
         WHERE s.source IN ('cli', 'desktop', 'local', 'tui') AND {archived} = 0 AND {hidden} = 0
            AND (p.id IS NULL OR p.end_reason IN ('compression', 'branched'))
            AND NOT (COALESCE(s.end_reason, '') = 'compression'
                AND EXISTS (SELECT 1 FROM sessions c WHERE c.parent_session_id = s.id))",
        title = or("title", "NULL"),
        cwd = or("cwd", "NULL"),
        active = or("last_activity_at", "NULL"),
        archived = or("archived", "0"),
        hidden = or("hidden", "0"),
    ))?;
    let found = asked.query_map([], |row| {
        let start = Start {
            session: row.get(0)?,
            title: text(row, 1)?,
            folder: text(row, 2)?,
            date: stamp_secs(row.get::<_, f64>(3)? as i64),
            ..Start::default()
        };
        Ok((row.get::<_, f64>(4)? as i64, start))
    })?;
    Ok(found.flatten().collect())
}

/// What the person said first in one session, or nothing.
pub(crate) fn first_message(harness: &str, database: &Path, session: &str) -> String {
    let sql = match harness {
        "opencode" => {
            "SELECT json_extract(p.data, '$.text') FROM message m JOIN part p ON p.message_id = m.id
             WHERE m.session_id = ?1 AND json_extract(m.data, '$.role') = 'user'
                AND json_extract(p.data, '$.type') = 'text'
             ORDER BY m.time_created, m.id, p.time_created, p.id LIMIT 1"
        }
        .to_owned(),
        _ => format!(
            "{HERMES_CHAIN} SELECT m.content FROM messages m JOIN chain ON chain.id = m.session_id
             WHERE m.role = 'user' AND m.content <> '' ORDER BY back DESC, m.id LIMIT 1"
        ),
    };
    let said = open(database).and_then(|con| con.query_row(&sql, [session], |row| text(row, 0)));
    content_text(&hermes_content(&said.unwrap_or_default()))
}

fn text(row: &Row, at: usize) -> rusqlite::Result<String> {
    Ok(row.get::<_, Option<String>>(at)?.unwrap_or_default())
}

/// The names of the columns that a table has.
pub(crate) fn columns(con: &Connection, table: &str) -> HashSet<String> {
    let names = con.prepare("SELECT name FROM pragma_table_info(?1)").and_then(|mut asked| {
        let names = asked.query_map([table], |row| row.get(0))?.flatten().collect();
        Ok(names)
    });
    names.unwrap_or_default()
}

/// Hermes keeps a list of parts as JSON behind this mark, and one text as it is.
pub(crate) fn hermes_content(saved: &str) -> Value {
    let parts = saved.strip_prefix("\0json:").and_then(|json| serde_json::from_str(json).ok());
    parts.unwrap_or_else(|| Value::String(saved.to_owned()))
}

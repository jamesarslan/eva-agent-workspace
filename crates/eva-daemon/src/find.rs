//! `POST /api/search`: one search over the words of all chats and of Work on this computer, for
//! Search in the page. What a model thought and what tools printed is not looked through.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::chat_history::matching_line;
use crate::config::EvaConfig;
use crate::db::EvaDb;

const SHOWN: usize = 40;
const WORDS: usize = 16;
const PATIENCE: Duration = Duration::from_secs(3);
/// Rows between two looks at the clock.
const STEP: i64 = 4000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Chat,
    Session,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum By {
    You,
    Eva,
}

/// One chat or session with its newest matching message, title or exact ID.
#[derive(Clone, Debug, Serialize)]
struct Hit {
    kind: Kind,
    agent: String,
    id: String,
    title: String,
    project: String,
    archived: bool,
    at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    by: Option<By>,
    line: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    message_id: Option<i64>,
    #[serde(skip)]
    named: bool,
}

#[derive(Debug, Serialize)]
struct Found {
    found: Vec<Hit>,
    /// There is more than this, or the time was over.
    more: bool,
}

#[derive(Clone)]
struct Find {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
}

#[derive(Deserialize)]
struct Asked {
    q: String,
}

pub(crate) fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    Router::new().route("/api/search", post(answer)).with_state(Find { cfg, db })
}

struct Cancel(Arc<AtomicBool>);

impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

async fn answer(State(st): State<Find>, headers: HeaderMap, Json(asked): Json<Asked>) -> Response {
    if let Err(no) = crate::check_cf_access(&st.cfg, &headers) {
        return no.into_response();
    }
    let stop = Arc::new(AtomicBool::new(false));
    let _cancel = Cancel(Arc::clone(&stop));
    let found = tokio::task::spawn_blocking(move || search(&st.db, &asked.q, Instant::now() + PATIENCE, &stop)).await;
    let body = match found {
        Ok(Ok(found)) => Json(found).into_response(),
        _ => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error":"Could not search your chats and Work. Try again."}))).into_response(),
    };
    ([(header::CACHE_CONTROL, "no-store")], body).into_response()
}

/// Gives chats at most half of the remaining time so Work always gets its own share.
fn split_until(now: Instant, until: Instant) -> (Instant, Instant) {
    (now + until.saturating_duration_since(now) / 2, until)
}

fn search(db: &EvaDb, asked: &str, until: Instant, stop: &AtomicBool) -> Result<Found, String> {
    search_within(db, asked, None, until, stop)
}

fn search_within(
    db: &EvaDb,
    asked: &str,
    chats_until: Option<Instant>,
    work_until: Instant,
    stop: &AtomicBool,
) -> Result<Found, String> {
    let mut words: Vec<String> = asked.split_whitespace().take(WORDS).map(str::to_lowercase).collect();
    words.dedup();
    if asked.trim().chars().count() < 2 {
        return Ok(Found { found: Vec::new(), more: false });
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(Found { found: Vec::new(), more: true });
    }
    let ascii_words = words.iter().all(|w| w.is_ascii());
    let exact = |hit: &Hit| hit.id == asked.trim();
    let conn = db.open_conn()?;
    let (mut chats, mut sessions) = places(&conn, stop).map_err(|e| e.to_string())?;
    for place in chats.values_mut().flat_map(HashMap::values_mut).chain(sessions.values_mut()) {
        if stop.load(Ordering::Relaxed) {
            return Ok(Found { found: Vec::new(), more: true });
        }
        if exact(&place.hit) {
            scrub_place(db, place);
            place.hit.named = true;
        } else if fits_title(&words, &place.hit.title, ascii_words) {
            scrub_place(db, place);
            if fits_title(&words, &place.hit.title, ascii_words) {
                place.hit.named = true;
            }
        }
    }
    let (chats_until, work_until) = match chats_until {
        Some(limit) => (limit, work_until),
        None => split_until(Instant::now(), work_until),
    };
    let mut look = Look { db, words, ascii_words, stop, chats, sessions, more: false };
    look.chats(&conn, chats_until).and_then(|()| look.work(&conn, work_until)).map_err(|e| e.to_string())?;
    let mut found: Vec<Hit> = look
        .chats
        .into_values()
        .flat_map(HashMap::into_values)
        .chain(look.sessions.into_values())
        .filter_map(|place| (place.hit.named || place.hit.by.is_some()).then_some(place.hit))
        .collect();
    found.sort_by(|a, b| {
        exact(b)
            .cmp(&exact(a))
            .then_with(|| b.named.cmp(&a.named))
            .then_with(|| b.at.cmp(&a.at))
            .then_with(|| a.id.cmp(&b.id))
    });
    let more = look.more || found.len() > SHOWN;
    found.truncate(SHOWN);
    Ok(Found { found, more })
}

struct Place {
    hit: Hit,
    scrubbed: bool,
}

fn scrub_place(db: &EvaDb, place: &mut Place) {
    if !place.scrubbed {
        place.hit.title = db.secrets_vault.scrub_output(&place.hit.title);
        if place.hit.kind == Kind::Session && !place.hit.agent.is_empty() {
            place.hit.agent = db.secrets_vault.scrub_output(&place.hit.agent);
        }
        place.scrubbed = true;
    }
}

fn contains_ascii(haystack: &str, word: &str) -> bool {
    let (h, n) = (haystack.as_bytes(), word.as_bytes());
    n.is_empty() || h.windows(n.len()).any(|w| w[0].to_ascii_lowercase() == n[0] && w.eq_ignore_ascii_case(n))
}

fn any_word(words: &[String], text: &str, ascii_words: bool) -> bool {
    if ascii_words && text.is_ascii() {
        words.iter().any(|w| contains_ascii(text, w))
    } else {
        let lower = text.to_lowercase();
        words.iter().any(|w| lower.contains(w.as_str()))
    }
}

fn fits_title(words: &[String], title: &str, ascii_words: bool) -> bool {
    if ascii_words && title.is_ascii() {
        words.iter().all(|w| contains_ascii(title, w))
    } else {
        let title = title.to_lowercase();
        words.iter().all(|w| title.contains(w.as_str()))
    }
}

/// True when at least one word is in `text` and every word is in `title` or `text`.
fn matches_message(words: &[String], title: &str, text: &str, ascii_words: bool) -> bool {
    if ascii_words && text.is_ascii() {
        if !words.iter().any(|w| contains_ascii(text, w)) {
            return false;
        }
        if words.len() == 1 {
            return true;
        }
        if title.is_ascii() {
            return words.iter().all(|w| contains_ascii(text, w) || contains_ascii(title, w));
        }
        let title = title.to_lowercase();
        return words.iter().all(|w| contains_ascii(text, w) || title.contains(w.as_str()));
    }
    let text = text.to_lowercase();
    if !words.iter().any(|w| text.contains(w.as_str())) {
        return false;
    }
    if words.len() == 1 {
        return true;
    }
    let title = title.to_lowercase();
    words.iter().all(|w| text.contains(w.as_str()) || title.contains(w.as_str()))
}

type ChatsMap = HashMap<String, HashMap<String, Place>>;
type SessionsMap = HashMap<String, Place>;

/// All chats and sessions that somebody can open, archived ones too.
fn places(conn: &Connection, stop: &AtomicBool) -> rusqlite::Result<(ChatsMap, SessionsMap)> {
    let mut chats: ChatsMap = HashMap::new();
    let mut sessions: SessionsMap = HashMap::new();
    {
        let mut rows = conn.prepare(
            "SELECT t.dot_id, t.id, t.title, COALESCE(p.name,''), t.archived_at IS NOT NULL, t.updated_at
             FROM threads t JOIN dots d ON d.id=t.dot_id AND d.enabled=1 LEFT JOIN projects p ON p.id=t.project_id
             WHERE t.deleted_at IS NULL AND COALESCE(p.shown,1)=1",
        )?;
        let mut step = rows.query([])?;
        while let Some(r) = step.next()? {
            if stop.load(Ordering::Relaxed) {
                return Ok((chats, sessions));
            }
            let agent: String = r.get(0)?;
            let id: String = r.get(1)?;
            let hit = Hit {
                kind: Kind::Chat,
                agent: agent.clone(),
                id: id.clone(),
                title: r.get(2)?,
                project: r.get(3)?,
                archived: r.get(4)?,
                at: r.get(5)?,
                by: None,
                line: String::new(),
                message_id: None,
                named: false,
            };
            chats.entry(agent).or_default().insert(id, Place { hit, scrubbed: false });
        }
    }
    // What was said before Eva had more than one chat with an agent, only where such messages exist.
    {
        let mut rows = conn.prepare(
            "SELECT d.id,
               (SELECT MAX(m.created_at) FROM messages m
                WHERE m.dot_id=d.id AND m.thread_id='' AND m.sender IN ('user','assistant'))
             FROM dots d WHERE d.enabled=1",
        )?;
        let mut step = rows.query([])?;
        while let Some(r) = step.next()? {
            let agent: String = r.get(0)?;
            let Some(at): Option<String> = r.get(1)? else { continue };
            let hit = Hit {
                kind: Kind::Chat,
                agent: agent.clone(),
                id: String::new(),
                title: "Earlier messages".into(),
                project: String::new(),
                archived: false,
                at,
                by: None,
                line: String::new(),
                message_id: None,
                named: false,
            };
            chats.entry(agent).or_default().insert(String::new(), Place { hit, scrubbed: true });
        }
    }
    {
        let mut rows = conn.prepare(
            "SELECT COALESCE(w.assigned_name,''), w.harness, w.id, w.title, COALESCE(p.name,w.project_name), w.archived, w.updated_at
             FROM work_sessions w LEFT JOIN projects p ON p.id=w.project_id WHERE COALESCE(p.shown,1)=1",
        )?;
        let mut step = rows.query([])?;
        while let Some(r) = step.next()? {
            if stop.load(Ordering::Relaxed) {
                return Ok((chats, sessions));
            }
            let assigned: String = r.get(0)?;
            let harness: String = r.get(1)?;
            let id: String = r.get(2)?;
            if id.is_empty() {
                continue;
            }
            let agent = if assigned.is_empty() {
                crate::model_catalog::engine_label(&harness).to_string()
            } else {
                assigned
            };
            let hit = Hit {
                kind: Kind::Session,
                agent,
                id: id.clone(),
                title: r.get(3)?,
                project: r.get(4)?,
                archived: r.get(5)?,
                at: r.get(6)?,
                by: None,
                line: String::new(),
                message_id: None,
                named: false,
            };
            sessions.insert(id, Place { hit, scrubbed: false });
        }
    }
    Ok((chats, sessions))
}

fn record_hit(
    db: &EvaDb,
    words: &[String],
    ascii_words: bool,
    place: &mut Place,
    by: By,
    text: &str,
    at: impl FnOnce() -> rusqlite::Result<String>,
    message_id: Option<i64>,
) -> rusqlite::Result<bool> {
    if !matches_message(words, &place.hit.title, text, ascii_words) {
        return Ok(false);
    }
    // Whoever looks for a saved secret does not find it.
    scrub_place(db, place);
    let text = db.secrets_vault.scrub_output(text);
    if !matches_message(words, &place.hit.title, &text, ascii_words) {
        return Ok(false);
    }
    place.hit.by = Some(by);
    place.hit.line = matching_line(&text, words);
    place.hit.at = at()?;
    place.hit.message_id = message_id;
    Ok(true)
}

struct Look<'a> {
    db: &'a EvaDb,
    words: Vec<String>,
    ascii_words: bool,
    stop: &'a AtomicBool,
    chats: ChatsMap,
    sessions: SessionsMap,
    more: bool,
}

impl Look<'_> {
    /// Goes back through a table by rowid, until there is enough, the time is over, or the request left.
    fn back(
        &mut self,
        conn: &Connection,
        table: &str,
        sql: &str,
        until: Instant,
        mut each: impl FnMut(&mut Self, &Row) -> rusqlite::Result<bool>,
    ) -> rusqlite::Result<()> {
        let mut before: Option<i64> = conn.query_row(&format!("SELECT MAX(rowid) FROM {table}"), [], |r| r.get(0))?;
        let mut rows = conn.prepare(sql)?;
        let mut matched = 0usize;
        while let Some(top) = before {
            if self.stop.load(Ordering::Relaxed) || matched > SHOWN || Instant::now() >= until {
                self.more = true;
                break;
            }
            let mut step = rows.query(params![top, STEP])?;
            let (mut seen, mut last) = (0i64, top);
            while let Some(row) = step.next()? {
                if self.stop.load(Ordering::Relaxed) {
                    self.more = true;
                    return Ok(());
                }
                last = row.get(0)?;
                seen += 1;
                if each(self, row)? {
                    matched += 1;
                }
            }
            before = (seen == STEP).then(|| last.checked_sub(1)).flatten();
        }
        Ok(())
    }

    fn chats(&mut self, conn: &Connection, until: Instant) -> rusqlite::Result<()> {
        let sql = "SELECT rowid, dot_id, COALESCE(thread_id,''), sender,
                   CASE WHEN sender IN ('user','assistant') THEN content END,
                   created_at, id
            FROM messages WHERE rowid<=?1 ORDER BY rowid DESC LIMIT ?2";
        self.back(conn, "messages", sql, until, |look, r| {
            let Ok(text) = r.get_ref(4)?.as_str() else { return Ok(false) };
            let dot = r.get_ref(1)?.as_str()?;
            let thread = r.get_ref(2)?.as_str()?;
            let Some(place) = look.chats.get_mut(dot).and_then(|m| m.get_mut(thread)) else { return Ok(false) };
            if place.hit.by.is_some() {
                return Ok(false);
            }
            let by = if r.get_ref(3)?.as_str()? == "user" { By::You } else { By::Eva };
            record_hit(look.db, &look.words, look.ascii_words, place, by, text, || r.get(5), r.get(6)?)
        })
    }

    fn work(&mut self, conn: &Connection, until: Instant) -> rusqlite::Result<()> {
        let sql = "SELECT rowid, session_id, kind,
                   CASE WHEN kind IN ('user_message','assistant_text') THEN payload_json END,
                   created_at
            FROM work_session_events WHERE rowid<=?1 ORDER BY rowid DESC LIMIT ?2";
        let raw_ok = self.words.iter().all(|w| !w.contains(['"', '\\', '/']));
        self.back(conn, "work_session_events", sql, until, |look, r| {
            let Ok(raw) = r.get_ref(3)?.as_str() else { return Ok(false) };
            let sid = r.get_ref(1)?.as_str()?;
            let Some(place) = look.sessions.get_mut(sid) else { return Ok(false) };
            if place.hit.by.is_some() {
                return Ok(false);
            }
            if raw_ok && !raw.contains("\\u") && !any_word(&look.words, raw, look.ascii_words) {
                return Ok(false);
            }
            let said: Value = serde_json::from_str(raw).unwrap_or_default();
            let mine = r.get_ref(2)?.as_str()? == "user_message";
            let text = said["message"].as_str().filter(|_| mine).or_else(|| said["text"].as_str()).unwrap_or_default();
            let by = if mine { By::You } else { By::Eva };
            record_hit(look.db, &look.words, look.ascii_words, place, by, text, || r.get(4), None)
        })
    }
}

#[cfg(test)]
mod tests;

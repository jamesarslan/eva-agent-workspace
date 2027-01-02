//! Chats a person puts away, deletes or looks through, and answers that make way for new ones.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::EvaConfig;
use crate::db::{ChatThread, EvaDb, CHAT_BUSY, CHAT_CHANGED};

/// Undo brings a deleted chat back for this long. Then its messages and files are removed.
pub(crate) const UNDO_SECONDS: u64 = 60;
pub(crate) const STILL_ANSWERING: &str =
    "Eva is still answering in this chat. Stop the answer, then delete the chat.";

const SEARCH_LIMIT: usize = 40;
/// Characters of a found line, so one long paragraph still fits in the list.
const LINE_CHARS: usize = 160;

pub(crate) fn init_schema(conn: &Connection) -> Result<(), String> {
    for (column, kind) in [("archived_at", "TEXT"), ("deleted_at", "INTEGER"), ("asks", "TEXT")] {
        if conn.prepare(&format!("SELECT {column} FROM threads LIMIT 0")).is_err() {
            conn.execute(&format!("ALTER TABLE threads ADD COLUMN {column} {kind}"), [])
                .map_err(|e| format!("Could not add chat {column}: {e}"))?;
        }
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS threads_archived ON threads(id) WHERE archived_at IS NOT NULL AND deleted_at IS NULL",
        [],
    )
    .map_err(|e| format!("Could not index archived chats: {e}"))?;
    Ok(())
}

/// The newest message of a chat that holds the words a person looked for.
#[derive(Debug, Serialize, PartialEq)]
pub(crate) struct Found {
    pub thread_id: String,
    pub title: String,
    pub archived: bool,
    pub message_id: i64,
    pub sender: String,
    pub line: String,
    pub created_at: String,
}

fn text(e: rusqlite::Error) -> String {
    e.to_string()
}

fn answering(conn: &Connection, dot: &str, thread: &str) -> Result<bool, String> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages
          WHERE dot_id=?1 AND COALESCE(thread_id,'')=?2 AND turn_outcome='running')",
        params![dot, thread],
        |r| r.get(0),
    )
    .map_err(text)
}

impl EvaDb {
    pub(crate) fn archived_threads(&self, dot: &str, limit: usize) -> Result<Vec<ChatThread>, String> {
        self.threads(dot, limit, true)
    }

    /// Put a chat away, or bring it back. False when there is no such chat.
    pub(crate) fn archive_thread(&self, dot: &str, thread: &str, archived: bool) -> Result<bool, String> {
        let at = archived.then(crate::db::now_iso);
        self.ask_again(&crate::asking_off::Scope::chat(dot, thread));
        self.open_conn()?
            .execute(
                "UPDATE threads SET archived_at=?3 WHERE id=?2 AND dot_id=?1 AND deleted_at IS NULL",
                params![dot, thread, at],
            )
            .map(|n| n > 0)
            .map_err(text)
    }

    /// Hide a chat everywhere. `restore_thread` brings it back until it is purged.
    pub(crate) fn delete_thread(&self, dot: &str, thread: &str) -> Result<bool, String> {
        let mut conn = self.open_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(text)?;
        if answering(&tx, dot, thread)? {
            return Err(STILL_ANSWERING.into());
        }
        let hidden = tx
            .execute(
                "UPDATE threads SET deleted_at=unixepoch() WHERE id=?2 AND dot_id=?1 AND deleted_at IS NULL",
                params![dot, thread],
            )
            .map_err(text)?;
        tx.commit().map_err(text)?;
        self.ask_again(&crate::asking_off::Scope::chat(dot, thread));
        Ok(hidden > 0)
    }

    pub(crate) fn restore_thread(&self, dot: &str, thread: &str) -> Result<bool, String> {
        self.open_conn()?
            .execute("UPDATE threads SET deleted_at=NULL WHERE id=?2 AND dot_id=?1", params![dot, thread])
            .map(|n| n > 0)
            .map_err(text)
    }

    /// Remove chats that were deleted at least `seconds` ago, with everything saved for them.
    pub(crate) fn purge_deleted_threads(&self, seconds: u64) -> Result<usize, String> {
        let mut conn = self.open_conn()?;
        let gone: Vec<(String, String)> = {
            let mut found = conn
                .prepare("SELECT dot_id, id FROM threads WHERE deleted_at <= unixepoch() - ?1")
                .map_err(text)?;
            let rows = found.query_map([seconds as i64], |r| Ok((r.get(0)?, r.get(1)?))).map_err(text)?;
            rows.collect::<Result<_, _>>().map_err(text)?
        };
        for (dot, thread) in &gone {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(text)?;
            let key = params![dot, thread];
            crate::chat_files::release(&tx, dot, thread, 0)?;
            remove_messages(&tx, dot, thread, 0)?;
            crate::asking_off::forget_chat(&tx, dot, thread)?;
            crate::open_folder::forget_chat(&tx, dot, thread)?;
            for sql in [
                "DELETE FROM chat_session_allows WHERE dot_id=?1 AND thread_id=?2",
                "DELETE FROM messaging_chats WHERE agent=?1 AND thread=?2",
                "DELETE FROM learning_runs WHERE dot_id=?1 AND thread_id=?2",
                "DELETE FROM usage_of WHERE conversation=?1 || '/' || ?2",
                "DELETE FROM threads WHERE dot_id=?1 AND id=?2",
            ] {
                tx.execute(sql, key).map_err(text)?;
            }
            tx.commit().map_err(text)?;
            // The steps of its answers. Old ones go on their own, so a failure here can wait.
            let _ = conn.execute("DELETE FROM turn_events WHERE dot_id=?1 AND thread_id=?2", key);
            forget_sessions(&self.data_dir(), dot, thread);
        }
        crate::chat_files::sweep(&conn, &self.data_dir())?;
        crate::work_files::sweep(&conn, &self.data_dir())?;
        Ok(gone.len())
    }

    /// The newest matching message of each chat. Every word must be in the same message;
    /// capital letters do not matter.
    pub(crate) fn search_messages(&self, dot: &str, query: &str) -> Result<Vec<Found>, String> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.open_conn()?;
        let mut rows = conn
            .prepare(
                "SELECT m.id, COALESCE(m.thread_id,''), COALESCE(t.title,''), t.archived_at IS NOT NULL,
                        m.sender, m.content, m.created_at
                 FROM messages m LEFT JOIN threads t ON t.id=m.thread_id AND t.dot_id=m.dot_id
                 WHERE m.dot_id=?1 AND m.sender IN ('user','assistant')
                   AND (COALESCE(m.thread_id,'')='' OR (t.id IS NOT NULL AND t.deleted_at IS NULL))
                 ORDER BY m.id DESC",
            )
            .map_err(text)?;
        let mut rows = rows.query([dot]).map_err(text)?;
        let mut found: Vec<Found> = Vec::new();
        while let Some(row) = rows.next().map_err(text)? {
            let thread_id: String = row.get(1).map_err(text)?;
            if found.iter().any(|f| f.thread_id == thread_id) {
                continue;
            }
            let title: String = row.get(2).map_err(text)?;
            let content: String = row.get(5).map_err(text)?;
            let lower = content.to_lowercase();
            let title_lower = title.to_lowercase();
            let line = if words.iter().all(|w| lower.contains(w.as_str())) {
                matching_line(&content, &words)
            } else if words.iter().all(|w| title_lower.contains(w.as_str())) {
                title.clone()
            } else {
                continue;
            };
            found.push(Found {
                message_id: row.get(0).map_err(text)?,
                thread_id,
                title,
                archived: row.get(3).map_err(text)?,
                sender: row.get(4).map_err(text)?,
                line,
                created_at: row.get(6).map_err(text)?,
            });
            if found.len() == SEARCH_LIMIT {
                break;
            }
        }
        Ok(found)
    }
}

impl EvaDb {
    /// A chat that holds what was said in another program. Bringing the same one again opens it,
    /// also after it was archived or deleted. Nothing in it counts as typed in Eva.
    pub(crate) fn bring_thread(
        &self, dot: &str, carried: &eva_local::CarrySessionReport, said: &[eva_harness::Message],
    ) -> Result<ChatThread, String> {
        use sha2::{Digest, Sha256};
        let key: [u8; 32] = Sha256::digest(format!("{dot}\0{}", carried.id)).into();
        let id = uuid::Builder::from_bytes(key[..16].try_into().expect("16 of 32 bytes")).into_uuid().to_string();
        let folder = crate::projects::canonicalize_clean(&carried.folder).map_err(|e| e.to_string())?;
        let project = crate::projects::project_by_folder(self, &folder.to_string_lossy())?.map(|p| p.id);
        let scrub = |s: &str| self.secrets_vault.scrub_output(s);
        // Some programs give a chat no name of its own. Then its first question is the name.
        let question = said.iter().find_map(|m| match m {
            eva_harness::Message::User { content, .. } => content.lines().map(str::trim).find(|l| !l.is_empty()),
            _ => None,
        });
        let named = carried.source_title.trim();
        let named = if named.is_empty() || named == format!("{} session", carried.source_tool) { question } else { Some(named) };
        let title: String = scrub(named.unwrap_or("Earlier chat")).chars().take(60).collect();
        let mut conn = self.open_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(text)?;
        let now = crate::db::now_iso();
        let new = tx
            .execute(
                "INSERT INTO threads (id, dot_id, title, created_at, updated_at, project_id) VALUES (?1,?2,?3,?4,?4,?5)
                 ON CONFLICT(id) DO NOTHING",
                params![id, dot, title, now, project],
            )
            .map_err(text)?;
        tx.execute("UPDATE threads SET archived_at=NULL, deleted_at=NULL WHERE id=?1", [&id]).map_err(text)?;
        for message in said.iter().filter(|_| new == 1) {
            let (sender, by, content) = match message {
                eva_harness::Message::User { content, .. } => ("user", "", content),
                eva_harness::Message::Assistant { content, .. } => ("assistant", carried.source_tool.as_str(), content),
                _ => continue,
            };
            tx.execute(
                "INSERT INTO messages (dot_id, thread_id, sender, model_used, content, created_at) VALUES (?1,?2,?3,?4,?5,?6)",
                params![dot, id, sender, by, scrub(content), now],
            )
            .map_err(text)?;
        }
        tx.commit().map_err(text)?;
        self.get_thread(&id)?.ok_or_else(|| "The chat was not saved.".into())
    }

    /// A new chat with everything up to and including one message. Its files are copied, the limits
    /// chosen for its tools stay, and permissions given for the old chat do not come along.
    pub(crate) fn branch_thread(&self, dot: &str, thread: &str, message: i64) -> Result<Option<ChatThread>, String> {
        let Some(from) = self.get_thread(thread)?.filter(|t| t.dot_id == dot) else { return Ok(None) };
        let title: String = format!("Branch of {}", from.title).chars().take(60).collect();
        let mut conn = self.open_conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(text)?;
        let known = "SELECT EXISTS(SELECT 1 FROM messages WHERE id=?3 AND dot_id=?1 AND thread_id=?2)";
        if !tx.query_row(known, params![dot, thread, message], |r| r.get::<_, bool>(0)).map_err(text)? {
            return Ok(None);
        }
        let (id, now) = (uuid::Uuid::new_v4().to_string(), crate::db::now_iso());
        tx.execute(
            "INSERT INTO threads (id, dot_id, title, created_at, updated_at, project_id, asks) VALUES (?1,?2,?3,?4,?4,?5,?6)",
            params![id, dot, title, now, from.project_id, from.asks],
        )
        .map_err(text)?;
        // A branch copies the messages, not the phone's right to reply.
        tx.execute(
            "INSERT INTO messaging_threads(thread) SELECT ?2 FROM messaging_threads WHERE thread=?1",
            params![thread, id],
        )
        .map_err(text)?;
        let reset: Option<i64> = tx
            .query_row("SELECT plugin_reset_through FROM threads WHERE id=?1", [thread], |r| r.get(0))
            .map_err(text)?;
        let old: Vec<i64> = {
            let mut found = tx
                .prepare("SELECT id FROM messages WHERE dot_id=?1 AND thread_id=?2 AND id<=?3 AND COALESCE(turn_outcome,'')<>'running' ORDER BY id")
                .map_err(text)?;
            let rows = found.query_map(params![dot, thread, message], |r| r.get(0)).map_err(text)?;
            rows.collect::<Result<_, _>>().map_err(text)?
        };
        for was in old {
            tx.execute(
                "INSERT INTO messages (dot_id, thread_id, sender, model_used, content, notices, tools_used, tools_used_omitted,
                    created_at, turn_outcome, route_engine, route_profile, route_plugins, route_model, route_target, typed_in_eva)
                 SELECT dot_id, ?2, sender, model_used, content, notices, tools_used, tools_used_omitted,
                    created_at, turn_outcome, route_engine, route_profile, route_plugins, route_model, route_target, typed_in_eva
                 FROM messages WHERE id=?1",
                params![was, id],
            )
            .map_err(text)?;
            let copy = tx.last_insert_rowid();
            if reset.is_some_and(|through| was <= through) {
                tx.execute("UPDATE threads SET plugin_reset_through=?2 WHERE id=?1", params![id, copy]).map_err(text)?;
            }
            crate::chat_files::copy(&tx, &self.data_dir(), was, copy, &id)?;
        }
        tx.commit().map_err(text)?;
        self.get_thread(&id)
    }
}

/// The line that holds most of the words, cut around the first of them.
pub(crate) fn matching_line(content: &str, words: &[String]) -> String {
    let hits = |line: &str| {
        let line = line.to_lowercase();
        words.iter().filter(|w| line.contains(w.as_str())).count()
    };
    let mut best = ("", 0);
    for line in content.lines() {
        let count = hits(line);
        if count > best.1 {
            best = (line.trim(), count);
        }
    }
    let line = best.0;
    if line.chars().count() <= LINE_CHARS {
        return line.to_string();
    }
    let lower = line.to_lowercase();
    let first = words.iter().filter_map(|w| lower.find(w.as_str())).min().unwrap_or(0);
    let start = lower[..first].chars().count().saturating_sub(LINE_CHARS / 4);
    let cut: String = line.chars().skip(start).take(LINE_CHARS).collect();
    let more = start + LINE_CHARS < line.chars().count();
    format!("{}{}{}", if start > 0 { "…" } else { "" }, cut.trim(), if more { "…" } else { "" })
}

/// Make room for a new version of a question: remove it and everything after it. The caller
/// reviewed the chat up to `latest`. Returns the newest message that is left.
pub(crate) fn rewind(
    tx: &Transaction<'_>, dot: &str, thread: &str, question: i64, latest: Option<i64>,
) -> Result<i64, String> {
    if answering(tx, dot, thread)? {
        return Err(CHAT_BUSY.into());
    }
    let newest = |tx: &Transaction<'_>| {
        tx.query_row(
            "SELECT COALESCE(MAX(id),0) FROM messages WHERE dot_id=?1 AND COALESCE(thread_id,'')=?2",
            params![dot, thread],
            |r| r.get::<_, i64>(0),
        )
        .map_err(text)
    };
    let sender: Option<String> = tx
        .query_row(
            "SELECT sender FROM messages WHERE id=?3 AND dot_id=?1 AND COALESCE(thread_id,'')=?2",
            params![dot, thread, question],
            |r| r.get(0),
        )
        .optional()
        .map_err(text)?;
    if sender.as_deref() != Some("user") || latest != Some(newest(tx)?) {
        return Err(CHAT_CHANGED.into());
    }
    crate::chat_files::release(tx, dot, thread, question)?;
    remove_messages(tx, dot, thread, question)?;
    newest(tx)
}

fn remove_messages(tx: &Transaction<'_>, dot: &str, thread: &str, from: i64) -> Result<(), String> {
    for sql in [
        "DELETE FROM agent_suggestions WHERE message_id IN
           (SELECT id FROM messages WHERE dot_id=?1 AND COALESCE(thread_id,'')=?2 AND id>=?3)",
        "DELETE FROM messages WHERE dot_id=?1 AND COALESCE(thread_id,'')=?2 AND id>=?3",
    ] {
        tx.execute(sql, params![dot, thread, from]).map_err(text)?;
    }
    Ok(())
}

/// Remove the saved model sessions of one chat. Its next turn starts from the saved messages.
/// A session name is the chat's own name, then the agent version and the message it forked from.
pub(crate) fn forget_sessions(data_dir: &Path, dot: &str, thread: &str) {
    let id = crate::harness_chat::session_id_for_thread(dot, thread);
    let dir = data_dir.join("harness-sessions");
    // Drop Eva's pointer only. FreeHand owns the original session.
    let _ = std::fs::remove_file(dir.join(format!("freehand-{id}.json")));
    let Ok(files) = std::fs::read_dir(dir) else { return };
    for file in files.flatten() {
        let name = file.file_name();
        let version = name.to_str().and_then(|s| s.strip_prefix(&id)).and_then(|s| s.strip_suffix(".jsonl"));
        if version.is_some_and(is_session_version) {
            let _ = eva_harness::delete_session_file(&file.path());
        }
    }
}

/// The saved model sessions of one chat, the newest first.
pub(crate) fn session_files(data_dir: &Path, dot: &str, thread: &str) -> Vec<PathBuf> {
    let id = crate::harness_chat::session_id_for_thread(dot, thread);
    let mine = |name: &str| name.strip_prefix(&id).and_then(|rest| rest.strip_suffix(".jsonl")).is_some_and(is_session_version);
    let files = std::fs::read_dir(data_dir.join("harness-sessions")).into_iter().flatten().flatten();
    let mut files: Vec<_> = files.filter(|file| file.file_name().to_str().is_some_and(mine))
        .map(|file| (file.metadata().and_then(|about| about.modified()).ok(), file.path())).collect();
    files.sort();
    files.into_iter().rev().map(|(_, file)| file).collect()
}

fn is_session_version(rest: &str) -> bool {
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let (agent, after) = match rest.split_once("_after_") {
        Some((agent, after)) => (agent, Some(after)),
        None => (rest, None),
    };
    after.is_none_or(number) && (agent.is_empty() || agent.strip_prefix("_agent_").is_some_and(number))
}

#[derive(Clone)]
struct HistoryState {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
}

pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    Router::new()
        .route("/api/dots/{id}/threads/{thread_id}", delete(api_delete))
        .route("/api/dots/{id}/threads/{thread_id}/restore", post(api_restore))
        .route("/api/dots/{id}/threads/{thread_id}/branch", post(api_branch))
        .route("/api/dots/{id}/chat/search", get(api_search))
        .with_state(HistoryState { cfg, db })
}

fn no_such_chat() -> Response {
    let message = "There is no such chat. It may have been removed.";
    (StatusCode::NOT_FOUND, Json(json!({ "error": message, "code": "no_such_thread" }))).into_response()
}

async fn api_delete(
    State(st): State<HistoryState>, headers: HeaderMap, AxumPath((dot, thread)): AxumPath<(String, String)>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    match st.db.delete_thread(&dot, &thread) {
        Ok(true) => {}
        Ok(false) => return no_such_chat(),
        Err(e) => {
            let code = if e == STILL_ANSWERING { "chat_busy" } else { "internal" };
            return (StatusCode::CONFLICT, Json(json!({ "error": e, "code": code }))).into_response();
        }
    }
    st.db.append_audit(&actor, "thread_delete", &format!("dot={dot} thread={thread}"));
    let db = st.db.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(UNDO_SECONDS + 1)).await;
        let _ = tokio::task::spawn_blocking(move || db.purge_deleted_threads(UNDO_SECONDS)).await;
    });
    Json(json!({ "ok": true, "undo_seconds": UNDO_SECONDS })).into_response()
}

#[derive(Deserialize)]
struct Branch {
    message_id: i64,
}

async fn api_branch(
    State(st): State<HistoryState>, headers: HeaderMap, AxumPath((dot, thread)): AxumPath<(String, String)>,
    Json(branch): Json<Branch>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    let (db, from) = (st.db.clone(), (dot.clone(), thread.clone()));
    let made = tokio::task::spawn_blocking(move || db.branch_thread(&from.0, &from.1, branch.message_id)).await;
    match made {
        Ok(Ok(Some(new))) => {
            st.db.append_audit(&actor, "thread_branch", &format!("dot={dot} thread={thread} new={}", new.id));
            Json(json!({ "thread": new })).into_response()
        }
        Ok(Ok(None)) => no_such_chat(),
        _ => {
            let message = "Eva could not copy this chat. Try again.";
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": message, "code": "internal" }))).into_response()
        }
    }
}

async fn api_restore(
    State(st): State<HistoryState>, headers: HeaderMap, AxumPath((dot, thread)): AxumPath<(String, String)>,
) -> Response {
    let actor = match crate::check_cf_access(&st.cfg, &headers) {
        Ok(actor) => actor,
        Err(e) => return e.into_response(),
    };
    match st.db.restore_thread(&dot, &thread) {
        Ok(true) => {
            st.db.append_audit(&actor, "thread_restore", &format!("dot={dot} thread={thread}"));
            Json(json!({ "ok": true })).into_response()
        }
        Ok(false) => no_such_chat(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": e }))).into_response(),
    }
}

#[derive(Deserialize)]
struct Search {
    #[serde(default)]
    q: String,
}

async fn api_search(
    State(st): State<HistoryState>, headers: HeaderMap, AxumPath(dot): AxumPath<String>, Query(search): Query<Search>,
) -> Response {
    if let Err(e) = crate::check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    match tokio::task::spawn_blocking(move || st.db.search_messages(&dot, &search.q)).await {
        Ok(Ok(found)) => Json(json!({ "found": found })).into_response(),
        _ => {
            let error = json!({ "error": "Could not search your chats. Try again." });
            (StatusCode::INTERNAL_SERVER_ERROR, Json(error)).into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(EvaDb);
    impl Fixture {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("eva-chat-history-{}", uuid::Uuid::new_v4()));
            Self(EvaDb::open(dir.join("eva.db")).unwrap())
        }
        fn say(&self, thread: &str, sender: &str, text: &str) -> i64 {
            self.0.append_message_in_thread("eva", thread, sender, "", text).unwrap().id
        }
        fn texts(&self, thread: &str) -> Vec<String> {
            let rows = self.0.list_messages_for_thread("eva", thread, 50).unwrap();
            rows.into_iter().map(|m| m.content).collect()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.data_dir());
        }
    }

    #[test]
    fn a_chat_of_another_program_opens_as_a_chat_once() {
        use eva_harness::Message;
        let f = Fixture::new();
        let folder = f.0.data_dir().join("demo-repo");
        std::fs::create_dir_all(&folder).unwrap();
        let carried = eva_local::CarrySessionReport {
            checked_at: String::new(), id: "carry-1".into(), source_tool: "Claude Code".into(), source_id: "s1".into(),
            source_title: "Fix the build".into(), folder: folder.to_string_lossy().into_owned(), message_count: 4,
            continue_command: String::new(), file: Default::default(),
        };
        let said = [Message::system("From another program."), Message::user("Why does it fail?"),
            Message::assistant("A file is missing.", None, Vec::new())];
        let chat = f.0.bring_thread("eva", &carried, &said).unwrap();
        assert_eq!((chat.title.as_str(), chat.project_id.as_deref()), ("Fix the build", None));
        let rows = f.0.list_messages_for_thread("eva", &chat.id, 50).unwrap();
        let rows: Vec<_> = rows.iter().map(|m| (m.sender.as_str(), m.model_used.as_str(), m.content.as_str())).collect();
        assert_eq!(rows, [("user", "", "Why does it fail?"), ("assistant", "Claude Code", "A file is missing.")]);

        // Again, after going on in Eva and deleting it: the same chat with everything in it.
        f.say(&chat.id, "user", "Which file?");
        assert!(f.0.delete_thread("eva", &chat.id).unwrap());
        assert_eq!(f.0.bring_thread("eva", &carried, &said).unwrap().id, chat.id);
        assert_eq!(f.texts(&chat.id), ["Why does it fail?", "A file is missing.", "Which file?"]);
        let nameless = eva_local::CarrySessionReport { source_title: "Claude Code session".into(), ..carried };
        let other = f.0.bring_thread("scout", &nameless, &said).unwrap();
        assert_ne!(other.id, chat.id, "each agent has its own");
        assert_eq!(other.title, "Why does it fail?");
    }

    #[test]
    fn archived_and_deleted_chats_leave_the_list_and_come_back() {
        let f = Fixture::new();
        let chat = f.0.create_thread("eva", "Plans").unwrap();
        f.say(&chat.id, "user", "Keep this");
        let ids = |rows: Vec<ChatThread>| rows.into_iter().map(|t| t.id).collect::<Vec<_>>();

        let asking = crate::asking_off::Scope::chat("eva", &chat.id);
        f.0.stop_asking(&asking, "local-owner", Default::default()).unwrap();
        assert!(f.0.archive_thread("eva", &chat.id, true).unwrap());
        assert!(!f.0.ask_again(&asking), "a chat that is put away asks again");
        assert!(f.0.list_threads("eva", 10).unwrap().is_empty());
        assert_eq!(ids(f.0.archived_threads("eva", 10).unwrap()), [chat.id.clone()]);
        assert!(!f.0.archive_thread("scout", &chat.id, false).unwrap(), "another agent's chat");
        assert!(f.0.archive_thread("eva", &chat.id, false).unwrap());
        assert_eq!(ids(f.0.list_threads("eva", 10).unwrap()), [chat.id.clone()]);

        f.0.stop_asking(&asking, "local-owner", Default::default()).unwrap();
        assert!(f.0.delete_thread("eva", &chat.id).unwrap());
        assert!(!f.0.ask_again(&asking), "a chat that comes back asks again");
        assert!(f.0.get_thread(&chat.id).unwrap().is_none());
        assert!(f.0.search_messages("eva", "keep").unwrap().is_empty());
        assert_eq!(f.0.purge_deleted_threads(UNDO_SECONDS).unwrap(), 0, "Undo is still possible");
        assert!(f.0.restore_thread("eva", &chat.id).unwrap());
        assert_eq!(f.texts(&chat.id), ["Keep this"]);
    }

    #[test]
    fn a_deleted_chat_is_removed_with_its_sessions_and_nothing_else() {
        let f = Fixture::new();
        let (gone, kept) = (f.0.create_thread("eva", "Gone").unwrap(), f.0.create_thread("eva", "Kept").unwrap());
        f.say(&gone.id, "user", "Forget me");
        f.say(&kept.id, "user", "Stay");
        crate::activity::init_schema(&f.0).unwrap();
        let conn = f.0.open_conn().unwrap();
        for chat in [&gone.id, &kept.id] {
            conn.execute("INSERT INTO turn_events(turn_id,dot_id,thread_id,seq,ts_ms,kind,label)
                VALUES ('t','eva',?1,1,1,'tool_done','Read a file')", [chat]).unwrap();
            conn.execute("INSERT INTO learning_runs(dot_id,thread_id,through_message,model,drafts,created)
                VALUES ('eva',?1,1,'demo',0,1)", [chat]).unwrap();
        }
        let dir = f.0.data_dir().join("harness-sessions");
        std::fs::create_dir_all(&dir).unwrap();
        let id = crate::harness_chat::session_id_for_thread("eva", &gone.id);
        let other = crate::harness_chat::session_id_for_thread("eva", &kept.id);
        let mine = ["", "_agent_3", "_after_12", "_agent_3_after_12"].map(|v| format!("{id}{v}.jsonl"));
        let theirs = [format!("{other}.jsonl"), format!("{id}_agent_x.jsonl"), format!("{id}0.jsonl")];
        for name in mine.iter().chain(&theirs) {
            std::fs::write(dir.join(name), "{}").unwrap();
            std::fs::create_dir(dir.join(name).with_extension("outputs")).unwrap();
        }
        f.0.delete_thread("eva", &gone.id).unwrap();
        assert_eq!(f.0.purge_deleted_threads(0).unwrap(), 1);
        assert!(f.texts(&gone.id).is_empty() && !f.0.restore_thread("eva", &gone.id).unwrap());
        assert_eq!(f.texts(&kept.id), ["Stay"]);
        for table in ["turn_events", "learning_runs"] {
            let left: String = conn.query_row(&format!("SELECT group_concat(thread_id) FROM {table}"), [], |r| r.get(0)).unwrap();
            assert_eq!(left, kept.id, "{table}");
        }
        let outputs = |n: &String| dir.join(n).with_extension("outputs");
        assert!(mine.iter().all(|n| !dir.join(n).exists() && !outputs(n).exists()));
        assert!(theirs.iter().all(|n| dir.join(n).exists() && outputs(n).exists()));
    }

    #[test]
    fn a_chat_that_is_being_answered_is_not_deleted() {
        let f = Fixture::new();
        let chat = f.0.create_thread("eva", "Busy").unwrap();
        let _turn = f.0.for_turn("eva", &chat.id, "t1", "Think", None).unwrap();
        assert_eq!(f.0.delete_thread("eva", &chat.id).unwrap_err(), STILL_ANSWERING);
        assert_eq!(f.0.list_threads("eva", 10).unwrap().len(), 1);
    }

    #[test]
    fn search_returns_the_newest_match_of_each_chat_with_its_line() {
        let f = Fixture::new();
        let chat = f.0.create_thread("eva", "Garden").unwrap();
        let other = f.0.create_thread("eva", "Kitchen").unwrap();
        f.say(&chat.id, "user", "Plant ÄPPLE trees");
        let newest = f.say(&chat.id, "assistant", "First line\nTwo äpple trees need 100% sun\nLast line");
        f.say(&other.id, "user", "Apple pie, 100 grams");
        let found = f.0.search_messages("eva", "  äpple TREES ").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].message_id, found[0].title.as_str()), (newest, "Garden"));
        assert_eq!(found[0].line, "Two äpple trees need 100% sun");
        assert_eq!(f.0.search_messages("eva", "100%").unwrap().len(), 1, "no wildcards");
        assert!(f.0.search_messages("eva", " ").unwrap().is_empty());
        let long = format!("{} needle {}", "before ".repeat(60), "after ".repeat(60));
        let line = matching_line(&long, &["needle".into()]);
        assert!(line.contains("needle") && line.starts_with('…') && line.ends_with('…') && line.chars().count() <= 162);
    }

    #[test]
    fn a_branch_has_everything_up_to_one_message_and_its_own_files() {
        let f = Fixture::new();
        let chat = f.0.create_thread("eva", "Garden").unwrap();
        let file = f.0.save_chat_file("eva", &chat.id, "soil.txt", b"Clay").unwrap();
        let first = f.say(&chat.id, "user", "One");
        let conn = f.0.open_conn().unwrap();
        conn.execute("UPDATE chat_files SET message_id=?1", [first]).unwrap();
        conn.execute("UPDATE messages SET route_engine='codex', route_plugins='[]' WHERE id=?1", [first]).unwrap();
        f.0.add_chat_session_allow("eva", &chat.id, "write", "Write").unwrap();
        let answer = f.say(&chat.id, "assistant", "First");
        f.say(&chat.id, "user", "Two");
        let new = f.0.branch_thread("eva", &chat.id, answer).unwrap().unwrap();
        assert_eq!((new.title.as_str(), f.texts(&new.id)), ("Branch of Garden", vec!["One".to_string(), "First".into()]));
        assert_eq!(f.texts(&chat.id).len(), 3);
        let copied = f.0.list_messages_for_thread("eva", &new.id, 10).unwrap();
        assert_eq!(copied[0].route_plugins, Some(vec![]), "the tool limit stays");
        assert!(!f.0.has_chat_session_allow("eva", &new.id, "write"), "a permission does not");
        assert_ne!(copied[0].files[0].id, file.id);
        // Deleting the first chat leaves the files of the new one.
        f.0.delete_thread("eva", &chat.id).unwrap();
        f.0.purge_deleted_threads(0).unwrap();
        assert!(f.0.text_with_files("Read", &copied[0].files).contains("Clay"));
        assert!(f.0.branch_thread("eva", &new.id, answer).unwrap().is_none(), "a message of another chat");
        assert!(f.0.branch_thread("scout", &new.id, copied[0].id).unwrap().is_none());
    }

    #[test]
    fn a_new_version_replaces_the_question_and_what_followed() {
        let f = Fixture::new();
        let chat = f.0.create_thread("eva", "Edit").unwrap();
        f.say(&chat.id, "user", "One");
        f.say(&chat.id, "assistant", "First");
        let question = f.say(&chat.id, "user", "Tow");
        let latest = f.say(&chat.id, "assistant", "Second");
        let claim = |from: i64, latest: i64| {
            let mut db = f.0.clone();
            db.replace_from = Some(from);
            db.for_turn("eva", &chat.id, "t2", "Two", Some(latest))
        };
        assert_eq!(claim(question, latest - 1).err().unwrap(), CHAT_CHANGED);
        assert_eq!(claim(latest, latest).err().unwrap(), CHAT_CHANGED, "an answer is not a question");
        assert_eq!(f.texts(&chat.id).len(), 4);
        claim(question, latest).unwrap();
        assert_eq!(f.texts(&chat.id), ["One", "First", "Two"]);
        assert_eq!(claim(question, latest).err().unwrap(), CHAT_BUSY);
    }
}

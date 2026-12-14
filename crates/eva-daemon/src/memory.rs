//! 3-Tier OS-Style Compact Agentic Memory Engine (v0.3):
//!
//! - Tier 1 (Working Memory): Active task + last 6 messages + `<memory>` YAML state block capped at <= 500 tokens (~2000 chars).
//! - Tier 2 (Delta Core State): Key-value `core_state` table overwritten via `patch_memory(key, value)` (no stale duplicates).
//! - Tier 3 (Episodic Archive + FTS5 Recall): Telegraphic compressed checkpoints & distilled history searchable via `search_archive(query)`.

use std::fs;
use std::path::Path;

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::config::{lanes_from_models, ModelsConfig};
use crate::db::EvaDb;
use crate::router::{chat_with_lanes, no_progress, Lane, ModelPurpose, DEFAULT_MAX_OUTPUT_TOKENS};

pub const MAX_CORE_YAML_CHARS: usize = 2000; // ~500 tokens strict cap

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CoreStateEntry {
    pub key: String,
    pub value: String,
    pub category: String, // constraint | preference | project | status | style
    pub updated_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ArchiveEntry {
    pub id: i64,
    pub source: String,
    pub topic: String,
    pub summary: String,
    pub created_at: String,
}

fn now_iso() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Claim first setup and seed it in a single transaction. An empty table may mean the
/// owner cleared their memory. Older databases also have these tables, even without a boot log.
pub fn initialize_memory(conn: &mut Connection, seeds: Option<&Path>) -> Result<(usize, usize), String> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
    let existing: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name IN ('core_state','memory_archive','memory_meta'))",
        [],
        |row| row.get(0),
    ).map_err(|e| e.to_string())?;
    init_memory_schema(&tx)?;
    let mut counts = (0, 0);
    if !existing {
        seed_default_core_state(&tx)?;
        if let Some(dir) = seeds {
            counts = import_files(&tx, dir)?;
        }
    }
    tx.commit().map_err(|e| e.to_string())?;
    Ok(counts)
}

fn init_memory_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS core_state (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            category TEXT NOT NULL DEFAULT 'fact',
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS memory_archive (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            source TEXT NOT NULL,
            topic TEXT NOT NULL,
            summary TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE IF NOT EXISTS memory_archive_fts USING fts5(
            topic, summary, content='memory_archive', content_rowid='id'
        );
        CREATE TRIGGER IF NOT EXISTS memory_archive_ai AFTER INSERT ON memory_archive BEGIN
            INSERT INTO memory_archive_fts(rowid, topic, summary) VALUES (new.id, new.topic, new.summary);
        END;
        CREATE TRIGGER IF NOT EXISTS memory_archive_ad AFTER DELETE ON memory_archive BEGIN
            INSERT INTO memory_archive_fts(memory_archive_fts, rowid, topic, summary) VALUES('delete', old.id, old.topic, old.summary);
        END;
        CREATE TABLE IF NOT EXISTS memory_meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );",
    )
    .map_err(|e| format!("Memory schema init failed: {e}"))
}

fn seed_default_core_state(conn: &Connection) -> Result<(), String> {
    let now = now_iso();
    let defaults = [
        ("style.response", "Clear, concise answers in plain language; verify checks before reporting work as done.", "style"),
        ("security.external_writes", "Never send email, chat messages, or production changes without explicit approval.", "constraint"),
        ("security.secrets", "Never log, echo, or commit passwords, tokens, or internal IPs to public repos", "constraint"),
        ("routing.priority", "Use the configured primary model first and fall back automatically when unavailable.", "preference"),
        ("swe.workflow", "Run coding tasks in isolated git worktrees and verify checks before reporting done.", "preference"),
    ];
    for (k, v, cat) in defaults {
        conn.execute(
            "INSERT OR IGNORE INTO core_state (key, value, category, updated_at) VALUES (?1,?2,?3,?4)",
            params![k, v, cat, now],
        ).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_core(conn: &Connection, key: &str, value: &str, category: &str) -> Result<(), String> {
    let k = key.trim();
    let v = value.trim();
    if k.is_empty() || v.is_empty() {
        return Err("Empty memory key or value".into());
    }
    conn.execute(
        "INSERT OR REPLACE INTO core_state (key, value, category, updated_at) VALUES (?1,?2,?3,?4)",
        params![k, v.chars().take(240).collect::<String>(), category, now_iso()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn write_archive(conn: &Connection, source: &str, topic: &str, summary: &str) -> Result<i64, String> {
    let t = topic.trim();
    let s = summary.trim();
    if t.is_empty() || s.is_empty() {
        return Err("Empty archive topic or summary".into());
    }
    // Match the existing single-entry replacement policy. Keep any older rows.
    conn.execute(
        "DELETE FROM memory_archive WHERE id = (SELECT id FROM memory_archive WHERE source = ?1 AND topic = ?2 LIMIT 1)",
        params![source, t],
    ).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO memory_archive (source, topic, summary, created_at) VALUES (?1,?2,?3,?4)",
        params![source, t.chars().take(120).collect::<String>(), s.chars().take(900).collect::<String>(), now_iso()],
    )
    .map_err(|e| e.to_string())?;
    Ok(conn.last_insert_rowid())
}

fn import_files(conn: &Connection, data_dir: &Path) -> Result<(usize, usize), String> {
    let mut state_cnt = 0;
    let mut arch_cnt = 0;
    // Keep the existing file formats and skip absent or invalid optional inputs.
    if let Some(items) = fs::read(data_dir.join("core_state_seed.json")).ok()
        .and_then(|b| serde_json::from_slice::<Vec<CoreStateEntry>>(&b).ok())
    {
        for it in items {
            if !it.key.trim().is_empty() && !it.value.trim().is_empty() {
                write_core(conn, &it.key, &it.value, &it.category)?;
                state_cnt += 1;
            }
        }
    }
    if let Some(items) = fs::read(data_dir.join("archive_seed.json")).ok()
        .and_then(|b| serde_json::from_slice::<Vec<serde_json::Value>>(&b).ok())
    {
        for it in items {
            let src = it["source"].as_str().unwrap_or("distiller");
            let topic = it["topic"].as_str().unwrap_or("");
            let summary = it["summary"].as_str().unwrap_or("");
            if !topic.trim().is_empty() && !summary.trim().is_empty() {
                write_archive(conn, src, topic, summary)?;
                arch_cnt += 1;
            }
        }
    }
    Ok((state_cnt, arch_cnt))
}

impl EvaDb {
    pub fn patch_core_state(&self, key: &str, value: &str, category: &str) -> Result<(), String> {
        write_core(&self.open_conn()?, key, value, category)
    }

    pub fn append_archive(&self, source: &str, topic: &str, summary: &str) -> Result<i64, String> {
        let mut conn = self.open_conn()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let id = write_archive(&tx, source, topic, summary)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(id)
    }

    /// An owner explicitly requested that the files be applied again.
    pub fn import_distilled_seeds(&self) -> Result<(usize, usize), String> {
        let mut conn = self.open_conn()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| e.to_string())?;
        let counts = import_files(&tx, &self.data_dir())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(counts)
    }

    #[allow(dead_code)]
    pub fn delete_core_state(&self, key: &str) -> Result<(), String> {
        let conn = self.open_conn()?;
        conn.execute("DELETE FROM core_state WHERE key = ?1", params![key])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn list_core_state(&self) -> Result<Vec<CoreStateEntry>, String> {
        let conn = self.open_conn()?;
        let mut stmt = conn
            .prepare("SELECT key, value, category, updated_at FROM core_state ORDER BY category ASC, key ASC")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(CoreStateEntry {
                    key: r.get(0)?,
                    value: r.get(1)?,
                    category: r.get(2)?,
                    updated_at: r.get(3)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    /// Render compact `<memory>` YAML capped strictly at ~500 tokens (2000 chars).
    pub fn render_core_memory_yaml(&self) -> String {
        let entries = self.list_core_state().unwrap_or_default();
        let mut out = String::from("<memory>\n");
        for e in entries {
            let line = format!("{}: {}\n", e.key, e.value.replace('\n', " "));
            if out.len() + line.len() + 12 > MAX_CORE_YAML_CHARS {
                break;
            }
            out.push_str(&line);
        }
        out.push_str("</memory>");
        out
    }

    pub fn search_archive(&self, query: &str, limit: usize) -> Result<Vec<ArchiveEntry>, String> {
        let conn = self.open_conn()?;
        let tokens: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
            .filter(|w| w.len() >= 2)
            .take(6)
            .map(|w| format!("\"{}\"", w.replace('"', "")))
            .collect();
        if tokens.is_empty() {
            return self.list_recent_archive(limit);
        }
        let fts_q = tokens.join(" OR ");
        let mut stmt = conn
            .prepare(
                "SELECT m.id, m.source, m.topic, m.summary, m.created_at
                 FROM memory_archive_fts f
                 JOIN memory_archive m ON m.id = f.rowid
                 WHERE memory_archive_fts MATCH ?1
                 ORDER BY rank
                 LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![fts_q, limit as i64], |r| {
                Ok(ArchiveEntry {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    topic: r.get(2)?,
                    summary: r.get(3)?,
                    created_at: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn list_recent_archive(&self, limit: usize) -> Result<Vec<ArchiveEntry>, String> {
        let conn = self.open_conn()?;
        let mut stmt = conn
            .prepare("SELECT id, source, topic, summary, created_at FROM memory_archive ORDER BY id DESC LIMIT ?1")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(ArchiveEntry {
                    id: r.get(0)?,
                    source: r.get(1)?,
                    topic: r.get(2)?,
                    summary: r.get(3)?,
                    created_at: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn count_messages_for_dot(&self, dot_id: &str) -> i64 {
        self.open_conn()
            .ok()
            .and_then(|c| c.query_row("SELECT COUNT(*) FROM messages WHERE dot_id = ?1", params![dot_id], |r| r.get(0)).ok())
            .unwrap_or(0)
    }
}

/// Post-turn telegraphic compactor: compresses recent turns into 3-5 dense bullets in `memory_archive`
/// with write-time gatekeeping ("will this change future behavior?").
#[allow(dead_code)]
pub fn compact_dot_history(models: &ModelsConfig, db: &EvaDb, dot_id: &str) -> Result<String, String> {
    compact_dot_history_lanes(&lanes_from_models(models), db, dot_id)
}

/// Same as [`compact_dot_history`], routing over an ordered list of [`Lane`]s.
pub fn compact_dot_history_lanes(lanes: &[Lane], db: &EvaDb, dot_id: &str) -> Result<String, String> {
    let msgs = db.list_messages(dot_id, 12)?;
    if msgs.len() < 4 {
        return Ok("Not enough messages to compact.".into());
    }
    let transcript = msgs
        .iter()
        .map(|m| format!("{}: {}", m.sender, m.content.chars().take(320).collect::<String>()))
        .collect::<Vec<_>>()
        .join("\n");
    let sys = "You are a strict telegraphic memory compactor. Compress the conversation into 3-5 ultra-short telegraphic bullet points (strip articles, filler, and resolved errors). Only keep facts/decisions that change future sessions. If nothing durable happened, output ONLY: NONE";
    let reply = chat_with_lanes(lanes, "Compactor", ModelPurpose::Compaction, sys, &[], &transcript, &no_progress, DEFAULT_MAX_OUTPUT_TOKENS);
    let clean = reply.content.trim();
    if clean.eq_ignore_ascii_case("NONE") || clean.is_empty() {
        return Ok("Gatekeeper discarded ephemeral chat (no durable facts).".into());
    }
    let topic = format!("chat:{}:{}", dot_id, Utc::now().format("%Y-%m-%d-%H%M"));
    db.append_archive("compactor", &topic, clean)?;
    db.append_audit("memory-compactor", "compact_dot", &format!("dot={dot_id} topic={topic}"));
    Ok(clean.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn core_state_yaml_caps_tokens_and_fts_archive_recalls() {
        let p = std::env::temp_dir().join(format!("eva-mem-test-{}.db", Uuid::new_v4().simple()));
        let db = EvaDb::open(p.clone()).unwrap();
        db.patch_core_state("project.eva", "Rust 24/7 digital teammate on port 4310", "project").unwrap();
        // Overwrite delta update
        db.patch_core_state("project.eva", "Rust 24/7 digital teammate v0.3 live on eva.example.com", "project").unwrap();
        let yaml = db.render_core_memory_yaml();
        assert!(yaml.contains("v0.3 live"));
        assert!(!yaml.contains("port 4310"));
        assert!(yaml.len() <= MAX_CORE_YAML_CHARS);

        db.append_archive("omp-history", "partner-portal-ux", "Shipped DEV partner console v2, focus-locked trial shell, Step 2 Assently always shown").unwrap();
        let hits = db.search_archive("Assently focus-locked", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].topic, "partner-portal-ux");
        let _ = fs::remove_file(&p);
    }

    struct Store(std::path::PathBuf);

    impl Store {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("eva-seeds-{}", Uuid::new_v4().simple()));
            fs::create_dir(&path).unwrap();
            let store = Self(path);
            store.files("original");
            store
        }

        fn files(&self, value: &str) {
            let core = serde_json::json!([{"key":"project.demo","category":"project","value":value,"updated_at":"initial"}]);
            let archive = serde_json::json!([{"topic":"notes","summary":value}]);
            fs::write(self.0.join("core_state_seed.json"), core.to_string()).unwrap();
            fs::write(self.0.join("archive_seed.json"), archive.to_string()).unwrap();
        }

        fn boot(&self) -> (EvaDb, (usize, usize)) {
            EvaDb::open_daemon(&self.0).unwrap()
        }
    }

    impl Drop for Store {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn memory_restart_keeps_edits_and_archive_ids() {
        let home = Store::new();
        let (db, counts) = home.boot();
        assert_eq!(counts, (1, 1));
        db.patch_core_state("project.demo", "edited", "project").unwrap();
        let id = db.append_archive("distiller", "notes", "revised").unwrap();
        home.files("replacement");
        let (db, counts) = home.boot();
        assert_eq!(counts, (0, 0));
        assert!(db.render_core_memory_yaml().contains("edited"));
        assert_eq!(db.search_archive("revised", 3).unwrap()[0].id, id);
        assert!(db.search_archive("replacement", 3).unwrap().is_empty());
        assert_eq!(db.import_distilled_seeds().unwrap(), (1, 1));
        assert!(db.render_core_memory_yaml().contains("replacement"));
        assert_eq!(db.search_archive("replacement", 3).unwrap().len(), 1);
    }

    #[test]
    fn memory_restart_respects_an_empty_store_on_upgrade() {
        let home = Store::new();
        let db = EvaDb::open(home.0.join("eva.db")).unwrap();
        db.open_conn().unwrap().execute_batch(
            "DELETE FROM core_state; DELETE FROM memory_archive; DELETE FROM memory_meta;"
        ).unwrap();
        let (db, counts) = home.boot();
        assert_eq!(counts, (0, 0));
        assert!(db.list_core_state().unwrap().is_empty());
        assert!(db.search_archive("original", 3).unwrap().is_empty());
    }

    #[test]
    fn memory_restart_keeps_removed_entries_removed() {
        let home = Store::new();
        let (db, _) = home.boot();
        db.delete_core_state("project.demo").unwrap();
        db.open_conn().unwrap().execute("DELETE FROM memory_archive", []).unwrap();
        let (db, counts) = home.boot();
        assert_eq!(counts, (0, 0));
        assert!(!db.render_core_memory_yaml().contains("project.demo"));
        assert!(db.search_archive("original", 3).unwrap().is_empty());
    }

    #[test]
    fn memory_restart_keeps_an_old_store_without_a_boot_log() {
        let home = Store::new();
        let db_path = home.0.join("eva.db");
        let prior = Connection::open(db_path).unwrap();
        prior.execute_batch(
            "CREATE TABLE core_state(key TEXT PRIMARY KEY, value TEXT NOT NULL, category TEXT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO core_state VALUES('project.demo','owner edit','project','original time');"
        ).unwrap();
        drop(prior);
        let (db, counts) = home.boot();
        assert_eq!(counts, (0, 0));
        let state = db.list_core_state().unwrap();
        assert_eq!(state.len(), 1);
        assert_eq!(state[0].value, "owner edit");
        assert_eq!(state[0].updated_at, "original time");
        assert!(db.search_archive("original", 3).unwrap().is_empty());
    }

    #[test]
    fn memory_restart_never_retries_malformed_files_without_an_explicit_import() {
        let home = Store::new();
        fs::remove_file(home.0.join("archive_seed.json")).unwrap();
        fs::write(home.0.join("core_state_seed.json"), b"[broken").unwrap();
        let (db, counts) = home.boot();
        assert_eq!(counts, (0, 0));
        assert!(!db.list_core_state().unwrap().is_empty());
        home.files("later");
        let (db, counts) = home.boot();
        assert_eq!(counts, (0, 0));
        assert_eq!(db.import_distilled_seeds().unwrap(), (1, 1));
    }

    #[test]
    fn memory_import_rolls_back_both_lists_on_write_failure() {
        let home = Store::new();
        let (db, _) = home.boot();
        let id = db.search_archive("original", 3).unwrap()[0].id;
        db.open_conn().unwrap().execute_batch(
            "CREATE TRIGGER reject_test BEFORE INSERT ON memory_archive BEGIN SELECT RAISE(ABORT, 'fixture'); END;"
        ).unwrap();
        home.files("replacement");
        assert!(db.import_distilled_seeds().is_err());
        assert!(db.render_core_memory_yaml().contains("original"));
        assert_eq!(db.search_archive("original", 3).unwrap()[0].id, id);
        assert!(db.search_archive("replacement", 3).unwrap().is_empty());
    }

    #[test]
    fn memory_first_setup_is_claimed_by_a_single_connection() {
        let home = Store::new();
        let barrier = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4).map(|_| scope.spawn(|| {
                barrier.wait();
                let mut conn = Connection::open(home.0.join("eva.db")).unwrap();
                conn.busy_timeout(std::time::Duration::from_secs(10)).unwrap();
                initialize_memory(&mut conn, Some(&home.0)).unwrap()
            })).collect();
            let mut observed: Vec<_> = workers.into_iter().map(|worker| worker.join().unwrap()).collect();
            observed.sort();
            assert_eq!(observed, [(0, 0), (0, 0), (0, 0), (1, 1)]);
        });
        let (db, counts) = home.boot();
        assert_eq!(counts, (0, 0));
        assert_eq!(db.search_archive("original", 3).unwrap().len(), 1);
    }
}

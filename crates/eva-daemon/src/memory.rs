//! 3-Tier OS-Style Compact Agentic Memory Engine (v0.3):
//!
//! - Tier 1 (Working Memory): Active task + last 6 messages + `<memory>` YAML state block capped at <= 500 tokens (~2000 chars).
//! - Tier 2 (Delta Core State): Key-value `core_state` table overwritten via `patch_memory(key, value)` (no stale duplicates).
//! - Tier 3 (Episodic Archive + FTS5 Recall): Telegraphic compressed checkpoints & distilled history searchable via `search_archive(query)`.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{delete, get, post};
use axum::Router;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::config::{lanes_from_models, EvaConfig, ModelsConfig};
use crate::db::EvaDb;
use crate::router::{chat_with_lanes, no_progress, Lane, ModelPurpose, DEFAULT_MAX_OUTPUT_TOKENS};

pub const MAX_CORE_YAML_CHARS: usize = 2000; // ~500 tokens strict cap
pub const MAX_SCOPED_CONTEXT_CHARS: usize = 1200;
pub const MEMORY_PLUGIN_CONFIG_KEY: &str = "memory.plugin_config";

/// Opt-in configuration for Eva's global and folder-scoped memory plugin.
/// All opt-in flags default to `false` until explicitly enabled by the owner.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryPluginConfig {
    #[serde(default)]
    pub global_memory_enabled: bool,
    #[serde(default)]
    pub folder_memory_default: bool,
    #[serde(default)]
    pub auto_best_practices: bool,
    #[serde(default)]
    pub carry_harness_settings: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryScope {
    pub id: String,
    pub kind: String, // "global" | "folder"
    pub path: Option<String>,
    pub label: String,
    pub enabled: bool,
    pub auto_practices: bool,
    pub updated_at: String,
    #[serde(default)]
    pub entry_count: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScopedMemoryEntry {
    pub id: String,
    pub scope_id: String,
    pub kind: String, // "constraint" | "decision" | "procedure" | "lesson"
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub source: String,
    pub helpful_count: i64,
    pub unhelpful_count: i64,
    pub updated_at: String,
}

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
        );
        CREATE TABLE IF NOT EXISTS memory_scopes (
            id TEXT PRIMARY KEY,
            kind TEXT NOT NULL,
            path TEXT,
            label TEXT NOT NULL,
            enabled INTEGER NOT NULL DEFAULT 1,
            auto_practices INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS scoped_memories (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            id TEXT UNIQUE NOT NULL,
            scope_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            tags TEXT NOT NULL DEFAULT '',
            source TEXT NOT NULL DEFAULT 'user',
            helpful_count INTEGER NOT NULL DEFAULT 0,
            unhelpful_count INTEGER NOT NULL DEFAULT 0,
            updated_at TEXT NOT NULL
        );
        CREATE VIRTUAL TABLE IF NOT EXISTS scoped_memories_fts USING fts5(
            title, body, tags, content='scoped_memories', content_rowid='seq'
        );
        CREATE TRIGGER IF NOT EXISTS scoped_memories_ai AFTER INSERT ON scoped_memories BEGIN
            INSERT INTO scoped_memories_fts(rowid, title, body, tags) VALUES (new.seq, new.title, new.body, new.tags);
        END;
        CREATE TRIGGER IF NOT EXISTS scoped_memories_ad AFTER DELETE ON scoped_memories BEGIN
            INSERT INTO scoped_memories_fts(scoped_memories_fts, rowid, title, body, tags) VALUES('delete', old.seq, old.title, old.body, old.tags);
        END;
        CREATE TRIGGER IF NOT EXISTS scoped_memories_au AFTER UPDATE ON scoped_memories BEGIN
            INSERT INTO scoped_memories_fts(scoped_memories_fts, rowid, title, body, tags) VALUES('delete', old.seq, old.title, old.body, old.tags);
            INSERT INTO scoped_memories_fts(rowid, title, body, tags) VALUES (new.seq, new.title, new.body, new.tags);
        END;",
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

    pub fn get_memory_plugin_config(&self) -> MemoryPluginConfig {
        let Ok(conn) = self.open_conn() else {
            return MemoryPluginConfig::default();
        };
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![MEMORY_PLUGIN_CONFIG_KEY],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        raw.and_then(|s| serde_json::from_str::<MemoryPluginConfig>(&s).ok())
            .unwrap_or_default()
    }

    pub fn set_memory_plugin_config(&self, cfg: &MemoryPluginConfig) -> Result<MemoryPluginConfig, String> {
        let conn = self.open_conn()?;
        let val = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
        let now = now_iso();
        conn.execute(
            "INSERT INTO settings (key, value, updated_at, updated_by)
             VALUES (?1, ?2, ?3, 'owner')
             ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
            params![MEMORY_PLUGIN_CONFIG_KEY, val, now],
        )
        .map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO memory_scopes (id, kind, path, label, enabled, auto_practices, updated_at)
             VALUES ('global', 'global', NULL, 'Global workspace memory', ?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled, auto_practices=excluded.auto_practices, updated_at=excluded.updated_at",
            params![i64::from(cfg.global_memory_enabled), i64::from(cfg.auto_best_practices), now],
        )
        .map_err(|e| e.to_string())?;
        Ok(cfg.clone())
    }

    pub fn ensure_global_memory_scope(&self) -> Result<MemoryScope, String> {
        let conn = self.open_conn()?;
        let cfg = self.get_memory_plugin_config();
        let now = now_iso();
        conn.execute(
            "INSERT OR IGNORE INTO memory_scopes (id, kind, path, label, enabled, auto_practices, updated_at)
             VALUES ('global', 'global', NULL, 'Global workspace memory', ?1, ?2, ?3)",
            params![i64::from(cfg.global_memory_enabled), i64::from(cfg.auto_best_practices), now],
        )
        .map_err(|e| e.to_string())?;
        load_scope_by_id(&conn, "global")?.ok_or_else(|| "Failed to load global scope".to_string())
    }

    pub fn list_memory_scopes(&self) -> Result<Vec<MemoryScope>, String> {
        let _ = self.ensure_global_memory_scope()?;
        let conn = self.open_conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT s.id, s.kind, s.path, s.label, s.enabled, s.auto_practices, s.updated_at,
                        (SELECT COUNT(*) FROM scoped_memories m WHERE m.scope_id = s.id) AS entry_count
                 FROM memory_scopes s
                 ORDER BY CASE WHEN s.id = 'global' THEN 0 ELSE 1 END, s.label ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(MemoryScope {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    path: r.get(2)?,
                    label: r.get(3)?,
                    enabled: r.get::<_, i64>(4)? != 0,
                    auto_practices: r.get::<_, i64>(5)? != 0,
                    updated_at: r.get(6)?,
                    entry_count: r.get(7)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn bind_memory_scope(
        &self,
        path: Option<&str>,
        label: Option<&str>,
        enabled: bool,
        auto_practices: bool,
    ) -> Result<MemoryScope, String> {
        let conn = self.open_conn()?;
        let now = now_iso();
        let clean_path = path.map(str::trim).filter(|s| !s.is_empty());
        let (id, kind, norm_path, final_label) = match clean_path {
            None => (
                "global".to_string(),
                "global".to_string(),
                None,
                label
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Global workspace memory")
                    .to_string(),
            ),
            Some(raw) => {
                let norm = normalize_scope_path(Path::new(raw));
                let sid = scope_id_for_normalized(&norm);
                let fallback_label = Path::new(&norm)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Folder")
                    .to_string();
                let lbl = label
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or(fallback_label);
                (sid, "folder".to_string(), Some(norm), lbl)
            }
        };
        conn.execute(
            "INSERT INTO memory_scopes (id, kind, path, label, enabled, auto_practices, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET
                label = excluded.label,
                path = COALESCE(excluded.path, memory_scopes.path),
                enabled = excluded.enabled,
                auto_practices = excluded.auto_practices,
                updated_at = excluded.updated_at",
            params![id, kind, norm_path, final_label, i64::from(enabled), i64::from(auto_practices), now],
        )
        .map_err(|e| e.to_string())?;
        load_scope_by_id(&conn, &id)?.ok_or_else(|| "Failed to load bound memory scope".to_string())
    }

    pub fn record_scoped_memory(
        &self,
        scope_id: &str,
        kind: &str,
        title: &str,
        body: &str,
        tags: &[String],
        source: &str,
    ) -> Result<ScopedMemoryEntry, String> {
        let norm_kind = normalize_memory_kind(kind)?;
        let title_clean = title.trim();
        let body_clean = body.trim();
        if title_clean.is_empty() || body_clean.is_empty() {
            return Err("Memory title and body are required.".into());
        }
        let tags_vec: Vec<String> = tags
            .iter()
            .map(|t| t.trim())
            .filter(|t| !t.is_empty())
            .take(12)
            .map(str::to_string)
            .collect();
        let tags_str = tags_vec.join(", ");

        // Reject entries containing secrets before storing.
        let combined = format!("{title_clean}\n{body_clean}\n{tags_str}");
        let secret_hits = crate::evidence_gate::scan_deterministic_secrets(&combined);
        if !secret_hits.is_empty() {
            return Err("Refused to store memory: potential secret or credential detected.".into());
        }

        let scope = scope_id.trim();
        let target_scope = if scope.is_empty() { "global" } else { scope };
        if target_scope == "global" {
            let _ = self.ensure_global_memory_scope()?;
        }

        let conn = self.open_conn()?;
        if load_scope_by_id(&conn, target_scope)?.is_none() {
            return Err(format!("Memory scope '{target_scope}' does not exist."));
        }
        let id = format!("mem_{}", &Uuid::new_v4().simple().to_string()[..12]);
        let now = now_iso();
        let src_clean = if source.trim().is_empty() { "user" } else { source.trim() };
        conn.execute(
            "INSERT INTO scoped_memories (id, scope_id, kind, title, body, tags, source, helpful_count, unhelpful_count, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, 0, ?8)",
            params![
                id,
                target_scope,
                norm_kind,
                title_clean.chars().take(160).collect::<String>(),
                body_clean.chars().take(1800).collect::<String>(),
                tags_str.chars().take(240).collect::<String>(),
                src_clean,
                now,
            ],
        )
        .map_err(|e| e.to_string())?;
        load_scoped_entry_by_id(&conn, &id)?.ok_or_else(|| "Failed to read stored memory".to_string())
    }

    pub fn search_scoped_memories(
        &self,
        scope_id: Option<&str>,
        folder: Option<&str>,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ScopedMemoryEntry>, String> {
        let conn = self.open_conn()?;
        let cfg = self.get_memory_plugin_config();
        let mut target_scopes: Vec<String> = Vec::new();
        if let Some(sid) = scope_id.map(str::trim).filter(|s| !s.is_empty()) {
            target_scopes.push(sid.to_string());
        } else if let Some(raw_folder) = folder.map(str::trim).filter(|s| !s.is_empty()) {
            let norm = normalize_scope_path(Path::new(raw_folder));
            let fsid = scope_id_for_normalized(&norm);
            target_scopes.push(fsid);
            if cfg.global_memory_enabled {
                target_scopes.push("global".to_string());
            }
        } else {
            let mut stmt = conn
                .prepare("SELECT id FROM memory_scopes WHERE enabled = 1")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            for r in rows.flatten() {
                target_scopes.push(r);
            }
            if cfg.global_memory_enabled && !target_scopes.iter().any(|s| s == "global") {
                target_scopes.push("global".to_string());
            }
        }
        if target_scopes.is_empty() {
            return Ok(Vec::new());
        }

        let lim = limit.clamp(1, 50) as i64;
        let tokens: Vec<String> = query
            .unwrap_or("")
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
            .filter(|w| w.len() >= 2)
            .take(6)
            .map(|w| format!("\"{}\"", w.replace('"', "")))
            .collect();

        let placeholders = (0..target_scopes.len())
            .map(|i| format!("?{}", i + 1))
            .collect::<Vec<_>>()
            .join(", ");

        if tokens.is_empty() {
            let sql = format!(
                "SELECT id, scope_id, kind, title, body, tags, source, helpful_count, unhelpful_count, updated_at
                 FROM scoped_memories
                 WHERE scope_id IN ({placeholders})
                 ORDER BY (helpful_count - unhelpful_count) DESC, updated_at DESC
                 LIMIT ?{}",
                target_scopes.len() + 1
            );
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let mut bind_vals: Vec<rusqlite::types::Value> =
                target_scopes.into_iter().map(Into::into).collect();
            bind_vals.push(lim.into());
            let rows = stmt
                .query_map(rusqlite::params_from_iter(bind_vals), row_to_scoped_entry)
                .map_err(|e| e.to_string())?;
            return Ok(rows.flatten().collect());
        }

        let fts_q = tokens.join(" OR ");
        let sql = format!(
            "SELECT m.id, m.scope_id, m.kind, m.title, m.body, m.tags, m.source, m.helpful_count, m.unhelpful_count, m.updated_at
             FROM scoped_memories_fts f
             JOIN scoped_memories m ON m.seq = f.rowid
             WHERE scoped_memories_fts MATCH ?{} AND m.scope_id IN ({placeholders})
             ORDER BY rank, (m.helpful_count - m.unhelpful_count) DESC, m.updated_at DESC
             LIMIT ?{}",
            target_scopes.len() + 1,
            target_scopes.len() + 2
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let mut bind_vals: Vec<rusqlite::types::Value> =
            target_scopes.into_iter().map(Into::into).collect();
        bind_vals.push(fts_q.into());
        bind_vals.push(lim.into());
        let rows = stmt
            .query_map(rusqlite::params_from_iter(bind_vals), row_to_scoped_entry)
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn rate_scoped_memory(&self, id: &str, helpful: bool) -> Result<ScopedMemoryEntry, String> {
        let conn = self.open_conn()?;
        let col = if helpful { "helpful_count" } else { "unhelpful_count" };
        let sql = format!("UPDATE scoped_memories SET {col} = {col} + 1, updated_at = ?1 WHERE id = ?2");
        let changed = conn
            .execute(&sql, params![now_iso(), id.trim()])
            .map_err(|e| e.to_string())?;
        if changed == 0 {
            return Err(format!("Memory entry '{id}' was not found."));
        }
        load_scoped_entry_by_id(&conn, id.trim())?.ok_or_else(|| "Memory entry missing".into())
    }

    pub fn delete_scoped_memory(&self, id: &str) -> Result<bool, String> {
        let conn = self.open_conn()?;
        let changed = conn
            .execute("DELETE FROM scoped_memories WHERE id = ?1", params![id.trim()])
            .map_err(|e| e.to_string())?;
        Ok(changed > 0)
    }

    /// Returns a bounded `<eva_scoped_memory>` prompt block when scoped or global memory is opted in,
    /// or `None` when opted out (zero overhead by default).
    pub fn render_scoped_memory_context(&self, folder: Option<&Path>) -> Option<String> {
        let cfg = self.get_memory_plugin_config();
        let conn = self.open_conn().ok()?;

        let mut scope_ids: Vec<String> = Vec::new();
        if let Some(dir) = folder {
            let norm = normalize_scope_path(dir);
            let fsid = scope_id_for_normalized(&norm);
            if let Ok(Some(scope)) = load_scope_by_id(&conn, &fsid) {
                if scope.enabled {
                    scope_ids.push(fsid);
                }
            }
        }
        if cfg.global_memory_enabled {
            if let Ok(Some(g)) = load_scope_by_id(&conn, "global") {
                if g.enabled {
                    scope_ids.push("global".to_string());
                }
            } else {
                scope_ids.push("global".to_string());
            }
        }
        if scope_ids.is_empty() && !cfg.folder_memory_default {
            return None;
        }
        if scope_ids.is_empty() {
            return None;
        }

        let mut lines = Vec::new();
        for sid in &scope_ids {
            if let Ok(items) = self.search_scoped_memories(Some(sid), None, None, 8) {
                for item in items {
                    let clean_body = item.body.replace(['\r', '\n'], " ");
                    lines.push(format!("- [{}] {}: {}", item.kind, item.title, clean_body));
                }
            }
        }
        if lines.is_empty() {
            return None;
        }

        let mut out = String::from("<eva_scoped_memory>\n");
        for line in lines {
            if out.chars().count() + line.chars().count() + 26 > MAX_SCOPED_CONTEXT_CHARS {
                break;
            }
            out.push_str(&line);
            out.push('\n');
        }
        out.push_str("</eva_scoped_memory>");
        Some(out)
    }
}

fn normalize_memory_kind(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "constraint" => Ok("constraint"),
        "decision" => Ok("decision"),
        "procedure" => Ok("procedure"),
        "lesson" | "" => Ok("lesson"),
        other => Err(format!(
            "Unknown memory kind '{other}'; expected constraint, decision, procedure, or lesson."
        )),
    }
}

pub(crate) fn normalize_scope_path(path: &Path) -> String {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let s = canon.to_string_lossy().replace('\\', "/");
    let stripped = s.strip_prefix("//?/").unwrap_or(&s);
    stripped.trim_end_matches('/').to_string()
}

fn scope_id_for_normalized(norm: &str) -> String {
    let mut hasher = Sha256::new();
    #[cfg(windows)]
    hasher.update(norm.to_ascii_lowercase().as_bytes());
    #[cfg(not(windows))]
    hasher.update(norm.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("folder_{hex}")
}

fn load_scope_by_id(conn: &Connection, id: &str) -> Result<Option<MemoryScope>, String> {
    conn.query_row(
        "SELECT s.id, s.kind, s.path, s.label, s.enabled, s.auto_practices, s.updated_at,
                (SELECT COUNT(*) FROM scoped_memories m WHERE m.scope_id = s.id) AS entry_count
         FROM memory_scopes s WHERE s.id = ?1",
        params![id],
        |r| {
            Ok(MemoryScope {
                id: r.get(0)?,
                kind: r.get(1)?,
                path: r.get(2)?,
                label: r.get(3)?,
                enabled: r.get::<_, i64>(4)? != 0,
                auto_practices: r.get::<_, i64>(5)? != 0,
                updated_at: r.get(6)?,
                entry_count: r.get(7)?,
            })
        },
    )
    .optional()
    .map_err(|e| e.to_string())
}

fn row_to_scoped_entry(r: &rusqlite::Row<'_>) -> rusqlite::Result<ScopedMemoryEntry> {
    let tags_raw: String = r.get(5)?;
    let tags = tags_raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    Ok(ScopedMemoryEntry {
        id: r.get(0)?,
        scope_id: r.get(1)?,
        kind: r.get(2)?,
        title: r.get(3)?,
        body: r.get(4)?,
        tags,
        source: r.get(6)?,
        helpful_count: r.get(7)?,
        unhelpful_count: r.get(8)?,
        updated_at: r.get(9)?,
    })
}

fn load_scoped_entry_by_id(conn: &Connection, id: &str) -> Result<Option<ScopedMemoryEntry>, String> {
    conn.query_row(
        "SELECT id, scope_id, kind, title, body, tags, source, helpful_count, unhelpful_count, updated_at
         FROM scoped_memories WHERE id = ?1",
        params![id],
        row_to_scoped_entry,
    )
    .optional()
    .map_err(|e| e.to_string())
}

// ------------------------------------------------------------------------------------------------
// HTTP API for Opt-In Global & Folder-Scoped Memory (/api/local/memory/*)
// ------------------------------------------------------------------------------------------------

#[derive(Clone)]
struct MemoryApiState {
    cfg: Arc<EvaConfig>,
    db: EvaDb,
}

pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    let state = MemoryApiState { cfg, db };
    Router::new()
        .route("/api/local/memory/config", get(api_get_config).put(api_put_config))
        .route("/api/local/memory/scopes", get(api_list_scopes))
        .route("/api/local/memory/scopes/bind", post(api_bind_scope))
        .route("/api/local/memory/entries", get(api_list_entries).post(api_create_entry))
        .route("/api/local/memory/entries/{id}/rate", post(api_rate_entry))
        .route("/api/local/memory/entries/{id}", delete(api_delete_entry))
        .with_state(state)
}

fn mem_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into() }))).into_response()
}

async fn api_get_config(State(st): State<MemoryApiState>, headers: HeaderMap) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    Json(st.db.get_memory_plugin_config()).into_response()
}

async fn api_put_config(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    Json(cfg): Json<MemoryPluginConfig>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    match st.db.set_memory_plugin_config(&cfg) {
        Ok(saved) => Json(saved).into_response(),
        Err(e) => mem_err(StatusCode::BAD_REQUEST, e),
    }
}

async fn api_list_scopes(State(st): State<MemoryApiState>, headers: HeaderMap) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    match st.db.list_memory_scopes() {
        Ok(scopes) => Json(json!({
            "config": st.db.get_memory_plugin_config(),
            "scopes": scopes,
        }))
        .into_response(),
        Err(e) => mem_err(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(Deserialize)]
struct BindScopeRequest {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default = "default_true")]
    enabled: bool,
    #[serde(default)]
    auto_practices: bool,
}

fn default_true() -> bool {
    true
}

async fn api_bind_scope(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    Json(req): Json<BindScopeRequest>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    match st.db.bind_memory_scope(
        req.path.as_deref(),
        req.label.as_deref(),
        req.enabled,
        req.auto_practices,
    ) {
        Ok(scope) => Json(json!({ "ok": true, "scope": scope })).into_response(),
        Err(e) => mem_err(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Default, Deserialize)]
struct MemoryQuery {
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    folder: Option<String>,
    #[serde(default)]
    q: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

async fn api_list_entries(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    Query(q): Query<MemoryQuery>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    match st.db.search_scoped_memories(
        q.scope.as_deref(),
        q.folder.as_deref(),
        q.q.as_deref(),
        q.limit.unwrap_or(20),
    ) {
        Ok(entries) => Json(json!({ "entries": entries })).into_response(),
        Err(e) => mem_err(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct CreateEntryRequest {
    #[serde(default)]
    scope_id: Option<String>,
    #[serde(default)]
    folder: Option<String>,
    #[serde(default = "default_kind")]
    kind: String,
    title: String,
    body: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    source: Option<String>,
}

fn default_kind() -> String {
    "lesson".to_string()
}

async fn api_create_entry(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    Json(req): Json<CreateEntryRequest>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    let scope_id = if let Some(sid) = req.scope_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        sid.to_string()
    } else if let Some(folder) = req.folder.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        match st.db.bind_memory_scope(Some(folder), None, true, false) {
            Ok(s) => s.id,
            Err(e) => return mem_err(StatusCode::BAD_REQUEST, e),
        }
    } else {
        "global".to_string()
    };
    let src = req.source.as_deref().unwrap_or("user");
    match st
        .db
        .record_scoped_memory(&scope_id, &req.kind, &req.title, &req.body, &req.tags, src)
    {
        Ok(entry) => Json(json!({ "ok": true, "entry": entry })).into_response(),
        Err(e) => mem_err(StatusCode::BAD_REQUEST, e),
    }
}

#[derive(Deserialize)]
struct RateEntryRequest {
    helpful: bool,
}

async fn api_rate_entry(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(req): Json<RateEntryRequest>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    match st.db.rate_scoped_memory(&id, req.helpful) {
        Ok(entry) => Json(json!({ "ok": true, "entry": entry })).into_response(),
        Err(e) => mem_err(StatusCode::NOT_FOUND, e),
    }
}

async fn api_delete_entry(
    State(st): State<MemoryApiState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Response {
    if let Err(e) = crate::factories_api::owner(&st.cfg, &headers) {
        return e;
    }
    match st.db.delete_scoped_memory(&id) {
        Ok(true) => Json(json!({ "ok": true })).into_response(),
        Ok(false) => mem_err(StatusCode::NOT_FOUND, "Memory entry not found."),
        Err(e) => mem_err(StatusCode::BAD_REQUEST, e),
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

    #[tokio::test]
    async fn scoped_memory_opt_in_secret_guard_fts_and_http_roundtrip() {
        let dir = std::env::temp_dir().join(format!("eva-scoped-mem-{}", Uuid::new_v4().simple()));
        let folder = dir.join("demo-repo");
        fs::create_dir_all(&folder).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();

        // All opt-in flags default to false and render returns None.
        let def_cfg = db.get_memory_plugin_config();
        assert!(!def_cfg.global_memory_enabled);
        assert!(!def_cfg.folder_memory_default);
        assert!(!def_cfg.auto_best_practices);
        assert!(!def_cfg.carry_harness_settings);
        assert!(db.render_scoped_memory_context(Some(&folder)).is_none());

        // Bind a folder scope + verify secret rejection.
        let scope = db
            .bind_memory_scope(Some(&folder.display().to_string()), Some("Demo Repo"), true, true)
            .unwrap();
        assert_eq!(scope.kind, "folder");
        assert!(scope.enabled);

        let err_secret = db
            .record_scoped_memory(
                &scope.id,
                "constraint",
                "Bad key",
                "Never paste password=test-only-fixture in notes",
                &[],
                "user",
            )
            .unwrap_err();
        assert!(err_secret.to_lowercase().contains("secret"));

        // Store clean folder entry and opt into global memory with a global procedure.
        let entry = db
            .record_scoped_memory(
                &scope.id,
                "decision",
                "Single test thread",
                "Run cargo test with --test-threads=1 so temp fixtures do not collide.",
                &["rust".into(), "tests".into()],
                "user",
            )
            .unwrap();
        assert_eq!(entry.kind, "decision");
        db.set_memory_plugin_config(&MemoryPluginConfig {
            global_memory_enabled: true,
            folder_memory_default: true,
            auto_best_practices: true,
            carry_harness_settings: false,
        })
        .unwrap();
        db.record_scoped_memory(
            "global",
            "procedure",
            "Verify before ship",
            "Always run release gates locally after final edits.",
            &["release".into()],
            "user",
        )
        .unwrap();

        let hits = db
            .search_scoped_memories(None, Some(&folder.display().to_string()), Some("test-threads"), 5)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, entry.id);

        let rated = db.rate_scoped_memory(&entry.id, true).unwrap();
        assert_eq!(rated.helpful_count, 1);

        let block = db.render_scoped_memory_context(Some(&folder)).unwrap();
        assert!(block.contains("<eva_scoped_memory>"));
        assert!(block.contains("Single test thread"));
        assert!(block.contains("Verify before ship"));
        assert!(block.chars().count() <= MAX_SCOPED_CONTEXT_CHARS);

        // Exercise HTTP routes cleanly.
        let app = routes(Arc::new(EvaConfig::default()), db);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://{addr}");

        tokio::task::spawn_blocking(move || {
            let got_cfg: serde_json::Value = ureq::get(&format!("{base}/api/local/memory/config"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(got_cfg["global_memory_enabled"], true);

            let scopes: serde_json::Value = ureq::get(&format!("{base}/api/local/memory/scopes"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert!(scopes["scopes"].as_array().unwrap().len() >= 2);

            let created: serde_json::Value = ureq::post(&format!("{base}/api/local/memory/entries"))
                .send_json(json!({
                    "scope_id": "global",
                    "kind": "lesson",
                    "title": "Keep prompts bounded",
                    "body": "Cap injected memory blocks to stay compact."
                }))
                .unwrap()
                .into_json()
                .unwrap();
            let eid = created["entry"]["id"].as_str().unwrap().to_string();

            let del: serde_json::Value = ureq::delete(&format!("{base}/api/local/memory/entries/{eid}"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(del["ok"], true);
        })
        .await
        .unwrap();

        let _ = fs::remove_dir_all(&dir);
    }
}

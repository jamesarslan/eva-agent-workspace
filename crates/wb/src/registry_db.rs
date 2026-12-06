//! Pure Rust SQLite WAL global instance registry & interruptive checkpoint store (`~/.workbench-cli/instances.db`).

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::Utc;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::vault::home_dir;

pub const EVENT_SCHEMA_VERSION: u32 = 1;

/// Longest stored `bubble` (characters). Room for the four heartbeat fields plus a full
/// 110-character step intent (`live::format_bubble`).
pub const BUBBLE_MAX_CHARS: usize = 300;

pub fn now_utc_iso() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub row_id: i64,
    pub schema_version: u32,
    pub event_id: String,
    pub run_id: String,
    pub attempt: u32,
    pub stage: String,
    pub kind: String,
    pub occurred_at: String,
    pub sequence: i64,
    pub reason: String,
    pub visibility: String,
    pub artifact_refs: Vec<String>,
}

pub fn global_db_path() -> PathBuf {
    let dir = home_dir().join(".workbench-cli");
    let _ = fs::create_dir_all(&dir);
    dir.join("instances.db")
}

pub fn now_unix() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstanceRecord {
    pub instance_id: String,
    pub pid: i64,
    pub repo: String,
    pub task: String,
    pub harness: String,
    pub profile_id: String,
    pub autonomy: String,
    pub status: String,
    pub stage_id: String,
    pub stage_label: String,
    pub progress_pct: i64,
    pub prompt_tokens: i64,
    pub completion_tokens: i64,
    pub tok_per_s: f64,
    pub cost_usd: f64,
    pub local_saved_usd: f64,
    pub bubble: String,
    pub branch: String,
    pub diff_sha: String,
    pub started_at: f64,
    pub updated_at: f64,
    #[serde(default)]
    pub checkpoint_json: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventRecord {
    pub id: i64,
    pub instance_id: String,
    pub style: String,
    pub message: String,
    pub created_at: f64,
}

/// Which event kinds `list_envelopes_filtered` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum KindFilter {
    All,
    Only(Vec<String>),
    Except(Vec<String>),
}

pub struct RegistryDb {
    path: PathBuf,
}

impl RegistryDb {
    pub fn open_default() -> Result<Self, String> {
        Self::open(global_db_path())
    }

    pub fn open(path: PathBuf) -> Result<Self, String> {
        if let Some(p) = path.parent() {
            let _ = fs::create_dir_all(p);
        }
        let db = Self { path };
        db.init()?;
        Ok(db)
    }

    fn conn(&self) -> Result<Connection, String> {
        let conn = Connection::open(&self.path).map_err(|e| format!("SQLite open failed: {e}"))?;
        let _ = conn.busy_timeout(Duration::from_secs(5));
        let _ = conn.execute_batch("PRAGMA journal_mode=WAL;");
        Ok(conn)
    }

    fn init(&self) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS instances (
                instance_id TEXT PRIMARY KEY,
                pid INTEGER NOT NULL,
                repo TEXT NOT NULL,
                task TEXT NOT NULL,
                harness TEXT NOT NULL,
                profile_id TEXT NOT NULL,
                autonomy TEXT DEFAULT 'default',
                status TEXT NOT NULL,
                stage_id TEXT DEFAULT 'intake',
                stage_label TEXT DEFAULT 'INTAKE',
                progress_pct INTEGER DEFAULT 0,
                prompt_tokens INTEGER DEFAULT 0,
                completion_tokens INTEGER DEFAULT 0,
                tok_per_s REAL DEFAULT 0.0,
                cost_usd REAL DEFAULT 0.0,
                local_saved_usd REAL DEFAULT 0.0,
                bubble TEXT DEFAULT '',
                branch TEXT DEFAULT '',
                diff_sha TEXT DEFAULT '',
                started_at REAL NOT NULL,
                updated_at REAL NOT NULL,
                checkpoint_json TEXT DEFAULT ''
            );
            CREATE TABLE IF NOT EXISTS instance_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                instance_id TEXT NOT NULL,
                style TEXT DEFAULT 'cyan',
                message TEXT NOT NULL,
                created_at REAL NOT NULL
            );
            CREATE TABLE IF NOT EXISTS wb_events (
                row_id INTEGER PRIMARY KEY AUTOINCREMENT,
                schema_version INTEGER NOT NULL DEFAULT 1,
                event_id TEXT NOT NULL UNIQUE,
                run_id TEXT NOT NULL,
                attempt INTEGER NOT NULL DEFAULT 1,
                stage TEXT NOT NULL,
                kind TEXT NOT NULL,
                occurred_at TEXT NOT NULL,
                sequence INTEGER NOT NULL,
                reason TEXT NOT NULL,
                visibility TEXT NOT NULL DEFAULT 'operator',
                artifact_refs_json TEXT NOT NULL DEFAULT '[]'
            );
            CREATE INDEX IF NOT EXISTS idx_wb_events_run_seq ON wb_events (run_id, sequence);
            CREATE TABLE IF NOT EXISTS watcher_cursors (
                watcher_id TEXT PRIMARY KEY,
                last_row_id INTEGER NOT NULL DEFAULT 0,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS watcher_outbox (
                dedupe_key TEXT PRIMARY KEY,
                watcher_id TEXT NOT NULL,
                run_id TEXT NOT NULL,
                attempt INTEGER NOT NULL,
                kind TEXT NOT NULL,
                revision INTEGER NOT NULL DEFAULT 1,
                status TEXT NOT NULL DEFAULT 'pending',
                digest_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                delivered_at TEXT
            );
            CREATE TABLE IF NOT EXISTS swarm_board (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                swarm_id TEXT NOT NULL,
                worker_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                summary TEXT NOT NULL,
                detail_json TEXT NOT NULL DEFAULT '{}',
                occurred_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_swarm_board_id ON swarm_board (swarm_id, id);",
        )
        .map_err(|e| format!("SQLite init failed: {e}"))?;
        // Migration for existing Python-created DBs missing checkpoint_json column
        let _ = conn.execute("ALTER TABLE instances ADD COLUMN checkpoint_json TEXT DEFAULT ''", []);
        Ok(())
    }

    pub fn upsert(&self, rec: &InstanceRecord) -> Result<(), String> {
        if std::env::var("WB_DISABLE_GLOBAL_REGISTRY").as_deref() == Ok("1") {
            return Ok(());
        }
        let conn = self.conn()?;
        let existing_start: Option<f64> = conn
            .query_row(
                "SELECT started_at FROM instances WHERE instance_id = ?1",
                params![rec.instance_id],
                |r| r.get(0),
            )
            .ok();
        let st = existing_start.unwrap_or(rec.started_at);
        let now = now_unix();
        conn.execute(
            "INSERT INTO instances (
                instance_id, pid, repo, task, harness, profile_id, autonomy,
                status, stage_id, stage_label, progress_pct,
                prompt_tokens, completion_tokens, tok_per_s, cost_usd, local_saved_usd,
                bubble, branch, diff_sha, started_at, updated_at, checkpoint_json
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)
            ON CONFLICT(instance_id) DO UPDATE SET
                pid = excluded.pid,
                repo = excluded.repo,
                task = excluded.task,
                harness = excluded.harness,
                profile_id = excluded.profile_id,
                autonomy = excluded.autonomy,
                status = excluded.status,
                stage_id = excluded.stage_id,
                stage_label = excluded.stage_label,
                progress_pct = excluded.progress_pct,
                prompt_tokens = MAX(instances.prompt_tokens, excluded.prompt_tokens),
                completion_tokens = MAX(instances.completion_tokens, excluded.completion_tokens),
                tok_per_s = CASE WHEN excluded.tok_per_s > 0.0 THEN excluded.tok_per_s ELSE instances.tok_per_s END,
                cost_usd = MAX(instances.cost_usd, excluded.cost_usd),
                local_saved_usd = MAX(instances.local_saved_usd, excluded.local_saved_usd),
                bubble = excluded.bubble,
                branch = excluded.branch,
                diff_sha = excluded.diff_sha,
                started_at = instances.started_at,
                updated_at = excluded.updated_at,
                checkpoint_json = excluded.checkpoint_json",
            params![
                rec.instance_id,
                rec.pid,
                rec.repo,
                truncate_str(&rec.task, 4000),
                rec.harness,
                rec.profile_id,
                rec.autonomy,
                rec.status,
                rec.stage_id,
                rec.stage_label,
                rec.progress_pct,
                rec.prompt_tokens,
                rec.completion_tokens,
                rec.tok_per_s,
                rec.cost_usd,
                rec.local_saved_usd,
                truncate_str(&rec.bubble, BUBBLE_MAX_CHARS),
                rec.branch,
                rec.diff_sha,
                st,
                now,
                rec.checkpoint_json,
            ],
        )
        .map_err(|e| format!("Upsert failed: {e}"))?;
        Ok(())
    }

    pub fn append_event(&self, instance_id: &str, style: &str, message: &str) -> Result<(), String> {
        let (stage, kind, visibility) = infer_envelope_fields(message);
        self.append_event_with_envelope(instance_id, style, message, stage, kind, visibility)
    }

    pub fn append_event_with_envelope(
        &self,
        instance_id: &str,
        style: &str,
        message: &str,
        stage: &str,
        kind: &str,
        visibility: &str,
    ) -> Result<(), String> {
        if std::env::var("WB_DISABLE_GLOBAL_REGISTRY").as_deref() == Ok("1") {
            return Ok(());
        }
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO instance_events (instance_id, style, message, created_at) VALUES (?1,?2,?3,?4)",
            params![instance_id, style, truncate_str(message, 500), now_unix()],
        )
        .map_err(|e| format!("Event insert failed: {e}"))?;
        let _ = conn.execute(
            "DELETE FROM instance_events WHERE id NOT IN (SELECT id FROM instance_events ORDER BY id DESC LIMIT 300)",
            [],
        );
        let _ = self.insert_envelope_with_conn(&conn, instance_id, 1, stage, kind, message, visibility, &[]);
        Ok(())
    }

    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn append_envelope(
        &self,
        run_id: &str,
        attempt: u32,
        stage: &str,
        kind: &str,
        reason: &str,
        visibility: &str,
        artifact_refs: &[String],
    ) -> Result<EventEnvelope, String> {
        if std::env::var("WB_DISABLE_GLOBAL_REGISTRY").as_deref() == Ok("1") {
            return Ok(EventEnvelope {
                row_id: 0,
                schema_version: EVENT_SCHEMA_VERSION,
                event_id: Uuid::new_v4().to_string(),
                run_id: run_id.into(),
                attempt,
                stage: stage.into(),
                kind: kind.into(),
                occurred_at: now_utc_iso(),
                sequence: 0,
                reason: truncate_str(reason, 500),
                visibility: visibility.into(),
                artifact_refs: artifact_refs.to_vec(),
            });
        }
        let conn = self.conn()?;
        self.insert_envelope_with_conn(&conn, run_id, attempt, stage, kind, reason, visibility, artifact_refs)
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_envelope_with_conn(
        &self,
        conn: &Connection,
        run_id: &str,
        attempt: u32,
        stage: &str,
        kind: &str,
        reason: &str,
        visibility: &str,
        artifact_refs: &[String],
    ) -> Result<EventEnvelope, String> {
        let next_seq: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(sequence), 0) + 1 FROM wb_events WHERE run_id = ?1",
                params![run_id],
                |r| r.get(0),
            )
            .unwrap_or(1);
        let event_id = Uuid::new_v4().to_string();
        let occurred_at = now_utc_iso();
        let trimmed_reason = truncate_str(reason, 500);
        let refs_json = serde_json::to_string(artifact_refs).unwrap_or_else(|_| "[]".into());
        conn.execute(
            "INSERT INTO wb_events (
                schema_version, event_id, run_id, attempt, stage, kind,
                occurred_at, sequence, reason, visibility, artifact_refs_json
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                EVENT_SCHEMA_VERSION as i64,
                event_id,
                run_id,
                attempt as i64,
                stage,
                kind,
                occurred_at,
                next_seq,
                trimmed_reason,
                visibility,
                refs_json,
            ],
        )
        .map_err(|e| format!("Envelope insert failed: {e}"))?;
        let row_id = conn.last_insert_rowid();
        let _ = conn.execute(
            "DELETE FROM wb_events WHERE row_id NOT IN (SELECT row_id FROM wb_events ORDER BY row_id DESC LIMIT 10000)",
            [],
        );
        Ok(EventEnvelope {
            row_id,
            schema_version: EVENT_SCHEMA_VERSION,
            event_id,
            run_id: run_id.into(),
            attempt,
            stage: stage.into(),
            kind: kind.into(),
            occurred_at,
            sequence: next_seq,
            reason: trimmed_reason,
            visibility: visibility.into(),
            artifact_refs: artifact_refs.to_vec(),
        })
    }

    /// `list_envelopes_since` with a kind filter; `newest` returns the newest `limit` matches
    /// (in the same oldest-first order).
    pub fn list_envelopes_filtered(
        &self,
        after_row_id: i64,
        run_filter: Option<&str>,
        limit: usize,
        kinds: &KindFilter,
        newest: bool,
    ) -> Result<Vec<EventEnvelope>, String> {
        let conn = self.conn()?;
        let mut sql = String::from(
            "SELECT row_id, schema_version, event_id, run_id, attempt, stage, kind,
                    occurred_at, sequence, reason, visibility, artifact_refs_json
             FROM wb_events WHERE row_id > ?",
        );
        let mut args: Vec<rusqlite::types::Value> = vec![after_row_id.into()];
        if let Some(rf) = run_filter {
            sql.push_str(" AND (run_id = ? OR run_id LIKE ?)");
            args.push(rf.to_string().into());
            args.push(format!("%{rf}").into());
        }
        let (list, negate) = match kinds {
            KindFilter::All => (&[][..], false),
            KindFilter::Only(k) => (&k[..], false),
            KindFilter::Except(k) => (&k[..], true),
        };
        if !list.is_empty() || matches!(kinds, KindFilter::Only(_)) {
            let marks = vec!["?"; list.len()].join(",");
            sql.push_str(&format!(" AND kind {}IN ({marks})", if negate { "NOT " } else { "" }));
            args.extend(list.iter().map(|k| rusqlite::types::Value::from(k.clone())));
        }
        let order = match (run_filter.is_some(), newest) {
            (_, true) => "row_id DESC",
            (true, false) => "run_id ASC, sequence ASC, row_id ASC",
            (false, false) => "row_id ASC",
        };
        sql.push_str(&format!(" ORDER BY {order} LIMIT ?"));
        args.push((limit as i64).into());
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), row_to_envelope)
            .map_err(|e| e.to_string())?;
        let mut out: Vec<EventEnvelope> = rows.flatten().collect();
        if newest {
            if run_filter.is_some() {
                out.sort_by(|a, b| (&a.run_id, a.sequence, a.row_id).cmp(&(&b.run_id, b.sequence, b.row_id)));
            } else {
                out.sort_by_key(|e| e.row_id);
            }
        }
        Ok(out)
    }

    pub fn list_envelopes_since(&self, after_row_id: i64, run_filter: Option<&str>, limit: usize) -> Result<Vec<EventEnvelope>, String> {
        let conn = self.conn()?;
        if let Some(rf) = run_filter {
            let like = format!("%{rf}");
            let mut stmt = conn
                .prepare(
                    "SELECT row_id, schema_version, event_id, run_id, attempt, stage, kind,
                            occurred_at, sequence, reason, visibility, artifact_refs_json
                     FROM wb_events
                     WHERE row_id > ?1 AND (run_id = ?2 OR run_id LIKE ?3)
                     ORDER BY run_id ASC, sequence ASC, row_id ASC
                     LIMIT ?4",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![after_row_id, rf, like, limit as i64], row_to_envelope)
                .map_err(|e| e.to_string())?;
            Ok(rows.flatten().collect())
        } else {
            let mut stmt = conn
                .prepare(
                    "SELECT row_id, schema_version, event_id, run_id, attempt, stage, kind,
                            occurred_at, sequence, reason, visibility, artifact_refs_json
                     FROM wb_events
                     WHERE row_id > ?1
                     ORDER BY row_id ASC
                     LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![after_row_id, limit as i64], row_to_envelope)
                .map_err(|e| e.to_string())?;
            Ok(rows.flatten().collect())
        }
    }

    pub fn get_watcher_cursor(&self, watcher_id: &str) -> Result<i64, String> {
        let conn = self.conn()?;
        let row_id: i64 = conn
            .query_row(
                "SELECT last_row_id FROM watcher_cursors WHERE watcher_id = ?1",
                params![watcher_id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        Ok(row_id)
    }

    pub fn set_watcher_cursor(&self, watcher_id: &str, last_row_id: i64) -> Result<(), String> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO watcher_cursors (watcher_id, last_row_id, updated_at) VALUES (?1, ?2, ?3)",
            params![watcher_id, last_row_id, now_utc_iso()],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_outbox_if_new(
        &self,
        dedupe_key: &str,
        watcher_id: &str,
        run_id: &str,
        attempt: u32,
        kind: &str,
        revision: u32,
        digest_json: &str,
        mark_delivered: bool,
    ) -> Result<bool, String> {
        let conn = self.conn()?;
        let now = now_utc_iso();
        let status = if mark_delivered { "delivered" } else { "dry_run" };
        let delivered_at = if mark_delivered { Some(now.clone()) } else { None };
        let inserted = conn
            .execute(
                "INSERT OR IGNORE INTO watcher_outbox (
                    dedupe_key, watcher_id, run_id, attempt, kind, revision,
                    status, digest_json, created_at, delivered_at
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                params![
                    dedupe_key,
                    watcher_id,
                    run_id,
                    attempt as i64,
                    kind,
                    revision as i64,
                    status,
                    digest_json,
                    now,
                    delivered_at,
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(inserted > 0)
    }

    pub fn post_swarm_event(
        &self,
        swarm_id: &str,
        worker_id: &str,
        kind: &str,
        summary: &str,
        detail_json: &str,
    ) -> Result<i64, String> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT INTO swarm_board (swarm_id, worker_id, kind, summary, detail_json, occurred_at)
             VALUES (?1,?2,?3,?4,?5,?6)",
            params![
                swarm_id,
                worker_id,
                kind,
                truncate_str(summary, 500),
                detail_json,
                now_utc_iso(),
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    pub fn list_swarm_events(&self, swarm_id: &str) -> Result<Vec<crate::swarm::SwarmBoardEvent>, String> {
        let conn = self.conn()?;
        let like = format!("%{swarm_id}");
        let mut stmt = conn
            .prepare(
                "SELECT id, swarm_id, worker_id, kind, summary, detail_json, occurred_at
                 FROM swarm_board
                 WHERE swarm_id = ?1 OR swarm_id LIKE ?2
                 ORDER BY id ASC LIMIT 200",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![swarm_id, like], |r| {
                Ok(crate::swarm::SwarmBoardEvent {
                    id: r.get(0)?,
                    swarm_id: r.get(1)?,
                    worker_id: r.get(2)?,
                    kind: r.get(3)?,
                    summary: r.get(4)?,
                    detail_json: r.get(5)?,
                    occurred_at: r.get(6)?,
                })
            })
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn get(&self, id_or_suffix: &str) -> Result<Option<InstanceRecord>, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT instance_id, pid, repo, task, harness, profile_id, autonomy,
                        status, stage_id, stage_label, progress_pct,
                        prompt_tokens, completion_tokens, tok_per_s, cost_usd, local_saved_usd,
                        bubble, branch, diff_sha, started_at, updated_at, COALESCE(checkpoint_json, '')
                 FROM instances
                 WHERE instance_id = ?1 OR instance_id LIKE ?2
                 ORDER BY updated_at DESC LIMIT 1",
            )
            .map_err(|e| e.to_string())?;
        let like = format!("%{id_or_suffix}");
        let mut rows = stmt.query_map(params![id_or_suffix, like], row_to_instance).map_err(|e| e.to_string())?;
        Ok(rows.next().transpose().map_err(|e| e.to_string())?)
    }

    pub fn list(&self, limit: usize) -> Result<Vec<InstanceRecord>, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT instance_id, pid, repo, task, harness, profile_id, autonomy,
                        status, stage_id, stage_label, progress_pct,
                        prompt_tokens, completion_tokens, tok_per_s, cost_usd, local_saved_usd,
                        bubble, branch, diff_sha, started_at, updated_at, COALESCE(checkpoint_json, '')
                 FROM instances
                 ORDER BY CASE WHEN status IN ('running','awaiting_approval','needs_input','paused','queued') THEN 0 ELSE 1 END,
                          updated_at DESC
                 LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], row_to_instance)
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    pub fn list_events_for(&self, id_or_suffix: &str, limit: usize) -> Result<Vec<EventRecord>, String> {
        let conn = self.conn()?;
        let like = format!("%{id_or_suffix}");
        let mut stmt = conn
            .prepare(
                "SELECT id, instance_id, style, message, created_at
                 FROM instance_events
                 WHERE instance_id = ?1 OR instance_id LIKE ?2
                 ORDER BY id DESC LIMIT ?3",
            )
            .map_err(|e| e.to_string())?;
        let mut out: Vec<EventRecord> = stmt
            .query_map(params![id_or_suffix, like, limit as i64], |r| {
                Ok(EventRecord {
                    id: r.get(0)?,
                    instance_id: r.get(1)?,
                    style: r.get(2)?,
                    message: r.get(3)?,
                    created_at: r.get(4)?,
                })
            })
            .map_err(|e| e.to_string())?
            .flatten()
            .collect();
        out.reverse();
        Ok(out)
    }

    #[allow(dead_code)]
    pub fn delete(&self, id_or_suffix: &str) -> Result<bool, String> {
        let Some(rec) = self.get(id_or_suffix)? else {
            return Ok(false);
        };
        let conn = self.conn()?;
        conn.execute("DELETE FROM instance_events WHERE instance_id = ?1", params![rec.instance_id])
            .map_err(|e| e.to_string())?;
        conn.execute("DELETE FROM instances WHERE instance_id = ?1", params![rec.instance_id])
            .map_err(|e| e.to_string())?;
        Ok(true)
    }

    pub fn set_status(&self, id_or_suffix: &str, status: &str, bubble: &str) -> Result<bool, String> {
        let Some(rec) = self.get(id_or_suffix)? else {
            return Ok(false);
        };
        let conn = self.conn()?;
        conn.execute(
            "UPDATE instances SET status = ?1, bubble = ?2, updated_at = ?3 WHERE instance_id = ?4",
            params![status, truncate_str(bubble, BUBBLE_MAX_CHARS), now_unix(), rec.instance_id],
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Lightweight live heartbeat update emitted by streaming harnesses (OMP/Pi/Claude)
    /// so `wb list` and `wb watch` show real-time tool activity and running cost/tokens.
    pub fn update_heartbeat(
        &self,
        instance_id: &str,
        bubble: &str,
        prompt_tokens: i64,
        completion_tokens: i64,
        cost_usd: f64,
    ) {
        if std::env::var("WB_DISABLE_GLOBAL_REGISTRY").as_deref() == Ok("1") {
            return;
        }
        if let Ok(conn) = self.conn() {
            let _ = conn.execute(
                "UPDATE instances
                 SET bubble = ?1,
                     prompt_tokens = MAX(prompt_tokens, ?2),
                     completion_tokens = MAX(completion_tokens, ?3),
                     cost_usd = MAX(cost_usd, ?4),
                     updated_at = ?5
                 WHERE instance_id = ?6 AND status = 'running'",
                params![
                    truncate_str(bubble, BUBBLE_MAX_CHARS),
                    prompt_tokens,
                    completion_tokens,
                    cost_usd,
                    now_unix(),
                    instance_id,
                ],
            );
        }
    }

    /// Reconcile any rows still marked `running` whose OS worker PID has exited,
    /// preventing stale rows from spinning infinitely in the TUI or CLI.
    pub fn reconcile_stale_running(&self) -> usize {
        let Ok(conn) = self.conn() else {
            return 0;
        };
        let now = now_unix();
        let mut stale_ids: Vec<(String, i64)> = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT instance_id, pid, updated_at FROM instances WHERE status = 'running'",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, f64>(2)?))
            }) {
                for (id, pid, updated_at) in rows.flatten() {
                    let age = now - updated_at;
                    let dead = pid <= 0 || !crate::system::is_pid_alive(pid as u32);
                    if dead && age > 5.0 {
                        stale_ids.push((id, pid));
                    }
                }
            }
        }
        let mut count = 0usize;
        for (id, pid) in stale_ids {
            let msg = format!("Worker process (pid {pid}) exited unexpectedly — reconciled");
            if conn
                .execute(
                    "UPDATE instances SET status = 'stopped', stage_label = 'STALE', bubble = ?1, updated_at = ?2 WHERE instance_id = ?3",
                    params![msg, now, id],
                )
                .is_ok()
            {
                let _ = self.append_event(&id, "yellow", &format!("[GUARD] {msg}"));
                count += 1;
            }
        }
        count
    }
}

fn row_to_instance(r: &rusqlite::Row<'_>) -> rusqlite::Result<InstanceRecord> {
    Ok(InstanceRecord {
        instance_id: r.get(0)?,
        pid: r.get(1)?,
        repo: r.get(2)?,
        task: r.get(3)?,
        harness: r.get(4)?,
        profile_id: r.get(5)?,
        autonomy: r.get(6)?,
        status: r.get(7)?,
        stage_id: r.get(8)?,
        stage_label: r.get(9)?,
        progress_pct: r.get(10)?,
        prompt_tokens: r.get(11)?,
        completion_tokens: r.get(12)?,
        tok_per_s: r.get(13)?,
        cost_usd: r.get(14)?,
        local_saved_usd: r.get(15)?,
        bubble: r.get(16)?,
        branch: r.get(17)?,
        diff_sha: r.get(18)?,
        started_at: r.get(19)?,
        updated_at: r.get(20)?,
        checkpoint_json: r.get(21)?,
    })
}

fn row_to_envelope(r: &rusqlite::Row<'_>) -> rusqlite::Result<EventEnvelope> {
    let refs_raw: String = r.get(11)?;
    let artifact_refs: Vec<String> = serde_json::from_str(&refs_raw).unwrap_or_default();
    Ok(EventEnvelope {
        row_id: r.get(0)?,
        schema_version: r.get::<_, i64>(1)? as u32,
        event_id: r.get(2)?,
        run_id: r.get(3)?,
        attempt: r.get::<_, i64>(4)? as u32,
        stage: r.get(5)?,
        kind: r.get(6)?,
        occurred_at: r.get(7)?,
        sequence: r.get(8)?,
        reason: r.get(9)?,
        visibility: r.get(10)?,
        artifact_refs,
    })
}

fn infer_envelope_fields(msg: &str) -> (&'static str, &'static str, &'static str) {
    let up = msg.to_uppercase();
    if up.starts_with("[INTAKE]") {
        ("intake", "run_started", "operator")
    } else if up.starts_with("[AWAIT]") || (up.starts_with("[EXPLAIN]") && up.contains("READY")) {
        ("await", "approval_needed", "operator")
    } else if up.starts_with("[RESUME]") && up.contains("APPROVED") {
        ("resume", "approval_granted", "operator")
    } else if up.starts_with("[RESUME]") && up.contains("REJECTED") {
        ("resume", "approval_rejected", "operator")
    } else if up.starts_with("[FAILOVER]") {
        ("failover", "failover", "operator")
    } else if up.starts_with("[ROUTE]") {
        ("route", "info", "internal")
    } else if up.starts_with("[LOOP]") {
        ("build", "info", "internal")
    } else if up.starts_with("[GATE") || up.starts_with("[VERIFY") {
        if up.contains("PASSED") {
            ("gate", "gate_passed", "operator")
        } else if up.contains("BLOCKED") {
            ("gate", "gate_blocked", "operator")
        } else if up.contains("NOT_RUN") {
            ("gate", "gate_not_run", "operator")
        } else if up.contains("RETRY") {
            ("gate", "gate_retry", "operator")
        } else {
            ("gate", "gate_failed", "operator")
        }
    } else if up.starts_with("[CRITIC]") {
        if up.contains("FAILED") || up.contains("BLOCKED") {
            ("critic", "critic_failed", "operator")
        } else if up.contains("PASS") {
            ("critic", "critic_passed", "operator")
        } else {
            ("critic", "info", "operator")
        }
    } else if up.starts_with("[NEGATIVE_TEST]") {
        if up.contains("PASSED") {
            ("negative_test", "negative_test_passed", "operator")
        } else if up.contains("SKIPPED") {
            ("negative_test", "negative_test_skipped", "operator")
        } else if up.contains("RETRY") {
            ("negative_test", "negative_test_retry", "operator")
        } else if up.contains("FAILED") {
            ("negative_test", "negative_test_failed", "operator")
        } else {
            ("negative_test", "info", "operator")
        }
    } else if up.starts_with("[REVIEW]") {
        if up.contains("PASSED") {
            ("review", "review_passed", "operator")
        } else if up.contains("RETRY") {
            ("review", "review_retry", "operator")
        } else if up.contains("FAILED") || up.contains("BLOCKED") {
            ("review", "review_failed", "operator")
        } else {
            ("review", "info", "operator")
        }
    } else if up.starts_with("[GUARD]") {
        if up.contains("BLOCKED") || up.contains("RECONCILED") {
            ("guardrails", "run_blocked", "operator")
        } else {
            ("guardrails", "info", "internal")
        }
    } else if let Some(rest) = up.strip_prefix("[DISTIL]") {
        match rest.split_whitespace().next().unwrap_or("") {
            "MERGED" => ("distil", "run_merged", "operator"),
            "BLOCKED" => ("distil", "run_blocked", "operator"),
            "FAILED" => ("distil", "run_failed", "operator"),
            _ => ("distil", "run_completed", "operator"),
        }
    } else if up.starts_with("[NOTIFY]") || up.starts_with("[RAM]") || up.starts_with("[POLICY]") {
        ("system", "info", "internal")
    } else {
        ("system", "heartbeat", "debug")
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_kind_filter_and_newest_window() {
        std::env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let path = std::env::temp_dir().join(format!("wb-events-filter-{}.db", Uuid::new_v4()));
        let db = RegistryDb::open(path.clone()).unwrap();
        db.append_envelope("run-x", 1, "intake", "run_started", "start", "operator", &[]).unwrap();
        for i in 0..5 {
            db.append_envelope("run-x", 1, "build", "step", &format!("bash: Step {i}"), "debug", &[]).unwrap();
        }
        db.append_envelope("run-x", 1, "distil", "run_completed", "done", "operator", &[]).unwrap();
        db.append_envelope("run-y", 1, "build", "step", "read: Other run", "debug", &[]).unwrap();

        // Default CLI view: everything except steps, exactly as before steps existed.
        let def = db.list_envelopes_filtered(0, Some("run-x"), 100, &KindFilter::Except(vec!["step".into()]), false).unwrap();
        assert_eq!(def.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(), ["run_started", "run_completed"]);
        // Old behaviour is untouched.
        assert_eq!(db.list_envelopes_since(0, Some("run-x"), 100).unwrap().len(), 7);
        assert_eq!(db.list_envelopes_filtered(0, Some("run-x"), 100, &KindFilter::All, false).unwrap().len(), 7);
        // Newest two steps of one run, oldest first.
        let st = db.list_envelopes_filtered(0, Some("run-x"), 2, &KindFilter::Only(vec!["step".into()]), true).unwrap();
        assert_eq!(st.iter().map(|e| e.reason.as_str()).collect::<Vec<_>>(), ["bash: Step 3", "bash: Step 4"]);
        assert!(st.iter().all(|e| e.stage == "build" && e.visibility == "debug"));
        // First two steps without --newest; all runs without --run.
        let first = db.list_envelopes_filtered(0, Some("run-x"), 2, &KindFilter::Only(vec!["step".into()]), false).unwrap();
        assert_eq!(first[0].reason, "bash: Step 0");
        let all_steps = db.list_envelopes_filtered(0, None, 100, &KindFilter::Only(vec!["step".into()]), true).unwrap();
        assert_eq!(all_steps.len(), 6);
        assert_eq!(all_steps.last().unwrap().run_id, "run-y");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn distil_envelope_inference_matches_leading_status_token() {
        assert_eq!(
            infer_envelope_fields("[DISTIL] FAILED [check=fail, state=failed, commit=none] (claude-cli in 1.0s, $0.0000, sha=00000000) — Verification gate failed; changes were not committed or merged."),
            ("distil", "run_failed", "operator")
        );
        assert_eq!(
            infer_envelope_fields("[DISTIL] BLOCKED [check=blocked, state=blocked, commit=none] — Merge blocked: not merged."),
            ("distil", "run_blocked", "operator")
        );
        assert_eq!(
            infer_envelope_fields("[DISTIL] COMPLETED [check=pass, state=committed, commit=abc123] — Verified and committed (not merged)."),
            ("distil", "run_completed", "operator")
        );
        assert_eq!(
            infer_envelope_fields("[DISTIL] MERGED [check=pass, state=merged, commit=abc123] — Verified, committed, and merged."),
            ("distil", "run_merged", "operator")
        );
    }

    #[test]
    fn infer_envelope_fields_follows_state_not_failed_word() {
        assert_eq!(
            infer_envelope_fields("[LOOP] Verification failed on pass 1/3 — feeding failure output back into builder"),
            ("build", "info", "internal")
        );
        assert_eq!(
            infer_envelope_fields("[GATE 1/3] `gates/run.sh` RETRY — unit test failed"),
            ("gate", "gate_retry", "operator")
        );
        assert_eq!(
            infer_envelope_fields("[GATE 3/3] `gates/run.sh` FAILED — unit test failed"),
            ("gate", "gate_failed", "operator")
        );
        assert_eq!(
            infer_envelope_fields("Note: previous step FAILED before repair"),
            ("system", "heartbeat", "debug")
        );
    }
}

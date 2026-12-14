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
    /// Legacy text timestamps are displayed as seconds. Retain the exact SQLite value
    /// privately for matching a reviewed version, including any fractional seconds.
    #[serde(skip)]
    pub(crate) updated_at_text: Option<String>,
    #[serde(default)]
    pub checkpoint_json: String,
    /// The PID namespace `pid` belongs to (`system::pid_namespace_id`), or empty when it was
    /// not recorded: rows from older versions, Windows and macOS.
    #[serde(default)]
    pub pid_ns: String,
}

impl InstanceRecord {
    /// Record this process as the run's worker: its process id together with the PID
    /// namespace that id belongs to. The two are only ever written as a pair.
    pub fn claim_for_this_process(&mut self) {
        self.pid = std::process::id() as i64;
        self.pid_ns = crate::system::pid_namespace_id();
    }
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

/// How recently a row changed, as seconds. `updated_at` is a number, but a row edited by hand can
/// hold an ISO time as text, which SQLite sorts above every number: read such a time as seconds.
const RECENCY: &str =
    "CASE WHEN typeof(updated_at) = 'text' THEN COALESCE(CAST(strftime('%s', updated_at) AS REAL), 0) ELSE updated_at END";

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
                checkpoint_json TEXT DEFAULT '',
                pid_ns TEXT DEFAULT ''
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
        // Databases made before runs recorded their PID namespace. The column goes last and has
        // a default, so an older wb that shares this file keeps working: it names every column
        // it reads or writes, never this one, and the rows it inserts get the empty default.
        add_column_if_missing(&conn, "instances", "pid_ns", "TEXT DEFAULT ''")?;
        Ok(())
    }

    /// Compare and start in one SQLite statement. A deleted checkpoint must never be
    /// reinserted, and two answers to the same question can have only one winner.
    pub fn claim_reply(&self, before: &InstanceRecord, next: &InstanceRecord) -> Result<bool, String> {
        if std::env::var("WB_DISABLE_GLOBAL_REGISTRY").as_deref() == Ok("1") {
            return Err("Cannot confirm a reply while the run registry is disabled.".into());
        }
        let updated_at: &dyn rusqlite::ToSql = match &before.updated_at_text {
            Some(original) => original,
            None => &before.updated_at,
        };
        self.conn()?.execute(
            "UPDATE instances SET pid=?1, pid_ns=?2, status=?3, stage_id=?4, stage_label=?5,
                    progress_pct=?6, bubble=?7, updated_at=?8, checkpoint_json=?9
             WHERE instance_id=?10 AND status=?11 AND stage_id=?12 AND updated_at=?13 AND checkpoint_json=?14",
            params![
                next.pid, next.pid_ns, next.status, next.stage_id, next.stage_label,
                next.progress_pct, truncate_str(&next.bubble, BUBBLE_MAX_CHARS), now_unix(), next.checkpoint_json,
                before.instance_id, before.status, before.stage_id, updated_at, before.checkpoint_json,
            ],
        )
        .map(|count| count == 1)
        .map_err(|e| format!("Could not record reply: {e}"))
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
                bubble, branch, diff_sha, started_at, updated_at, checkpoint_json, pid_ns
            ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)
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
                checkpoint_json = excluded.checkpoint_json,
                pid_ns = excluded.pid_ns",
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
                rec.pid_ns,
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
        self.append_event_with_envelope_and_artifacts(
            instance_id,
            1,
            style,
            message,
            stage,
            kind,
            visibility,
            &[],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn append_event_with_envelope_and_artifacts(
        &self,
        instance_id: &str,
        attempt: u32,
        style: &str,
        message: &str,
        stage: &str,
        kind: &str,
        visibility: &str,
        artifact_refs: &[String],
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
        let _ = self.insert_envelope_with_conn(
            &conn,
            instance_id,
            attempt.max(1),
            stage,
            kind,
            message,
            visibility,
            artifact_refs,
        );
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
                        bubble, branch, diff_sha, started_at, updated_at, COALESCE(checkpoint_json, ''),
                        COALESCE(pid_ns, '')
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
                &"SELECT instance_id, pid, repo, task, harness, profile_id, autonomy,
                        status, stage_id, stage_label, progress_pct,
                        prompt_tokens, completion_tokens, tok_per_s, cost_usd, local_saved_usd,
                        bubble, branch, diff_sha, started_at, updated_at, COALESCE(checkpoint_json, ''),
                        COALESCE(pid_ns, '')
                 FROM instances
                 ORDER BY CASE WHEN status IN ('running','awaiting_approval','needs_input','paused','queued') THEN 0
                               WHEN status = 'archived' THEN 2
                               ELSE 1 END,
                          {RECENCY} DESC
                 LIMIT ?1"
                .replace("{RECENCY}", RECENCY),
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], row_to_instance)
            .map_err(|e| e.to_string())?;
        Ok(rows.flatten().collect())
    }

    /// The archived runs only, most recently changed first.
    pub fn list_archived(&self, limit: usize) -> Result<Vec<InstanceRecord>, String> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                &"SELECT instance_id, pid, repo, task, harness, profile_id, autonomy,
                        status, stage_id, stage_label, progress_pct,
                        prompt_tokens, completion_tokens, tok_per_s, cost_usd, local_saved_usd,
                        bubble, branch, diff_sha, started_at, updated_at, COALESCE(checkpoint_json, ''),
                        COALESCE(pid_ns, '')
                 FROM instances
                 WHERE status = 'archived'
                 ORDER BY {RECENCY} DESC
                 LIMIT ?1"
                    .replace("{RECENCY}", RECENCY),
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
    ///
    /// A process id can only be checked from inside the PID namespace it was recorded in, so
    /// rows recorded in another namespace are left alone (see `can_judge_pid`).
    pub fn reconcile_stale_running(&self) -> usize {
        self.reconcile_stale_running_as(&crate::system::pid_namespace_id())
    }

    /// `reconcile_stale_running` for a reader in PID namespace `reader_ns` (empty when the
    /// reader has none or cannot read it).
    fn reconcile_stale_running_as(&self, reader_ns: &str) -> usize {
        let Ok(conn) = self.conn() else {
            return 0;
        };
        let now = now_unix();
        let mut stale_ids: Vec<(String, i64)> = Vec::new();
        if let Ok(mut stmt) = conn.prepare(
            "SELECT instance_id, pid, updated_at, COALESCE(pid_ns, '') FROM instances WHERE status = 'running'",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, f64>(2)?,
                    r.get::<_, String>(3)?,
                ))
            }) {
                for (id, pid, updated_at, recorded_ns) in rows.flatten() {
                    if !can_judge_pid(&recorded_ns, reader_ns) {
                        continue;
                    }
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

/// Whether a reader in PID namespace `reader_ns` may decide that a process id recorded in
/// `recorded_ns` is dead.
///
/// A process id is only visible inside its own namespace: a wb in a container that shares the
/// home folder, and so this database, cannot see the worker of a run started outside it, and
/// would take a live run for a dead one. So a row with a recorded namespace is judged only by a
/// reader that knows it is in that same namespace. A row without one (older versions, Windows,
/// macOS) is judged by any reader, as before. There is no time-based fallback on purpose: a
/// long tool call keeps a live run quiet for a long time.
fn can_judge_pid(recorded_ns: &str, reader_ns: &str) -> bool {
    recorded_ns.is_empty() || recorded_ns == reader_ns
}

fn has_column(conn: &Connection, table: &str, column: &str) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name = ?2",
        params![table, column],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n > 0)
    .unwrap_or(false)
}

/// Add `column` to `table` unless it is there already. Another process may add it at the same
/// moment (every wb command opens this database), so losing that race is not an error.
fn add_column_if_missing(conn: &Connection, table: &str, column: &str, decl: &str) -> Result<(), String> {
    if has_column(conn, table, column) {
        return Ok(());
    }
    match conn.execute(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"), []) {
        Ok(_) => Ok(()),
        Err(e) if has_column(conn, table, column) || e.to_string().contains("duplicate column name") => Ok(()),
        Err(e) => Err(format!("SQLite migration failed (adding {table}.{column}): {e}")),
    }
}

/// A time column as seconds. Rows written by wb hold a number; a row edited by hand may hold an
/// ISO time such as `2026-12-05T09:36:20Z`, which is read as the same moment instead of failing.
fn timestamp(r: &rusqlite::Row<'_>, idx: usize) -> rusqlite::Result<f64> {
    use rusqlite::types::ValueRef;
    match r.get_ref(idx)? {
        ValueRef::Real(f) => Ok(f),
        ValueRef::Integer(i) => Ok(i as f64),
        ValueRef::Text(t) => {
            let text = String::from_utf8_lossy(t);
            Ok(chrono::DateTime::parse_from_rfc3339(text.trim())
                .map(|d| d.timestamp() as f64)
                .or_else(|_| text.trim().parse::<f64>())
                .unwrap_or(0.0))
        }
        _ => Ok(0.0),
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
        started_at: timestamp(r, 19)?,
        updated_at: timestamp(r, 20)?,
        updated_at_text: match r.get_ref(20)? {
            rusqlite::types::ValueRef::Text(_) => Some(r.get(20)?),
            _ => None,
        },
        checkpoint_json: r.get(21)?,
        pid_ns: r.get(22)?,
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
    } else if up.starts_with("[PROOF]") {
        if up.contains("VERIFIED") {
            ("proof_verify", "proof_verified", "operator")
        } else if up.contains("UNPROVEN") {
            ("proof_verify", "proof_unproven", "operator")
        } else if up.contains("FAILED") {
            ("proof_verify", "proof_failed", "operator")
        } else {
            ("proof_verify", "info", "operator")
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

    /// The `instances` table as wb made it before runs recorded their PID namespace.
    const OLD_INSTANCES_SCHEMA: &str = "CREATE TABLE instances (
        instance_id TEXT PRIMARY KEY, pid INTEGER NOT NULL, repo TEXT NOT NULL, task TEXT NOT NULL,
        harness TEXT NOT NULL, profile_id TEXT NOT NULL, autonomy TEXT DEFAULT 'default',
        status TEXT NOT NULL, stage_id TEXT DEFAULT 'intake', stage_label TEXT DEFAULT 'INTAKE',
        progress_pct INTEGER DEFAULT 0, prompt_tokens INTEGER DEFAULT 0,
        completion_tokens INTEGER DEFAULT 0, tok_per_s REAL DEFAULT 0.0, cost_usd REAL DEFAULT 0.0,
        local_saved_usd REAL DEFAULT 0.0, bubble TEXT DEFAULT '', branch TEXT DEFAULT '',
        diff_sha TEXT DEFAULT '', started_at REAL NOT NULL, updated_at REAL NOT NULL,
        checkpoint_json TEXT DEFAULT ''
    )";

    /// The shape of the write an older wb makes: it names its 22 columns and knows nothing of
    /// `pid_ns`. (The values and the update list are cut short here.)
    const OLD_UPSERT: &str = "INSERT INTO instances (
            instance_id, pid, repo, task, harness, profile_id, autonomy,
            status, stage_id, stage_label, progress_pct,
            prompt_tokens, completion_tokens, tok_per_s, cost_usd, local_saved_usd,
            bubble, branch, diff_sha, started_at, updated_at, checkpoint_json
        ) VALUES (?1,?2,'demo-repo','old task','OMP','replay','default',?3,'build','BUILD',50,
                  0,0,0.0,0.0,0.0,'working','','',?4,?4,'')
        ON CONFLICT(instance_id) DO UPDATE SET
            pid = excluded.pid, status = excluded.status, updated_at = excluded.updated_at";

    /// The read an older wb makes: the same 22 named columns, decoded by position.
    const OLD_SELECT: &str = "SELECT instance_id, pid, repo, task, harness, profile_id, autonomy,
            status, stage_id, stage_label, progress_pct,
            prompt_tokens, completion_tokens, tok_per_s, cost_usd, local_saved_usd,
            bubble, branch, diff_sha, started_at, updated_at, COALESCE(checkpoint_json, '')
        FROM instances WHERE instance_id = ?1";

    /// A process id no system hands out, so it always looks dead.
    const DEAD_PID: i64 = i32::MAX as i64;

    fn ns_temp_db(label: &str) -> (PathBuf, RegistryDb) {
        std::env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let path = std::env::temp_dir().join(format!("wb-pid-ns-{label}-{}.db", Uuid::new_v4().simple()));
        let db = RegistryDb::open(path.clone()).unwrap();
        (path, db)
    }

    /// A `running` row that last reported a minute ago, well past the 5 s grace.
    fn put_quiet_running_row(path: &PathBuf, db: &RegistryDb, id: &str, pid: i64, pid_ns: &str) {
        let old = now_unix() - 60.0;
        db.upsert(&InstanceRecord {
            instance_id: id.into(),
            pid,
            repo: "demo-repo".into(),
            task: "long tool call".into(),
            harness: "OMP".into(),
            profile_id: "replay".into(),
            autonomy: "default".into(),
            status: "running".into(),
            stage_id: "build".into(),
            stage_label: "BUILD".into(),
            progress_pct: 50,
            prompt_tokens: 0,
            completion_tokens: 0,
            tok_per_s: 0.0,
            cost_usd: 0.0,
            local_saved_usd: 0.0,
            bubble: "working".into(),
            branch: String::new(),
            diff_sha: String::new(),
            started_at: old,
            updated_at: old,
            updated_at_text: None,
            checkpoint_json: String::new(),
            pid_ns: pid_ns.into(),
        })
        .unwrap();
        let conn = Connection::open(path).unwrap();
        conn.execute("UPDATE instances SET updated_at = ?1 WHERE instance_id = ?2", params![old, id]).unwrap();
    }

    fn remove_db(path: &PathBuf) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn checked_reply_compares_the_checkpoint_at_the_write_boundary() {
        let (path, db) = ns_temp_db("claim");
        let id = "run-demo";
        put_quiet_running_row(&path, &db, id, 11, "");
        let conn = Connection::open(&path).unwrap();
        conn.execute("UPDATE instances SET status='awaiting_approval', checkpoint_json='first'", []).unwrap();
        let before = db.get(id).unwrap().unwrap();
        let mut next = before.clone();
        next.status = "running".into();
        next.claim_for_this_process();
        // Both readers saw the same version. The checkpoint then changed under the same timestamp.
        conn.execute("UPDATE instances SET checkpoint_json='second'", []).unwrap();
        assert!(!db.claim_reply(&before, &next).unwrap());
        let latest = db.get(id).unwrap().unwrap();
        assert_eq!(latest.checkpoint_json, "second");
        assert_eq!(latest.status, "awaiting_approval");
        next.checkpoint_json = latest.checkpoint_json.clone();
        conn.execute("UPDATE instances SET updated_at='2026-01-05T09:36:20.120Z'", []).unwrap();
        let first = db.get(id).unwrap().unwrap();
        conn.execute("UPDATE instances SET updated_at='2026-01-05T09:36:20.159Z'", []).unwrap();
        assert!(!db.claim_reply(&first, &next).unwrap());
        let latest = db.get(id).unwrap().unwrap();
        assert!(db.claim_reply(&latest, &next).unwrap());
        assert!(!db.claim_reply(&latest, &next).unwrap());
        assert_eq!(db.get(id).unwrap().unwrap().pid, next.pid);
        conn.execute("DELETE FROM instances", []).unwrap();
        assert!(!db.claim_reply(&latest, &next).unwrap());
        assert!(db.get(id).unwrap().is_none());
        drop(conn);
        remove_db(&path);
    }

    #[test]
    fn archived_runs_never_fill_a_page_of_other_runs() {
        let (path, db) = ns_temp_db("archived-last");
        let conn = Connection::open(&path).unwrap();
        let set = |id: &str, status: &str, updated: f64| {
            conn.execute("UPDATE instances SET status = ?1, updated_at = ?2 WHERE instance_id = ?3", params![status, updated, id])
                .unwrap();
        };
        let now = now_unix();
        // Three finished runs from last week, then forty runs archived a minute ago (archiving
        // updates the time), so the archived ones are the most recently changed.
        for (i, id) in ["run-old-1", "run-old-2", "run-old-3"].iter().enumerate() {
            put_quiet_running_row(&path, &db, id, 0, "");
            set(id, "completed", now - 7.0 * 86400.0 + i as f64);
        }
        for i in 0..40 {
            let id = format!("run-archived-{i:02}");
            put_quiet_running_row(&path, &db, &id, 0, "");
            set(&id, "archived", now - 60.0 + i as f64);
        }
        // A row edited by hand keeps its time as text; SQLite sorts text above every number.
        put_quiet_running_row(&path, &db, "run-text-time", 0, "");
        conn.execute(
            "UPDATE instances SET status = 'archived', updated_at = '2026-01-05T09:36:20Z' WHERE instance_id = 'run-text-time'",
            [],
        )
        .unwrap();

        let page: Vec<String> = db.list(5).unwrap().into_iter().map(|r| r.instance_id).collect();
        assert_eq!(&page[..3], ["run-old-3", "run-old-2", "run-old-1"], "{page:?}");
        assert!(page[3..].iter().all(|id| id.starts_with("run-archived-")), "{page:?}");

        let archived = db.list_archived(50).unwrap();
        assert_eq!(archived.len(), 41);
        assert!(archived.iter().all(|r| r.status == "archived"));
        assert_eq!(archived[0].instance_id, "run-archived-39");
        // The text time is read as the moment it names, so the row sorts by it and is not lost.
        let text_row = archived.last().unwrap();
        assert_eq!(text_row.instance_id, "run-text-time");
        assert!((text_row.updated_at - 1_767_605_780.0).abs() < 1.0, "{}", text_row.updated_at);
        remove_db(&path);
    }

    #[test]
    fn reconcile_leaves_runs_recorded_in_another_pid_namespace_alone() {
        let (path, db) = ns_temp_db("other");
        put_quiet_running_row(&path, &db, "run-host", DEAD_PID, "pid:[4026531836]");

        // A reader in a container: another namespace, where the worker's id looks dead.
        assert_eq!(db.reconcile_stale_running_as("pid:[4026532999]"), 0);
        // A reader that cannot tell which namespace it is in must not guess either.
        assert_eq!(db.reconcile_stale_running_as(""), 0);

        let rec = db.get("run-host").unwrap().unwrap();
        assert_eq!((rec.status.as_str(), rec.stage_label.as_str(), rec.bubble.as_str()), ("running", "BUILD", "working"));
        assert_eq!(rec.pid_ns, "pid:[4026531836]");
        assert!(db.list_events_for("run-host", 10).unwrap().is_empty());
        remove_db(&path);
    }

    #[test]
    fn reconcile_stops_dead_runs_recorded_in_the_readers_own_pid_namespace() {
        let (path, db) = ns_temp_db("same");
        put_quiet_running_row(&path, &db, "run-dead", DEAD_PID, "pid:[4026531836]");
        put_quiet_running_row(&path, &db, "run-alive", std::process::id() as i64, "pid:[4026531836]");

        assert_eq!(db.reconcile_stale_running_as("pid:[4026531836]"), 1);

        let dead = db.get("run-dead").unwrap().unwrap();
        assert_eq!((dead.status.as_str(), dead.stage_label.as_str()), ("stopped", "STALE"));
        assert!(dead.bubble.contains("exited unexpectedly"));
        assert_eq!(db.list_events_for("run-dead", 10).unwrap().len(), 1);
        assert_eq!(db.get("run-alive").unwrap().unwrap().status, "running");
        remove_db(&path);
    }

    #[test]
    fn reconcile_treats_rows_without_a_pid_namespace_as_before() {
        let (path, db) = ns_temp_db("empty");
        put_quiet_running_row(&path, &db, "run-dead", DEAD_PID, "");
        put_quiet_running_row(&path, &db, "run-nopid", 0, "");
        put_quiet_running_row(&path, &db, "run-alive", std::process::id() as i64, "");
        // Dead, but it reported within the last 5 s: left alone, as before.
        put_quiet_running_row(&path, &db, "run-fresh", DEAD_PID, "");
        Connection::open(&path)
            .unwrap()
            .execute("UPDATE instances SET updated_at = ?1 WHERE instance_id = 'run-fresh'", params![now_unix()])
            .unwrap();

        // Whatever the reader's namespace, and also when it has none (Windows, macOS).
        assert_eq!(db.reconcile_stale_running_as("pid:[4026532999]"), 2);
        assert_eq!(db.get("run-dead").unwrap().unwrap().status, "stopped");
        assert_eq!(db.get("run-nopid").unwrap().unwrap().status, "stopped");
        assert_eq!(db.get("run-alive").unwrap().unwrap().status, "running");
        assert_eq!(db.get("run-fresh").unwrap().unwrap().status, "running");

        put_quiet_running_row(&path, &db, "run-dead-2", DEAD_PID, "");
        assert_eq!(db.reconcile_stale_running_as(""), 1);
        assert_eq!(db.get("run-dead-2").unwrap().unwrap().status, "stopped");
        remove_db(&path);
    }

    #[test]
    fn reconcile_from_this_process_uses_its_own_pid_namespace() {
        let (path, db) = ns_temp_db("own");
        let own = crate::system::pid_namespace_id();
        put_quiet_running_row(&path, &db, "run-mine", DEAD_PID, &own);
        put_quiet_running_row(&path, &db, "run-elsewhere", DEAD_PID, "pid:[1]");

        assert_eq!(db.reconcile_stale_running(), 1);
        assert_eq!(db.get("run-mine").unwrap().unwrap().status, "stopped");
        assert_eq!(db.get("run-elsewhere").unwrap().unwrap().status, "running");
        remove_db(&path);
    }

    #[test]
    fn old_schema_database_gains_pid_namespace_column_and_keeps_its_rows() {
        std::env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let path = std::env::temp_dir().join(format!("wb-pid-ns-migrate-{}.db", Uuid::new_v4().simple()));
        let old = now_unix() - 60.0;
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(OLD_INSTANCES_SCHEMA).unwrap();
            conn.execute(OLD_UPSERT, params!["run-old-dead", DEAD_PID, "running", old]).unwrap();
            conn.execute(OLD_UPSERT, params!["run-old-done", 4242, "completed", old]).unwrap();
            assert!(!has_column(&conn, "instances", "pid_ns"));
        }

        let db = RegistryDb::open(path.clone()).unwrap();
        let conn = Connection::open(&path).unwrap();
        let columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('instances') ORDER BY cid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(columns.len(), 23);
        assert_eq!(columns.last().map(String::as_str), Some("pid_ns"));

        assert_eq!(db.list(10).unwrap().len(), 2);
        let done = db.get("run-old-done").unwrap().unwrap();
        assert_eq!((done.pid, done.status.as_str(), done.task.as_str(), done.pid_ns.as_str()), (4242, "completed", "old task", ""));
        // Opening it again changes nothing.
        let db = RegistryDb::open(path.clone()).unwrap();
        assert_eq!(db.list(10).unwrap().len(), 2);
        // An old row has no namespace, so a dead one is still cleaned up, by any reader.
        assert_eq!(db.reconcile_stale_running_as("pid:[4026532999]"), 1);
        assert_eq!(db.get("run-old-dead").unwrap().unwrap().status, "stopped");
        remove_db(&path);
    }

    #[test]
    fn an_older_wb_still_reads_and_writes_a_database_with_the_pid_namespace_column() {
        let (path, db) = ns_temp_db("old-binary");
        put_quiet_running_row(&path, &db, "run-new", 4242, "pid:[4026531836]");
        let conn = Connection::open(&path).unwrap();

        // Its read finds the 22 columns it names, at the positions it expects.
        let (pid, status, checkpoint): (i64, String, String) = conn
            .query_row(OLD_SELECT, params!["run-new"], |r| Ok((r.get(1)?, r.get(7)?, r.get(21)?)))
            .unwrap();
        assert_eq!((pid, status.as_str(), checkpoint.as_str()), (4242, "running", ""));

        // Its write to a row the new wb made goes through and leaves the namespace as it was.
        conn.execute(OLD_UPSERT, params!["run-new", 4343, "paused", now_unix()]).unwrap();
        let rec = db.get("run-new").unwrap().unwrap();
        assert_eq!((rec.pid, rec.status.as_str(), rec.pid_ns.as_str()), (4343, "paused", "pid:[4026531836]"));

        // A run it starts itself has no namespace, so it is handled as before.
        conn.execute(OLD_UPSERT, params!["run-by-old", DEAD_PID, "running", now_unix() - 60.0]).unwrap();
        assert_eq!(db.get("run-by-old").unwrap().unwrap().pid_ns, "");
        assert_eq!(db.reconcile_stale_running_as("pid:[4026532999]"), 1);
        assert_eq!(db.get("run-by-old").unwrap().unwrap().status, "stopped");
        remove_db(&path);
    }

    #[test]
    fn a_worker_records_its_pid_namespace_with_its_pid() {
        let (path, db) = ns_temp_db("claim");
        put_quiet_running_row(&path, &db, "run-resumed", 4242, "pid:[1]");
        let mut rec = db.get("run-resumed").unwrap().unwrap();

        rec.claim_for_this_process();
        assert_eq!(rec.pid, std::process::id() as i64);
        assert_eq!(rec.pid_ns, crate::system::pid_namespace_id());
        db.upsert(&rec).unwrap();

        let stored = db.get("run-resumed").unwrap().unwrap();
        assert_eq!((stored.pid, stored.pid_ns), (rec.pid, rec.pid_ns));
        remove_db(&path);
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

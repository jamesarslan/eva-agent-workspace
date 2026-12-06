//! Recordings ("Smart Notes", v0.9.1): the phone uploads one audio file per recording; the server
//! keeps it untouched under `EVA_HOME/notes/<id>/`, transcribes it on the local GPU speech service,
//! analyses it, optionally proposes flows, and launches chats / Workbench runs on explicit request.
//!
//! This file: config section, SQLite schema + store, and the HTTP API (`/api/recordings/*`).
//! The worker / state machine is `notes_pipeline.rs`, model prompts + evidence checks are
//! `notes_ai.rs`, the capability catalogue + launches are `notes_launch.rs`.

use std::collections::BTreeSet;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post, put};
use axum::Router;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{default_data_dir, expand_tilde, EvaConfig};
use crate::db::{now_iso, EvaDb};

// ------------------------------------------------------------------------------------------------
// Config: `[recordings]` in eva.toml. Every key is optional; an absent section = these defaults.
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingsConfig {
    /// Master switch: routes answer 503 `disabled` and the worker does not start when false.
    pub enabled: bool,
    /// whisper.cpp server (`eva-speech.service`).
    pub speech_url: String,
    /// Where recordings live; empty = `EVA_HOME/notes`.
    pub storage_dir: String,
    /// Analyse automatically after transcription (per-recording override: `analyse`).
    pub auto_analyse: bool,
    /// Compute proposed flows automatically after analysis (per-recording override: `propose`).
    pub auto_propose: bool,
    /// Upload size limit for one recording, in MiB.
    pub max_upload_mb: u64,
    /// 0 = keep forever. N > 0 deletes recordings (audio + data) uploaded more than N days ago.
    pub retention_days: u64,
    /// Read timeout for one speech-service request (the service serialises requests).
    pub speech_timeout_secs: u64,
    /// An identical launch request within this window returns the first launch instead of a new one.
    pub launch_dedupe_secs: u64,
    /// `wb run --profile` for launches from recordings.
    pub workbench_profile: String,
    /// Assistant whose capability is checked for Workbench launches (same policy as `/api/wb/launch`).
    pub workbench_assistant: String,
    /// Workbench template JSON files (`<id>.json` with `name` / `description`).
    pub templates_dir: String,
}

impl Default for RecordingsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            speech_url: "http://127.0.0.1:4330".into(),
            storage_dir: String::new(),
            auto_analyse: true,
            auto_propose: false,
            max_upload_mb: 512,
            retention_days: 0,
            speech_timeout_secs: 600,
            launch_dedupe_secs: 60,
            workbench_profile: "auto".into(),
            workbench_assistant: "forge".into(),
            templates_dir: "~/workbench-cli/templates".into(),
        }
    }
}

impl RecordingsConfig {
    pub fn storage_root(&self) -> PathBuf {
        if self.storage_dir.trim().is_empty() {
            default_data_dir().join("notes")
        } else {
            expand_tilde(self.storage_dir.trim())
        }
    }
    pub fn max_upload_bytes(&self) -> u64 {
        self.max_upload_mb.max(1) * 1024 * 1024
    }
}

// ------------------------------------------------------------------------------------------------
// States
// ------------------------------------------------------------------------------------------------

pub const S_UPLOADED: &str = "uploaded";
pub const S_TRANSCRIBING: &str = "transcribing";
pub const S_TRANSCRIBED: &str = "transcribed";
pub const S_ANALYSING: &str = "analysing";
pub const S_ANALYSED: &str = "analysed";
pub const S_PROPOSING: &str = "proposing";
pub const S_READY: &str = "ready";
pub const S_FAILED: &str = "failed";
pub const ALL_STATES: [&str; 8] = [S_UPLOADED, S_TRANSCRIBING, S_TRANSCRIBED, S_ANALYSING, S_ANALYSED, S_PROPOSING, S_READY, S_FAILED];

/// States in which the worker is actively running a stage (no rerun/retry allowed meanwhile).
pub fn is_busy(state: &str) -> bool {
    matches!(state, S_TRANSCRIBING | S_ANALYSING | S_PROPOSING)
}

// ------------------------------------------------------------------------------------------------
// Schema (called once from `EvaDb::init`)
// ------------------------------------------------------------------------------------------------

pub fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS recordings (
            id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            title_is_default INTEGER NOT NULL DEFAULT 1,
            recorded_at TEXT,
            sort_at TEXT NOT NULL,
            client_duration_s REAL,
            audio_file TEXT NOT NULL,
            audio_format TEXT NOT NULL,
            audio_bytes INTEGER NOT NULL,
            opt_analyse INTEGER,
            opt_propose INTEGER,
            state TEXT NOT NULL,
            progress REAL NOT NULL DEFAULT 0,
            status_text TEXT NOT NULL DEFAULT '',
            waiting TEXT,
            error_stage TEXT,
            error_code TEXT,
            error_message TEXT,
            error_at TEXT,
            stages_json TEXT NOT NULL DEFAULT '{}',
            duration_s REAL,
            languages_json TEXT,
            preview TEXT NOT NULL DEFAULT '',
            transcript_json TEXT,
            analysis_json TEXT,
            proposals_json TEXT,
            proposals_info_json TEXT,
            ready_at TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS recordings_sort ON recordings(sort_at DESC, id DESC);
        CREATE INDEX IF NOT EXISTS recordings_state ON recordings(state);
        CREATE TABLE IF NOT EXISTS recording_launches (
            id TEXT PRIMARY KEY,
            recording_id TEXT NOT NULL,
            request_key TEXT NOT NULL,
            kind TEXT NOT NULL,
            target_json TEXT NOT NULL,
            proposal_id TEXT,
            comment TEXT,
            include TEXT NOT NULL,
            status TEXT NOT NULL,
            thread_id TEXT,
            dot_id TEXT,
            reply_status TEXT,
            result_json TEXT NOT NULL DEFAULT '{}',
            error TEXT,
            created_at TEXT NOT NULL,
            finished_at TEXT
        );
        CREATE INDEX IF NOT EXISTS recording_launches_rec ON recording_launches(recording_id, created_at);
        CREATE INDEX IF NOT EXISTS recording_launches_key ON recording_launches(request_key, created_at);",
    )
    .map_err(|e| format!("recordings schema init failed: {e}"))
}

// ------------------------------------------------------------------------------------------------
// Row model
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct RecRow {
    pub id: String,
    pub title: String,
    pub title_is_default: bool,
    pub recorded_at: Option<String>,
    pub sort_at: String,
    pub client_duration_s: Option<f64>,
    pub audio_file: String,
    pub audio_format: String,
    pub audio_bytes: i64,
    pub opt_analyse: Option<bool>,
    pub opt_propose: Option<bool>,
    pub state: String,
    pub progress: f64,
    pub status_text: String,
    pub waiting: Option<String>,
    pub error_stage: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub error_at: Option<String>,
    pub stages_json: String,
    pub duration_s: Option<f64>,
    pub languages_json: Option<String>,
    pub preview: String,
    pub transcript_json: Option<String>,
    pub analysis_json: Option<String>,
    pub proposals_json: Option<String>,
    pub proposals_info_json: Option<String>,
    pub ready_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Columns for lists (no transcript / analysis / proposal bodies).
const LIST_COLS: &str = "id, title, title_is_default, recorded_at, sort_at, client_duration_s, audio_file, audio_format, audio_bytes, \
    opt_analyse, opt_propose, state, progress, status_text, waiting, error_stage, error_code, error_message, error_at, stages_json, \
    duration_s, languages_json, preview, NULL, (analysis_json IS NOT NULL), NULL, proposals_json, ready_at, created_at, updated_at";
const FULL_COLS: &str = "id, title, title_is_default, recorded_at, sort_at, client_duration_s, audio_file, audio_format, audio_bytes, \
    opt_analyse, opt_propose, state, progress, status_text, waiting, error_stage, error_code, error_message, error_at, stages_json, \
    duration_s, languages_json, preview, transcript_json, analysis_json, proposals_info_json, proposals_json, ready_at, created_at, updated_at";

fn row_from(r: &rusqlite::Row, full: bool) -> rusqlite::Result<RecRow> {
    let opt_bool = |i: usize| -> rusqlite::Result<Option<bool>> { Ok(r.get::<_, Option<i64>>(i)?.map(|v| v != 0)) };
    let analysis_json = if full {
        r.get::<_, Option<String>>(24)?
    } else {
        // list query: column 24 is "has analysis" (0/1)
        (r.get::<_, i64>(24)? != 0).then(|| "{}".to_string())
    };
    Ok(RecRow {
        id: r.get(0)?,
        title: r.get(1)?,
        title_is_default: r.get::<_, i64>(2)? != 0,
        recorded_at: r.get(3)?,
        sort_at: r.get(4)?,
        client_duration_s: r.get(5)?,
        audio_file: r.get(6)?,
        audio_format: r.get(7)?,
        audio_bytes: r.get(8)?,
        opt_analyse: opt_bool(9)?,
        opt_propose: opt_bool(10)?,
        state: r.get(11)?,
        progress: r.get(12)?,
        status_text: r.get(13)?,
        waiting: r.get(14)?,
        error_stage: r.get(15)?,
        error_code: r.get(16)?,
        error_message: r.get(17)?,
        error_at: r.get(18)?,
        stages_json: r.get(19)?,
        duration_s: r.get(20)?,
        languages_json: r.get(21)?,
        preview: r.get(22)?,
        transcript_json: if full { r.get(23)? } else { None },
        analysis_json,
        proposals_info_json: if full { r.get(25)? } else { None },
        proposals_json: r.get(26)?,
        ready_at: r.get(27)?,
        created_at: r.get(28)?,
        updated_at: r.get(29)?,
    })
}

pub fn get_row(db: &EvaDb, id: &str) -> Result<Option<RecRow>, String> {
    let conn = db.open_conn()?;
    conn.query_row(&format!("SELECT {FULL_COLS} FROM recordings WHERE id = ?1"), params![id], |r| row_from(r, true))
        .optional()
        .map_err(|e| e.to_string())
}

pub fn exists(db: &EvaDb, id: &str) -> bool {
    db.open_conn()
        .ok()
        .and_then(|c| c.query_row("SELECT 1 FROM recordings WHERE id = ?1", params![id], |_| Ok(())).optional().ok().flatten())
        .is_some()
}

pub fn list_rows(db: &EvaDb, limit: usize, cursor: Option<(&str, &str)>, state: Option<&str>) -> Result<Vec<RecRow>, String> {
    let conn = db.open_conn()?;
    let (cs, ci) = cursor.unwrap_or(("\u{10FFFF}", ""));
    let has_cursor = cursor.is_some() as i64;
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {LIST_COLS} FROM recordings
             WHERE (?1 = 0 OR sort_at < ?2 OR (sort_at = ?2 AND id < ?3)) AND (?4 IS NULL OR state = ?4)
             ORDER BY sort_at DESC, id DESC LIMIT ?5"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![has_cursor, cs, ci, state, limit as i64], |r| row_from(r, false))
        .map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

/// Count per state, plus the most recently updated few (for `/api/overview`).
pub fn state_counts(db: &EvaDb) -> Result<Vec<(String, i64)>, String> {
    let conn = db.open_conn()?;
    let mut stmt = conn.prepare("SELECT state, COUNT(*) FROM recordings GROUP BY state").map_err(|e| e.to_string())?;
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

pub fn recent_rows(db: &EvaDb, limit: usize) -> Result<Vec<RecRow>, String> {
    let conn = db.open_conn()?;
    let mut stmt = conn
        .prepare(&format!("SELECT {LIST_COLS} FROM recordings ORDER BY updated_at DESC, id DESC LIMIT ?1"))
        .map_err(|e| e.to_string())?;
    let rows = stmt.query_map(params![limit as i64], |r| row_from(r, false)).map_err(|e| e.to_string())?;
    Ok(rows.flatten().collect())
}

// ------------------------------------------------------------------------------------------------
// Launch records
// ------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct LaunchRecord {
    pub id: String,
    pub recording_id: String,
    pub kind: String,
    pub target: Value,
    pub proposal_id: Option<String>,
    pub comment: Option<String>,
    pub include: String,
    /// started | done | failed | uncertain
    pub status: String,
    pub thread_id: Option<String>,
    pub dot_id: Option<String>,
    /// chat only: pending | done | failed | skipped
    pub reply_status: Option<String>,
    pub result: Value,
    pub error: Option<String>,
    pub created_at: String,
    pub finished_at: Option<String>,
    #[serde(skip)]
    pub request_key: String,
}

const LAUNCH_COLS: &str = "id, recording_id, kind, target_json, proposal_id, comment, include, status, thread_id, dot_id, reply_status, result_json, error, created_at, finished_at, request_key";

fn launch_from(r: &rusqlite::Row) -> rusqlite::Result<LaunchRecord> {
    let parse = |s: String| serde_json::from_str::<Value>(&s).unwrap_or(Value::Null);
    Ok(LaunchRecord {
        id: r.get(0)?,
        recording_id: r.get(1)?,
        kind: r.get(2)?,
        target: parse(r.get(3)?),
        proposal_id: r.get(4)?,
        comment: r.get(5)?,
        include: r.get(6)?,
        status: r.get(7)?,
        thread_id: r.get(8)?,
        dot_id: r.get(9)?,
        reply_status: r.get(10)?,
        result: parse(r.get(11)?),
        error: r.get(12)?,
        created_at: r.get(13)?,
        finished_at: r.get(14)?,
        request_key: r.get(15)?,
    })
}

pub fn list_launches(db: &EvaDb, recording_id: &str) -> Vec<LaunchRecord> {
    let Ok(conn) = db.open_conn() else { return Vec::new() };
    let Ok(mut stmt) = conn.prepare(&format!(
        "SELECT {LAUNCH_COLS} FROM recording_launches WHERE recording_id = ?1 ORDER BY created_at DESC, id DESC LIMIT 50"
    )) else {
        return Vec::new();
    };
    stmt.query_map(params![recording_id], launch_from).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

pub fn get_launch(db: &EvaDb, id: &str) -> Option<LaunchRecord> {
    let conn = db.open_conn().ok()?;
    conn.query_row(&format!("SELECT {LAUNCH_COLS} FROM recording_launches WHERE id = ?1"), params![id], launch_from)
        .optional()
        .ok()
        .flatten()
}

/// Most recent launch with this request key created at or after `since` (RFC 3339 UTC).
pub fn find_launch_by_key(db: &EvaDb, key: &str, since: &str) -> Option<LaunchRecord> {
    let conn = db.open_conn().ok()?;
    conn.query_row(
        &format!("SELECT {LAUNCH_COLS} FROM recording_launches WHERE request_key = ?1 AND created_at >= ?2 ORDER BY created_at DESC LIMIT 1"),
        params![key, since],
        launch_from,
    )
    .optional()
    .ok()
    .flatten()
}

pub fn insert_launch(db: &EvaDb, l: &LaunchRecord) -> Result<(), String> {
    let conn = db.open_conn()?;
    conn.execute(
        "INSERT INTO recording_launches (id, recording_id, request_key, kind, target_json, proposal_id, comment, include, status, thread_id, dot_id, reply_status, result_json, error, created_at, finished_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
        params![
            l.id, l.recording_id, l.request_key, l.kind, l.target.to_string(), l.proposal_id, l.comment, l.include, l.status,
            l.thread_id, l.dot_id, l.reply_status, l.result.to_string(), l.error, l.created_at, l.finished_at
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn finish_launch(db: &EvaDb, id: &str, status: &str, thread_id: Option<&str>, reply_status: Option<&str>, result: &Value, error: Option<&str>) {
    if let Ok(conn) = db.open_conn() {
        let _ = conn.execute(
            "UPDATE recording_launches SET status = ?2, thread_id = COALESCE(?3, thread_id), reply_status = COALESCE(?4, reply_status),
             result_json = ?5, error = ?6, finished_at = ?7 WHERE id = ?1",
            params![id, status, thread_id, reply_status, result.to_string(), error, now_iso()],
        );
    }
}

pub fn set_reply_status(db: &EvaDb, id: &str, reply_status: &str) {
    if let Ok(conn) = db.open_conn() {
        let _ = conn.execute("UPDATE recording_launches SET reply_status = ?2 WHERE id = ?1", params![id, reply_status]);
    }
}

// ------------------------------------------------------------------------------------------------
// JSON views (the contract the iOS client implements against)
// ------------------------------------------------------------------------------------------------

fn parse_json(s: &Option<String>) -> Value {
    s.as_deref().and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null)
}

pub fn effective(cfg: &RecordingsConfig, row: &RecRow) -> (bool, bool) {
    (row.opt_analyse.unwrap_or(cfg.auto_analyse), row.opt_propose.unwrap_or(cfg.auto_propose))
}

fn languages_view(row: &RecRow) -> Value {
    match parse_json(&row.languages_json) {
        Value::Array(a) => Value::Array(
            a.into_iter()
                .map(|l| {
                    let code = l["code"].as_str().unwrap_or("").to_string();
                    json!({ "code": code, "name": crate::speech::lang_name(&code), "share": l["share"] })
                })
                .collect(),
        ),
        _ => json!([]),
    }
}

fn error_view(row: &RecRow) -> Value {
    match (&row.error_code, &row.error_message) {
        (Some(code), msg) => json!({
            "stage": row.error_stage,
            "code": code,
            "message": msg.clone().unwrap_or_default(),
            "at": row.error_at,
        }),
        _ => Value::Null,
    }
}

fn audio_view(row: &RecRow) -> Value {
    json!({
        "format": row.audio_format,
        "content_type": content_type_for(&row.audio_format),
        "bytes": row.audio_bytes,
        "url": format!("/api/recordings/{}/audio", row.id),
    })
}

fn proposal_count(row: &RecRow) -> Value {
    match parse_json(&row.proposals_json) {
        Value::Array(a) => json!(a.len()),
        _ => Value::Null,
    }
}

/// List item.
pub fn summary_json(cfg: &RecordingsConfig, row: &RecRow) -> Value {
    let (ea, ep) = effective(cfg, row);
    json!({
        "id": row.id,
        "title": row.title,
        "title_is_default": row.title_is_default,
        "recorded_at": row.recorded_at,
        "uploaded_at": row.created_at,
        "updated_at": row.updated_at,
        "ready_at": row.ready_at,
        "duration_s": row.duration_s.or(row.client_duration_s),
        "state": row.state,
        "progress_pct": (row.progress * 100.0).round() as i64,
        "status_text": row.status_text,
        "waiting": row.waiting,
        "error": error_view(row),
        "languages": languages_view(row),
        "preview": row.preview,
        "has_transcript": row.duration_s.is_some(),
        "has_analysis": row.analysis_json.is_some(),
        "proposal_count": proposal_count(row),
        "options": { "analyse": row.opt_analyse, "propose": row.opt_propose, "effective_analyse": ea, "effective_propose": ep },
        "audio": audio_view(row),
    })
}

/// Full detail.
pub fn detail_json(cfg: &RecordingsConfig, row: &RecRow, launches: &[LaunchRecord]) -> Value {
    let mut v = summary_json(cfg, row);
    let transcript = parse_json(&row.transcript_json);
    v["transcript"] = if transcript.is_null() {
        Value::Null
    } else {
        json!({ "text": transcript["text"], "segments": transcript["segments"], "stats": transcript["stats"] })
    };
    v["stages"] = serde_json::from_str::<Value>(&row.stages_json).unwrap_or_else(|_| json!({}));
    v["analysis"] = parse_json(&row.analysis_json);
    v["proposals"] = parse_json(&row.proposals_json);
    v["proposals_info"] = parse_json(&row.proposals_info_json);
    v["launches"] = serde_json::to_value(launches).unwrap_or_else(|_| json!([]));
    v
}

// ------------------------------------------------------------------------------------------------
// Overview addition: counts by state + the most recently updated few.
// ------------------------------------------------------------------------------------------------

pub fn overview_summary(cfg: &EvaConfig, db: &EvaDb) -> Value {
    let rc = &cfg.recordings;
    let counts = state_counts(db).unwrap_or_default();
    let mut by_state = serde_json::Map::new();
    for s in ALL_STATES {
        by_state.insert(s.to_string(), json!(counts.iter().find(|(k, _)| k == s).map(|(_, n)| *n).unwrap_or(0)));
    }
    let total: i64 = counts.iter().map(|(_, n)| n).sum();
    let in_progress: i64 = counts.iter().filter(|(s, _)| s != S_READY && s != S_FAILED).map(|(_, n)| n).sum();
    let recent = recent_rows(db, 5).unwrap_or_default();
    let waiting = recent.iter().find_map(|r| r.waiting.clone());
    json!({
        "enabled": rc.enabled,
        "total": total,
        "in_progress": in_progress,
        "counts": by_state,
        "waiting": waiting,
        "recent": recent.iter().map(|r| json!({
            "id": r.id,
            "title": r.title,
            "state": r.state,
            "progress_pct": (r.progress * 100.0).round() as i64,
            "status_text": r.status_text,
            "has_analysis": r.analysis_json.is_some(),
            "proposal_count": proposal_count(r),
            "error_code": r.error_code,
            "ready_at": r.ready_at,
            "updated_at": r.updated_at,
        })).collect::<Vec<_>>(),
    })
}

// ------------------------------------------------------------------------------------------------
// Pure helpers (unit-tested)
// ------------------------------------------------------------------------------------------------

/// Canonical lowercase hyphenated UUID, or None.
pub fn canonical_id(raw: &str) -> Option<String> {
    uuid::Uuid::parse_str(raw.trim()).ok().map(|u| u.hyphenated().to_string())
}

/// Audio container from the first bytes: (file extension, content type).
pub fn sniff_audio(head: &[u8]) -> Option<(&'static str, &'static str)> {
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return Some(("m4a", "audio/mp4"));
    }
    if head.len() >= 2 && head[0] == 0xFF && head[1] & 0xF0 == 0xF0 && head[1] & 0x06 == 0 {
        return Some(("aac", "audio/aac")); // ADTS: 12-bit sync, layer 00
    }
    if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE" {
        return Some(("wav", "audio/wav"));
    }
    if head.len() >= 4 && &head[0..4] == b"caff" {
        return Some(("caf", "audio/x-caf"));
    }
    if head.len() >= 3 && &head[0..3] == b"ID3" || head.len() >= 2 && head[0] == 0xFF && head[1] & 0xE0 == 0xE0 && head[1] & 0x06 != 0 {
        return Some(("mp3", "audio/mpeg"));
    }
    if head.len() >= 4 && &head[0..4] == b"OggS" {
        return Some(("ogg", "audio/ogg"));
    }
    if head.len() >= 4 && &head[0..4] == b"fLaC" {
        return Some(("flac", "audio/flac"));
    }
    None
}

pub fn content_type_for(format: &str) -> &'static str {
    match format {
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "wav" => "audio/wav",
        "caf" => "audio/x-caf",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        _ => "application/octet-stream",
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ByteRange {
    /// No (usable) Range header: send everything with 200.
    Full,
    /// Inclusive byte range: 206.
    Part(u64, u64),
    /// 416 with `Content-Range: bytes */size`.
    Unsatisfiable,
}

/// Single-range `Range: bytes=…` parsing (RFC 9110). Malformed or multi-range headers are ignored.
pub fn parse_range(header: Option<&str>, size: u64) -> ByteRange {
    let Some(h) = header.map(str::trim) else { return ByteRange::Full };
    let Some(spec) = h.strip_prefix("bytes=") else { return ByteRange::Full };
    if spec.contains(',') {
        return ByteRange::Full;
    }
    let Some((a, b)) = spec.trim().split_once('-') else { return ByteRange::Full };
    let (a, b) = (a.trim(), b.trim());
    if size == 0 {
        return if a.is_empty() && b.is_empty() { ByteRange::Full } else { ByteRange::Unsatisfiable };
    }
    match (a.is_empty(), b.is_empty()) {
        (true, true) => ByteRange::Full,
        (true, false) => match b.parse::<u64>() {
            Ok(0) => ByteRange::Unsatisfiable,
            Ok(n) => ByteRange::Part(size.saturating_sub(n), size - 1),
            Err(_) => ByteRange::Full,
        },
        (false, _) => {
            let Ok(start) = a.parse::<u64>() else { return ByteRange::Full };
            let end = if b.is_empty() {
                size - 1
            } else {
                match b.parse::<u64>() {
                    Ok(e) if e >= start => e.min(size - 1),
                    _ => return ByteRange::Full,
                }
            };
            if start >= size {
                ByteRange::Unsatisfiable
            } else {
                ByteRange::Part(start, end)
            }
        }
    }
}

pub fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// RFC 3339 -> (as given, normalised UTC for sorting).
pub fn parse_time(s: &str) -> Option<(String, String)> {
    let t = chrono::DateTime::parse_from_rfc3339(s.trim()).ok()?;
    Some((t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true), t.with_timezone(&chrono::Utc).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
}

pub fn default_title(recorded_at: Option<&str>) -> String {
    let when = recorded_at
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| chrono::Local::now().format("%Y-%m-%d %H:%M").to_string());
    format!("Recording {when}")
}

pub fn clean_title(s: &str) -> Option<String> {
    let t: String = s.trim().chars().filter(|c| !c.is_control()).take(200).collect();
    (!t.trim().is_empty()).then(|| t.trim().to_string())
}

/// One-line preview: the analysis summary when present, else the transcript start.
pub fn make_preview(summary: Option<&str>, transcript_text: Option<&str>) -> String {
    let src = summary.filter(|s| !s.trim().is_empty()).or(transcript_text).unwrap_or("");
    let line: String = src.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() > 160 {
        format!("{}…", line.chars().take(159).collect::<String>().trim_end())
    } else {
        line
    }
}

// ------------------------------------------------------------------------------------------------
// HTTP API
// ------------------------------------------------------------------------------------------------

#[derive(Clone)]
pub struct NotesState {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
}

pub fn err(status: StatusCode, code: &str, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "error": msg.into(), "code": code }))).into_response()
}

fn owner(ns: &NotesState, headers: &HeaderMap) -> Result<String, Response> {
    // Same Cloudflare Access rule as the other handlers (`check_cf_access` in main.rs).
    let allowed = &ns.cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers.get("cf-access-authenticated-user-email").and_then(|v| v.to_str().ok()).map(str::trim).unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err(err(StatusCode::FORBIDDEN, "forbidden", "Cloudflare Zero Trust Access header missing or email not allowlisted"))
    }
}

fn guard(ns: &NotesState, headers: &HeaderMap) -> Result<String, Response> {
    let actor = owner(ns, headers)?;
    if !ns.cfg.recordings.enabled {
        return Err(err(StatusCode::SERVICE_UNAVAILABLE, "disabled", "Recordings are disabled on this server ([recordings] enabled = false)"));
    }
    Ok(actor)
}

/// Routes, merged into the main router before the bearer layer (so `/api/recordings/*` is protected
/// exactly like every other `/api/*` route).
pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    let limit = cfg.recordings.max_upload_bytes() as usize + 1024 * 1024;
    let ns = NotesState { cfg, db };
    Router::new()
        .route("/api/recordings", get(api_list))
        .route("/api/recordings/catalog", get(crate::notes_launch::api_catalog))
        .route(
            "/api/recordings/{id}",
            put(api_upload).layer(DefaultBodyLimit::max(limit)).get(api_detail).patch(api_update).delete(api_delete),
        )
        .route("/api/recordings/{id}/audio", get(api_audio))
        .route("/api/recordings/{id}/rerun", post(api_rerun))
        .route("/api/recordings/{id}/retry", post(api_retry))
        .route("/api/recordings/{id}/launch", post(crate::notes_launch::api_launch))
        .with_state(ns)
}

// ---- upload -------------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct UploadQuery {
    title: Option<String>,
    recorded_at: Option<String>,
    duration_s: Option<String>,
    analyse: Option<String>,
    propose: Option<String>,
    title_is_default: Option<String>,
}

fn upload_locks() -> &'static Mutex<BTreeSet<String>> {
    static L: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(BTreeSet::new()))
}

/// Holds the per-id upload lock and deletes the partial file unless the upload was committed —
/// also when the client disconnects and axum drops the handler future mid-stream.
struct UploadGuard {
    id: String,
    part: Option<PathBuf>,
    dir: PathBuf,
}

impl Drop for UploadGuard {
    fn drop(&mut self) {
        if let Some(p) = self.part.take() {
            let _ = std::fs::remove_file(&p);
            let _ = std::fs::remove_dir(&self.dir); // only succeeds when empty
        }
        if let Ok(mut l) = upload_locks().lock() {
            l.remove(&self.id);
        }
    }
}

struct UploadMeta {
    title: String,
    title_is_default: bool,
    recorded_at: Option<String>,
    sort_at: String,
    client_duration_s: Option<f64>,
    opt_analyse: Option<bool>,
    opt_propose: Option<bool>,
}

fn upload_meta(q: &UploadQuery) -> Result<UploadMeta, Response> {
    let bad = |m: &str| err(StatusCode::BAD_REQUEST, "bad_request", m);
    let (recorded_at, sort_at) = match q.recorded_at.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => {
            let (given, utc) = parse_time(s).ok_or_else(|| bad("recorded_at must be RFC 3339, e.g. 2026-12-03T14:05:00+01:00"))?;
            (Some(given), utc)
        }
        None => (None, now_iso()),
    };
    let client_duration_s = match q.duration_s.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s) => Some(s.trim().parse::<f64>().ok().filter(|d| d.is_finite() && *d >= 0.0).ok_or_else(|| bad("duration_s must be a non-negative number of seconds"))?),
        None => None,
    };
    let opt = |v: &Option<String>, name: &str| -> Result<Option<bool>, Response> {
        match v.as_deref().filter(|s| !s.trim().is_empty()) {
            None => Ok(None),
            Some(s) => parse_bool(s).map(Some).ok_or_else(|| bad(&format!("{name} must be true or false"))),
        }
    };
    let title = q.title.as_deref().and_then(clean_title);
    let title_is_default = match opt(&q.title_is_default, "title_is_default")? {
        Some(b) => b || title.is_none(),
        None => title.is_none(),
    };
    Ok(UploadMeta {
        title: title.unwrap_or_else(|| default_title(recorded_at.as_deref())),
        title_is_default,
        recorded_at,
        sort_at,
        client_duration_s,
        opt_analyse: opt(&q.analyse, "analyse")?,
        opt_propose: opt(&q.propose, "propose")?,
    })
}

async fn drain(body: Body, max: u64) -> u64 {
    use futures_util::StreamExt;
    let mut s = body.into_data_stream();
    let mut n = 0u64;
    while let Some(Ok(c)) = s.next().await {
        n += c.len() as u64;
        if n > max {
            break;
        }
    }
    n
}

pub async fn api_upload(
    State(ns): State<NotesState>,
    headers: HeaderMap,
    Path(raw_id): Path<String>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> Response {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;

    let actor = match guard(&ns, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let Some(id) = canonical_id(&raw_id) else {
        return err(StatusCode::BAD_REQUEST, "invalid_id", "Recording id must be a UUID generated by the client");
    };
    let meta = match upload_meta(&q) {
        Ok(m) => m,
        Err(e) => return e,
    };
    let max = ns.cfg.recordings.max_upload_bytes();
    let declared: Option<u64> = headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse().ok());
    if declared.is_some_and(|n| n > max) {
        return err(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("Recording is larger than the {} MiB limit", ns.cfg.recordings.max_upload_mb));
    }

    // Idempotency: the same id again never creates a second recording.
    if let Ok(Some(row)) = get_row(&ns.db, &id) {
        drain(body, max).await;
        let v = json!({ "recording": summary_json(&ns.cfg.recordings, &row), "duplicate": true });
        return (StatusCode::OK, Json(v)).into_response();
    }
    {
        let mut locks = upload_locks().lock().unwrap_or_else(|p| p.into_inner());
        if !locks.insert(id.clone()) {
            return ([(header::RETRY_AFTER, "5")], err(StatusCode::CONFLICT, "upload_in_progress", "An upload for this recording is already in progress; retry shortly")).into_response();
        }
    }
    let dir = ns.cfg.recordings.storage_root().join(&id);
    let mut g = UploadGuard { id: id.clone(), part: None, dir: dir.clone() };
    if let Err(e) = tokio::fs::create_dir_all(&dir).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", format!("Could not create storage directory: {e}"));
    }
    let part = dir.join(format!("upload-{}.part", uuid::Uuid::new_v4().simple()));
    g.part = Some(part.clone());
    let mut file = match tokio::fs::File::create(&part).await {
        Ok(f) => f,
        Err(e) => return err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", format!("Could not create file: {e}")),
    };
    let mut stream = body.into_data_stream();
    let mut written: u64 = 0;
    let mut head: Vec<u8> = Vec::with_capacity(16);
    while let Some(chunk) = stream.next().await {
        let chunk: Bytes = match chunk {
            Ok(c) => c,
            Err(e) => return err(StatusCode::BAD_REQUEST, "upload_interrupted", format!("Upload interrupted: {e}; retry with the same id")),
        };
        written += chunk.len() as u64;
        if written > max {
            return err(StatusCode::PAYLOAD_TOO_LARGE, "too_large", format!("Recording is larger than the {} MiB limit", ns.cfg.recordings.max_upload_mb));
        }
        if head.len() < 16 {
            head.extend_from_slice(&chunk[..chunk.len().min(16 - head.len())]);
        }
        if let Err(e) = file.write_all(&chunk).await {
            let full = e.raw_os_error() == Some(28);
            return err(
                if full { StatusCode::INSUFFICIENT_STORAGE } else { StatusCode::INTERNAL_SERVER_ERROR },
                "storage_error",
                format!("Could not write the recording: {e}"),
            );
        }
    }
    if written == 0 {
        return err(StatusCode::BAD_REQUEST, "empty_body", "The request body must be the audio file");
    }
    if declared.is_some_and(|n| n != written) {
        return err(StatusCode::BAD_REQUEST, "upload_interrupted", format!("Received {written} of {} bytes; retry with the same id", declared.unwrap_or(0)));
    }
    if let Err(e) = file.sync_all().await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", format!("Could not flush the recording: {e}"));
    }
    drop(file);
    let Some((ext, _ct)) = sniff_audio(&head) else {
        return err(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_format", "Not a recognised audio file (expected AAC in .m4a or raw ADTS .aac; WAV/CAF/MP3 also accepted)");
    };
    let audio_file = format!("audio.{ext}");
    if let Err(e) = tokio::fs::rename(&part, dir.join(&audio_file)).await {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", format!("Could not store the recording: {e}"));
    }
    g.part = None; // committed: the file stays even if the response never reaches the client
    let now = now_iso();
    let row = RecRow {
        id: id.clone(),
        title: meta.title,
        title_is_default: meta.title_is_default,
        recorded_at: meta.recorded_at,
        sort_at: meta.sort_at,
        client_duration_s: meta.client_duration_s,
        audio_file,
        audio_format: ext.to_string(),
        audio_bytes: written as i64,
        opt_analyse: meta.opt_analyse,
        opt_propose: meta.opt_propose,
        state: S_UPLOADED.into(),
        status_text: "Queued for transcription".into(),
        stages_json: "{}".into(),
        created_at: now.clone(),
        updated_at: now,
        ..Default::default()
    };
    if let Err(e) = insert_row(&ns.db, &row) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", format!("Could not save the recording: {e}"));
    }
    drop(g);
    ns.db.append_audit(&actor, "recording_upload", &format!("id={id} bytes={written} format={ext}"));
    crate::notes_pipeline::wake();
    let row = get_row(&ns.db, &id).ok().flatten().unwrap_or(row);
    (StatusCode::CREATED, Json(json!({ "recording": summary_json(&ns.cfg.recordings, &row), "duplicate": false }))).into_response()
}

fn insert_row(db: &EvaDb, r: &RecRow) -> Result<(), String> {
    let conn = db.open_conn()?;
    conn.execute(
        "INSERT OR IGNORE INTO recordings (id, title, title_is_default, recorded_at, sort_at, client_duration_s, audio_file, audio_format, audio_bytes,
            opt_analyse, opt_propose, state, progress, status_text, stages_json, created_at, updated_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,0,?13,?14,?15,?16)",
        params![
            r.id, r.title, r.title_is_default as i64, r.recorded_at, r.sort_at, r.client_duration_s, r.audio_file, r.audio_format, r.audio_bytes,
            r.opt_analyse.map(|b| b as i64), r.opt_propose.map(|b| b as i64), r.state, r.status_text, r.stages_json, r.created_at, r.updated_at
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

// ---- list / detail ------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct ListQuery {
    limit: Option<usize>,
    cursor: Option<String>,
    state: Option<String>,
}

pub async fn api_list(State(ns): State<NotesState>, headers: HeaderMap, Query(q): Query<ListQuery>) -> Response {
    if let Err(e) = guard(&ns, &headers) {
        return e;
    }
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let state = q.state.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(s) = state {
        if !ALL_STATES.contains(&s) {
            return err(StatusCode::BAD_REQUEST, "bad_request", format!("Unknown state `{s}`"));
        }
    }
    let cursor = q.cursor.as_deref().and_then(|c| c.split_once('|'));
    match list_rows(&ns.db, limit + 1, cursor, state) {
        Ok(mut rows) => {
            let more = rows.len() > limit;
            rows.truncate(limit);
            let next = more.then(|| rows.last().map(|r| format!("{}|{}", r.sort_at, r.id))).flatten();
            Json(json!({
                "recordings": rows.iter().map(|r| summary_json(&ns.cfg.recordings, r)).collect::<Vec<_>>(),
                "next_cursor": next,
            }))
            .into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e),
    }
}

fn load(ns: &NotesState, raw_id: &str) -> Result<RecRow, Response> {
    let id = canonical_id(raw_id).ok_or_else(|| err(StatusCode::BAD_REQUEST, "invalid_id", "Recording id must be a UUID"))?;
    match get_row(&ns.db, &id) {
        Ok(Some(r)) => Ok(r),
        Ok(None) => Err(err(StatusCode::NOT_FOUND, "not_found", "Recording not found")),
        Err(e) => Err(err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e)),
    }
}

pub async fn api_detail(State(ns): State<NotesState>, headers: HeaderMap, Path(raw_id): Path<String>) -> Response {
    if let Err(e) = guard(&ns, &headers) {
        return e;
    }
    match load(&ns, &raw_id) {
        Ok(row) => {
            let launches = list_launches(&ns.db, &row.id);
            Json(json!({ "recording": detail_json(&ns.cfg.recordings, &row, &launches) })).into_response()
        }
        Err(e) => e,
    }
}

// ---- audio download with Range ------------------------------------------------------------------

pub fn note_dir(cfg: &RecordingsConfig, id: &str) -> PathBuf {
    cfg.storage_root().join(id)
}

pub async fn api_audio(State(ns): State<NotesState>, headers: HeaderMap, Path(raw_id): Path<String>) -> Response {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    if let Err(e) = guard(&ns, &headers) {
        return e;
    }
    let row = match load(&ns, &raw_id) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let path = note_dir(&ns.cfg.recordings, &row.id).join(&row.audio_file);
    let mut file = match tokio::fs::File::open(&path).await {
        Ok(f) => f,
        Err(e) => return err(StatusCode::NOT_FOUND, "audio_missing", format!("Audio file missing on the server: {e}")),
    };
    let size = file.metadata().await.map(|m| m.len()).unwrap_or(0);
    let ct = content_type_for(&row.audio_format);
    let etag = format!("\"{}-{}\"", row.id.split('-').next().unwrap_or(""), size);
    let range = parse_range(headers.get(header::RANGE).and_then(|v| v.to_str().ok()), size);
    // If-Range with a different validator: send the whole file.
    let range = match headers.get(header::IF_RANGE).and_then(|v| v.to_str().ok()) {
        Some(v) if v.trim() != etag => ByteRange::Full,
        _ => range,
    };
    let (status, start, len) = match range {
        ByteRange::Full => (StatusCode::OK, 0, size),
        ByteRange::Part(a, b) => (StatusCode::PARTIAL_CONTENT, a, b - a + 1),
        ByteRange::Unsatisfiable => {
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                [(header::CONTENT_RANGE, format!("bytes */{size}")), (header::ACCEPT_RANGES, "bytes".to_string())],
            )
                .into_response();
        }
    };
    if start > 0 && file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", "seek failed");
    }
    let reader = file.take(len);
    let stream = futures_util::stream::unfold(reader, |mut r| async move {
        let mut buf = vec![0u8; 64 * 1024];
        match r.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok::<Bytes, std::io::Error>(Bytes::from(buf)), r))
            }
            Err(e) => Some((Err(e), r)),
        }
    });
    let mut resp = Response::new(Body::from_stream(stream));
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    if let Ok(v) = HeaderValue::from_str(&format!("inline; filename=\"recording-{}.{}\"", &row.id[..8], row.audio_format)) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    if status == StatusCode::PARTIAL_CONTENT {
        if let Ok(v) = HeaderValue::from_str(&format!("bytes {}-{}/{}", start, start + len - 1, size)) {
            h.insert(header::CONTENT_RANGE, v);
        }
    }
    resp
}

// ---- update (rename / options) ------------------------------------------------------------------

pub async fn api_update(State(ns): State<NotesState>, headers: HeaderMap, Path(raw_id): Path<String>, Json(body): Json<Value>) -> Response {
    let actor = match guard(&ns, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let row = match load(&ns, &raw_id) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let Some(obj) = body.as_object() else {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Body must be a JSON object");
    };
    let mut title: Option<String> = None;
    if let Some(t) = obj.get("title") {
        match t.as_str().and_then(clean_title) {
            Some(t) => title = Some(t),
            None => return err(StatusCode::BAD_REQUEST, "bad_request", "title must be a non-empty string (max 200 characters)"),
        }
    }
    // Present + null = follow the server default again; absent = unchanged.
    let opt = |k: &str| -> Result<Option<Option<bool>>, Response> {
        match obj.get(k) {
            None => Ok(None),
            Some(Value::Null) => Ok(Some(None)),
            Some(Value::Bool(b)) => Ok(Some(Some(*b))),
            Some(_) => Err(err(StatusCode::BAD_REQUEST, "bad_request", format!("{k} must be true, false or null"))),
        }
    };
    let (analyse, propose) = match (opt("analyse"), opt("propose")) {
        (Ok(a), Ok(p)) => (a, p),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    if title.is_none() && analyse.is_none() && propose.is_none() {
        return err(StatusCode::BAD_REQUEST, "bad_request", "Nothing to update (title, analyse, propose)");
    }
    let new_analyse = analyse.unwrap_or(row.opt_analyse);
    let new_propose = propose.unwrap_or(row.opt_propose);
    let mut next = row.clone();
    next.opt_analyse = new_analyse;
    next.opt_propose = new_propose;
    let (ea, ep) = effective(&ns.cfg.recordings, &next);
    // Turning a stage on for a finished recording that never ran it queues just that work.
    let requeue = if row.state == S_READY && row.duration_s.is_some() {
        if ea && row.analysis_json.is_none() && !row.preview.is_empty() {
            Some(S_TRANSCRIBED)
        } else if ep && row.proposals_json.is_none() && !row.preview.is_empty() {
            Some(if row.analysis_json.is_some() || !ea { S_ANALYSED } else { S_TRANSCRIBED })
        } else {
            None
        }
    } else {
        None
    };
    let res = db_update(&ns.db, |conn| {
        conn.execute(
            "UPDATE recordings SET title = COALESCE(?2, title), title_is_default = CASE WHEN ?2 IS NULL THEN title_is_default ELSE 0 END,
               opt_analyse = ?3, opt_propose = ?4, updated_at = ?5,
               state = COALESCE(?6, state), status_text = CASE WHEN ?6 IS NULL THEN status_text ELSE 'Queued' END
             WHERE id = ?1",
            params![row.id, title, new_analyse.map(|b| b as i64), new_propose.map(|b| b as i64), now_iso(), requeue],
        )
    });
    if let Err(e) = res {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e);
    }
    ns.db.append_audit(&actor, "recording_update", &format!("id={} title={:?} analyse={new_analyse:?} propose={new_propose:?} requeue={requeue:?}", row.id, title));
    if requeue.is_some() {
        crate::notes_pipeline::wake();
    }
    let row = get_row(&ns.db, &row.id).ok().flatten().unwrap_or(row);
    let launches = list_launches(&ns.db, &row.id);
    Json(json!({ "recording": detail_json(&ns.cfg.recordings, &row, &launches) })).into_response()
}

pub fn db_update<F: FnOnce(&Connection) -> rusqlite::Result<usize>>(db: &EvaDb, f: F) -> Result<usize, String> {
    let conn = db.open_conn()?;
    f(&conn).map_err(|e| e.to_string())
}

// ---- delete -------------------------------------------------------------------------------------

pub fn delete_recording(cfg: &RecordingsConfig, db: &EvaDb, id: &str) -> Result<bool, String> {
    let n = db_update(db, |c| {
        let n = c.execute("DELETE FROM recordings WHERE id = ?1", params![id])?;
        c.execute("DELETE FROM recording_launches WHERE recording_id = ?1", params![id])?;
        Ok(n)
    })?;
    let dir = note_dir(cfg, id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| format!("removed from the library but files remain at {}: {e}", dir.display()))?;
    }
    Ok(n > 0)
}

pub async fn api_delete(State(ns): State<NotesState>, headers: HeaderMap, Path(raw_id): Path<String>) -> Response {
    let actor = match guard(&ns, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let row = match load(&ns, &raw_id) {
        Ok(r) => r,
        Err(e) => return e,
    };
    match delete_recording(&ns.cfg.recordings, &ns.db, &row.id) {
        Ok(_) => {
            ns.db.append_audit(&actor, "recording_delete", &format!("id={} title={}", row.id, row.title));
            Json(json!({ "deleted": true, "id": row.id })).into_response()
        }
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, "storage_error", e),
    }
}

// ---- rerun / retry ------------------------------------------------------------------------------

#[derive(Deserialize, Default)]
pub struct RerunInput {
    #[serde(default)]
    stage: Option<String>,
}

pub async fn api_rerun(State(ns): State<NotesState>, headers: HeaderMap, Path(raw_id): Path<String>, body: Option<Json<RerunInput>>) -> Response {
    let stage = body.and_then(|Json(b)| b.stage);
    rerun(ns, headers, raw_id, stage).await
}

pub async fn api_retry(State(ns): State<NotesState>, headers: HeaderMap, Path(raw_id): Path<String>) -> Response {
    rerun(ns, headers, raw_id, None).await
}

async fn rerun(ns: NotesState, headers: HeaderMap, raw_id: String, stage: Option<String>) -> Response {
    let actor = match guard(&ns, &headers) {
        Ok(a) => a,
        Err(e) => return e,
    };
    let row = match load(&ns, &raw_id) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let stage = match stage.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None if row.state == S_FAILED => row.error_stage.clone().unwrap_or_else(|| "transcribe".into()),
        None => return err(StatusCode::CONFLICT, "not_failed", "Nothing to retry: the recording has not failed (pass a stage to re-run one)"),
    };
    match crate::notes_pipeline::requeue_stage(&ns.cfg.recordings, &ns.db, &row, &stage) {
        Ok(new_state) => {
            ns.db.append_audit(&actor, "recording_rerun", &format!("id={} stage={stage} -> {new_state}", row.id));
            crate::notes_pipeline::wake();
            let row = get_row(&ns.db, &row.id).ok().flatten().unwrap_or(row);
            let launches = list_launches(&ns.db, &row.id);
            Json(json!({ "recording": detail_json(&ns.cfg.recordings, &row, &launches) })).into_response()
        }
        Err((code, msg)) => err(if code == "bad_stage" { StatusCode::BAD_REQUEST } else { StatusCode::CONFLICT }, code, msg),
    }
}

/// Remove `*.part` leftovers (crash mid-upload) and directories with no recording row.
pub fn sweep_storage(cfg: &RecordingsConfig, db: &EvaDb) -> usize {
    let root = cfg.storage_root();
    let Ok(entries) = std::fs::read_dir(&root) else { return 0 };
    let mut removed = 0;
    for e in entries.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if let Ok(files) = std::fs::read_dir(&p) {
            for f in files.flatten() {
                if f.file_name().to_string_lossy().ends_with(".part") && std::fs::remove_file(f.path()).is_ok() {
                    removed += 1;
                }
            }
        }
        if canonical_id(&name).is_some() && !exists(db, &name) && !has_audio(&p) {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
    removed
}

fn has_audio(dir: &FsPath) -> bool {
    std::fs::read_dir(dir).map(|it| it.flatten().any(|f| f.file_name().to_string_lossy().starts_with("audio."))).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_parsing() {
        assert_eq!(parse_range(None, 100), ByteRange::Full);
        assert_eq!(parse_range(Some("bytes=0-0"), 100), ByteRange::Part(0, 0));
        assert_eq!(parse_range(Some("bytes=10-19"), 100), ByteRange::Part(10, 19));
        assert_eq!(parse_range(Some("bytes=90-"), 100), ByteRange::Part(90, 99));
        assert_eq!(parse_range(Some("bytes=-10"), 100), ByteRange::Part(90, 99));
        assert_eq!(parse_range(Some("bytes=-500"), 100), ByteRange::Part(0, 99));
        assert_eq!(parse_range(Some("bytes=50-1000"), 100), ByteRange::Part(50, 99));
        assert_eq!(parse_range(Some("bytes=100-"), 100), ByteRange::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-0"), 100), ByteRange::Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=0-"), 0), ByteRange::Unsatisfiable);
        // malformed / unsupported -> ignored (whole file)
        for h in ["items=0-1", "bytes=5-1", "bytes=a-b", "bytes=0-1,5-6", "bytes=-"] {
            assert_eq!(parse_range(Some(h), 100), ByteRange::Full, "{h}");
        }
    }

    #[test]
    fn audio_sniffing() {
        assert_eq!(sniff_audio(b"\0\0\0\x20ftypM4A \0\0\0\0").map(|x| x.0), Some("m4a"));
        assert_eq!(sniff_audio(&[0xFF, 0xF1, 0x50, 0x80]).map(|x| x.0), Some("aac"));
        assert_eq!(sniff_audio(&[0xFF, 0xF9, 0x50, 0x80]).map(|x| x.0), Some("aac"));
        assert_eq!(sniff_audio(b"RIFF\0\0\0\0WAVEfmt ").map(|x| x.0), Some("wav"));
        assert_eq!(sniff_audio(b"caff\0\x01\0\0").map(|x| x.0), Some("caf"));
        assert_eq!(sniff_audio(b"ID3\x04\0\0").map(|x| x.0), Some("mp3"));
        assert_eq!(sniff_audio(&[0xFF, 0xFB, 0x90, 0x00]).map(|x| x.0), Some("mp3"));
        assert_eq!(sniff_audio(b"<html>hello</html>"), None);
        assert_eq!(sniff_audio(b""), None);
        assert_eq!(content_type_for("m4a"), "audio/mp4");
    }

    #[test]
    fn ids_titles_times() {
        assert_eq!(canonical_id("6F9619FF-8B86-D011-B42D-00C04FC964FF").as_deref(), Some("6f9619ff-8b86-d011-b42d-00c04fc964ff"));
        assert!(canonical_id("../etc/passwd").is_none());
        assert!(canonical_id("").is_none());
        assert_eq!(parse_time("2026-12-03T14:05:00.123+01:00").unwrap().1, "2026-12-03T13:05:00Z");
        assert!(parse_time("yesterday").is_none());
        assert_eq!(default_title(Some("2026-12-03T14:05:00+01:00")), "Recording 2026-12-03 14:05");
        assert_eq!(clean_title("  Team sync\n "), Some("Team sync".into()));
        assert_eq!(clean_title("   "), None);
        assert_eq!(parse_bool("TRUE"), Some(true));
        assert_eq!(parse_bool("0"), Some(false));
        assert_eq!(parse_bool("maybe"), None);
        assert_eq!(make_preview(None, Some("Hej  allihop\nvälkomna")), "Hej allihop välkomna");
        assert_eq!(make_preview(Some("Summary first."), Some("text")), "Summary first.");
        assert!(make_preview(None, Some(&"ord ".repeat(100))).ends_with('…'));
    }

    fn temp_db() -> (EvaDb, PathBuf) {
        let dir = std::env::temp_dir().join(format!("eva-notes-test-{}", uuid::Uuid::new_v4().simple()));
        (EvaDb::open(dir.join("eva.db")).unwrap(), dir)
    }

    fn sample_row(id: &str, sort_at: &str) -> RecRow {
        RecRow {
            id: id.into(),
            title: "T".into(),
            title_is_default: true,
            sort_at: sort_at.into(),
            audio_file: "audio.m4a".into(),
            audio_format: "m4a".into(),
            audio_bytes: 10,
            state: S_UPLOADED.into(),
            stages_json: "{}".into(),
            created_at: sort_at.into(),
            updated_at: sort_at.into(),
            ..Default::default()
        }
    }

    #[test]
    fn idempotent_insert_list_paging_and_overview() {
        let (db, dir) = temp_db();
        let a = "00000000-0000-4000-8000-000000000001";
        let b = "00000000-0000-4000-8000-000000000002";
        let c = "00000000-0000-4000-8000-000000000003";
        insert_row(&db, &sample_row(a, "2026-12-01T10:00:00Z")).unwrap();
        insert_row(&db, &sample_row(b, "2026-12-02T10:00:00Z")).unwrap();
        insert_row(&db, &sample_row(c, "2026-12-02T10:00:00Z")).unwrap();
        // the same id again: ignored, no duplicate
        let mut dup = sample_row(a, "2026-12-09T10:00:00Z");
        dup.title = "other".into();
        insert_row(&db, &dup).unwrap();
        assert_eq!(state_counts(&db).unwrap(), vec![(S_UPLOADED.to_string(), 3)]);
        assert_eq!(get_row(&db, a).unwrap().unwrap().title, "T");
        // newest first, ties broken by id desc, cursor paging
        let p1 = list_rows(&db, 2, None, None).unwrap();
        assert_eq!(p1.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), [c, b]);
        let last = p1.last().unwrap();
        let p2 = list_rows(&db, 2, Some((&last.sort_at, &last.id)), None).unwrap();
        assert_eq!(p2.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), [a]);
        assert!(list_rows(&db, 5, None, Some(S_READY)).unwrap().is_empty());
        let cfg = EvaConfig::default();
        let o = overview_summary(&cfg, &db);
        assert_eq!(o["total"], 3);
        assert_eq!(o["counts"]["uploaded"], 3);
        assert_eq!(o["counts"]["ready"], 0);
        assert_eq!(o["recent"].as_array().unwrap().len(), 3);
        let s = summary_json(&cfg.recordings, &get_row(&db, a).unwrap().unwrap());
        assert_eq!(s["options"]["effective_analyse"], true);
        assert_eq!(s["options"]["effective_propose"], false);
        assert_eq!(s["audio"]["url"], format!("/api/recordings/{a}/audio"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn config_defaults_when_section_absent_or_partial() {
        let c: EvaConfig = toml::from_str("[server]\nbind = \"127.0.0.1:1\"\n").unwrap();
        assert!(c.recordings.enabled && c.recordings.auto_analyse && !c.recordings.auto_propose);
        assert_eq!(c.recordings.speech_url, "http://127.0.0.1:4330");
        assert_eq!(c.recordings.retention_days, 0);
        let c: EvaConfig = toml::from_str("[recordings]\nauto_propose = true\nmax_upload_mb = 10\n").unwrap();
        assert!(c.recordings.auto_propose && c.recordings.auto_analyse);
        assert_eq!(c.recordings.max_upload_bytes(), 10 * 1024 * 1024);
    }
}

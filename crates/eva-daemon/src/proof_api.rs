#![forbid(unsafe_code)]
//! Proof Ledger API (`GET /api/local/proofs`, `POST /api/local/proofs`).
//!
//! Stores verification proof entries bound to `candidate_sha` in SQLite (`proofs` table) and
//! auto-discovers recent Workbench `proof.json` bundles (schema v1) from
//! `<WB_ARTIFACTS_DIR or ~/.workbench-cli/artifacts>/<run_id>/proof.json`.
//!
//! Security & honesty guarantees:
//! - Status is strictly `verified | unproven | failed` (unknown values default to `unproven`,
//!   never falsely promoted to `verified`).
//! - Artifact links are strictly validated against traversal, secret filenames, and active
//!   HTML/script file types, and are always served through `/api/files/artifact?path=...`.
//! - All routes sit behind `require_api_bearer` and enforce `check_owner`.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::get;
use axum::Router;
use chrono::{TimeZone, Utc};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::artifacts_api::artifact_url_for_path;
use crate::config::{expand_tilde, home_dir, EvaConfig};
use crate::db::{now_iso, EvaDb};

const DEFAULT_LIST_LIMIT: usize = 50;
const MAX_LIST_LIMIT: usize = 200;
const MAX_PROOF_JSON_BYTES: u64 = 2 * 1024 * 1024;

const SAFE_IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];
const SAFE_DATA_EXTS: &[&str] = &["json", "txt", "md", "log", "csv", "pdf"];

/// Initialize the `proofs` ledger table and indexes in `eva.db`.
pub fn init_schema(conn: &Connection) -> Result<(), String> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS proofs (
            id TEXT PRIMARY KEY,
            run_id TEXT NOT NULL DEFAULT '',
            session_id TEXT NOT NULL DEFAULT '',
            stage TEXT NOT NULL DEFAULT 'proof_verify',
            status TEXT NOT NULL,
            candidate_sha TEXT NOT NULL,
            summary TEXT NOT NULL DEFAULT '',
            proof_json TEXT NOT NULL DEFAULT '{}',
            artifact_paths_json TEXT NOT NULL DEFAULT '[]',
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_proofs_run_id ON proofs(run_id, created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_proofs_session_id ON proofs(session_id, created_at DESC);
        CREATE INDEX IF NOT EXISTS idx_proofs_created_at ON proofs(created_at DESC);",
    )
    .map_err(|e| format!("Failed initializing proofs schema: {e}"))?;
    Ok(())
}

/// Safe artifact reference attached to a proof ledger entry.
/// Always served via `/api/files/artifact?path=...`; never active HTML.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofArtifactRef {
    pub path: String,
    pub url: String,
    pub file_name: String,
    pub is_image: bool,
}

/// Canonical proof entry returned by `GET /api/local/proofs` and `POST /api/local/proofs`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofEntry {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub stage: String,
    pub status: String,
    pub candidate_sha: String,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command_checks: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runtime_artifacts: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_verifier: Option<Value>,
    pub proof: Value,
    pub artifact_paths: Vec<String>,
    pub artifacts: Vec<ProofArtifactRef>,
    pub source: String,
    pub created_at: String,
}

fn extract_proof_highlights(proof: &Value) -> (Vec<String>, Vec<Value>, Vec<Value>, Option<Value>) {
    let reasons = proof
        .get("reasons")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let command_checks = proof
        .get("command_checks")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let runtime_artifacts = proof
        .get("runtime_artifacts")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|item| {
                    let mut cloned = item.clone();
                    if let Some(obj) = cloned.as_object_mut() {
                        if let Some(raw_sp) = obj
                            .get("screenshot_path")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                        {
                            if let Some(aref) = build_safe_artifact_ref(&raw_sp) {
                                obj.insert("screenshot_path".to_string(), json!(aref.path));
                                obj.insert("artifact_url".to_string(), json!(aref.url));
                            } else {
                                obj.remove("screenshot_path");
                            }
                        }
                    }
                    cloned
                })
                .collect()
        })
        .unwrap_or_default();
    let fresh_verifier = proof
        .get("fresh_verifier")
        .filter(|v| !v.is_null())
        .cloned();
    (reasons, command_checks, runtime_artifacts, fresh_verifier)
}

/// Request body for `POST /api/local/proofs`.
#[derive(Debug, Deserialize)]
pub struct CreateProofRequest {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub stage: Option<String>,
    pub status: String,
    pub candidate_sha: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub proof: Option<Value>,
    #[serde(default)]
    pub proof_json: Option<Value>,
    #[serde(default)]
    pub artifact_paths: Vec<String>,
}

/// Query parameters for `GET /api/local/proofs`.
#[derive(Debug, Default, Deserialize)]
pub struct ListProofsQuery {
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Shared state for Proof Ledger routes.
#[derive(Clone)]
pub struct ProofApiState {
    pub cfg: Arc<EvaConfig>,
    pub db: EvaDb,
    /// Optional override for `<wb_artifacts_dir>` in hermetic tests.
    pub wb_artifacts_dir_override: Option<PathBuf>,
}

impl ProofApiState {
    pub fn new(cfg: Arc<EvaConfig>, db: EvaDb) -> Self {
        Self {
            cfg,
            db,
            wb_artifacts_dir_override: None,
        }
    }

    #[cfg(test)]
    pub fn with_artifacts_dir(cfg: Arc<EvaConfig>, db: EvaDb, artifacts_dir: PathBuf) -> Self {
        Self {
            cfg,
            db,
            wb_artifacts_dir_override: Some(artifacts_dir),
        }
    }

    fn effective_artifacts_dir(&self) -> PathBuf {
        self.wb_artifacts_dir_override
            .clone()
            .unwrap_or_else(default_wb_artifacts_dir)
    }
}

/// Resolve Workbench's artifacts directory (`$WB_ARTIFACTS_DIR` or `~/.workbench-cli/artifacts`).
pub fn default_wb_artifacts_dir() -> PathBuf {
    if let Ok(raw) = std::env::var("WB_ARTIFACTS_DIR") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return expand_tilde(trimmed);
        }
    }
    home_dir().join(".workbench-cli").join("artifacts")
}

/// Parse a strict proof status (`verified | unproven | failed`).
pub fn parse_proof_status(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "verified" => Some("verified"),
        "unproven" => Some("unproven"),
        "failed" => Some("failed"),
        _ => None,
    }
}

/// Normalize a status read from an external `proof.json` file (unknown values stay `"unproven"`).
fn normalize_discovered_status(raw: Option<&str>) -> &'static str {
    raw.and_then(parse_proof_status).unwrap_or("unproven")
}

fn is_valid_id_token(s: &str, max_len: usize) -> bool {
    !s.is_empty()
        && s.len() <= max_len
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':'))
        && !s.contains("..")
}

fn is_valid_candidate_sha(raw: &str) -> bool {
    let s = raw.trim();
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !s.contains("..")
}

fn is_denied_secret_filename(file_name: &str) -> bool {
    let low = file_name.trim().to_ascii_lowercase();
    if low.is_empty() || low.starts_with('.') {
        return true;
    }
    if matches!(
        low.as_str(),
        "secrets.env"
            | "auth.json"
            | "plugin-secrets.json"
            | "credentials.json"
            | "application_default_credentials.json"
    ) {
        return true;
    }
    low.ends_with(".env")
        || low.ends_with(".pem")
        || low.ends_with(".key")
        || low.ends_with(".p12")
        || low.ends_with(".pfx")
        || low.starts_with("id_rsa")
        || low.starts_with("id_ed25519")
}

/// Validate one artifact path and convert it into a safe [`ProofArtifactRef`] backed by
/// `/api/files/artifact?path=...`. Rejects traversal, URLs, secret files, and active HTML/scripts.
pub fn build_safe_artifact_ref(raw_path: &str) -> Option<ProofArtifactRef> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || trimmed.contains('\0')
        || trimmed.chars().any(|c| c.is_control())
    {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("file://")
    {
        return None;
    }
    if trimmed.split(['/', '\\']).any(|seg| seg == "..") {
        return None;
    }
    let path = Path::new(trimmed);
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    let file_name = path.file_name()?.to_str()?.trim();
    if is_denied_secret_filename(file_name) {
        return None;
    }
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())?
        .to_ascii_lowercase();
    let is_image = SAFE_IMAGE_EXTS.contains(&ext.as_str());
    let is_safe_data = SAFE_DATA_EXTS.contains(&ext.as_str());
    if !is_image && !is_safe_data {
        // Strictly refuses `.html`, `.htm`, `.xhtml`, `.svg`, `.js`, executables, etc.
        return None;
    }
    Some(ProofArtifactRef {
        path: trimmed.to_string(),
        url: artifact_url_for_path(path),
        file_name: file_name.to_string(),
        is_image,
    })
}

fn sanitize_artifact_paths(paths: &[String]) -> (Vec<String>, Vec<ProofArtifactRef>) {
    let mut seen = BTreeSet::new();
    let mut clean_paths = Vec::new();
    let mut refs = Vec::new();
    for raw in paths {
        if let Some(aref) = build_safe_artifact_ref(raw) {
            if seen.insert(aref.path.clone()) {
                clean_paths.push(aref.path.clone());
                refs.push(aref);
            }
        }
    }
    (clean_paths, refs)
}

fn system_time_to_iso(t: SystemTime) -> String {
    let secs = t
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Utc.timestamp_opt(secs, 0)
        .single()
        .map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_else(now_iso)
}

/// Insert or replace a proof record in SQLite.
pub fn record_proof(db: &EvaDb, req: CreateProofRequest) -> Result<ProofEntry, String> {
    let status = parse_proof_status(&req.status)
        .ok_or_else(|| "Proof status must be one of: verified, unproven, failed.".to_string())?;
    let candidate_sha = req.candidate_sha.trim().to_string();
    if !is_valid_candidate_sha(&candidate_sha) {
        return Err("Proof must be bound to a non-empty valid candidate_sha.".to_string());
    }

    let id = match req.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(custom) => {
            if !is_valid_id_token(custom, 128) {
                return Err("Invalid proof id.".to_string());
            }
            custom.to_string()
        }
        None => format!("prf-{}", &Uuid::new_v4().simple().to_string()[..12]),
    };

    let run_id = req
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref rid) = run_id {
        if !is_valid_id_token(rid, 128) {
            return Err("Invalid run_id.".to_string());
        }
    }

    let session_id = req
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref sid) = session_id {
        if !is_valid_id_token(sid, 128) {
            return Err("Invalid session_id.".to_string());
        }
    }

    let stage = req
        .stage
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("proof_verify")
        .to_string();

    // Strictly validate every caller-supplied artifact path (reject HTML, traversal, secrets).
    let mut validated_paths = Vec::new();
    let mut validated_refs = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in &req.artifact_paths {
        let Some(aref) = build_safe_artifact_ref(raw) else {
            return Err(
                "Artifact paths must be safe non-HTML file paths without traversal or secret filenames."
                    .to_string(),
            );
        };
        if seen.insert(aref.path.clone()) {
            validated_paths.push(aref.path.clone());
            validated_refs.push(aref);
        }
    }

    let proof_value = match (req.proof, req.proof_json) {
        (Some(v), _) => v,
        (None, Some(Value::String(s))) => {
            serde_json::from_str::<Value>(&s).unwrap_or_else(|_| json!({ "raw": s }))
        }
        (None, Some(v)) => v,
        (None, None) => json!({}),
    };
    let proof_json_str = serde_json::to_string(&proof_value)
        .map_err(|e| format!("Failed encoding proof_json: {e}"))?;
    let artifact_paths_json = serde_json::to_string(&validated_paths)
        .map_err(|e| format!("Failed encoding artifact_paths_json: {e}"))?;
    let created_at = now_iso();
    let summary = req.summary.trim().chars().take(2000).collect::<String>();

    let conn = db.open_conn()?;
    conn.execute(
        "INSERT OR REPLACE INTO proofs
         (id, run_id, session_id, stage, status, candidate_sha, summary, proof_json, artifact_paths_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            id,
            run_id.as_deref().unwrap_or(""),
            session_id.as_deref().unwrap_or(""),
            stage,
            status,
            candidate_sha,
            summary,
            proof_json_str,
            artifact_paths_json,
            created_at,
        ],
    )
    .map_err(|e| format!("Failed saving proof record: {e}"))?;

    let (reasons, command_checks, runtime_artifacts, fresh_verifier) =
        extract_proof_highlights(&proof_value);
    Ok(ProofEntry {
        id,
        run_id,
        session_id,
        stage,
        status: status.to_string(),
        candidate_sha,
        summary,
        reasons,
        command_checks,
        runtime_artifacts,
        fresh_verifier,
        proof: proof_value,
        artifact_paths: validated_paths,
        artifacts: validated_refs,
        source: "sqlite".to_string(),
        created_at,
    })
}

/// Query proof records from SQLite filtered by optional `run_id` and `session_id`.
pub fn list_sqlite_proofs(
    db: &EvaDb,
    run_id: Option<&str>,
    session_id: Option<&str>,
    limit: usize,
) -> Result<Vec<ProofEntry>, String> {
    let conn = db.open_conn()?;
    let lim = limit.clamp(1, MAX_LIST_LIMIT) as i64;
    let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<ProofEntry> {
        let id: String = r.get(0)?;
        let run_raw: String = r.get(1)?;
        let sess_raw: String = r.get(2)?;
        let stage: String = r.get(3)?;
        let status_raw: String = r.get(4)?;
        let candidate_sha: String = r.get(5)?;
        let summary: String = r.get(6)?;
        let proof_raw: String = r.get(7)?;
        let paths_raw: String = r.get(8)?;
        let created_at: String = r.get(9)?;

        let proof: Value = serde_json::from_str(&proof_raw).unwrap_or_else(|_| json!({}));
        let raw_paths: Vec<String> = serde_json::from_str(&paths_raw).unwrap_or_default();
        let (artifact_paths, artifacts) = sanitize_artifact_paths(&raw_paths);
        let status = normalize_discovered_status(Some(&status_raw)).to_string();

        let (reasons, command_checks, runtime_artifacts, fresh_verifier) =
            extract_proof_highlights(&proof);
        Ok(ProofEntry {
            id,
            run_id: (!run_raw.trim().is_empty()).then_some(run_raw),
            session_id: (!sess_raw.trim().is_empty()).then_some(sess_raw),
            stage,
            status,
            candidate_sha,
            summary,
            reasons,
            command_checks,
            runtime_artifacts,
            fresh_verifier,
            proof,
            artifact_paths,
            artifacts,
            source: "sqlite".to_string(),
            created_at,
        })
    };

    let entries = match (run_id, session_id) {
        (Some(rid), Some(sid)) => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, run_id, session_id, stage, status, candidate_sha, summary, proof_json, artifact_paths_json, created_at
                     FROM proofs WHERE run_id = ?1 AND session_id = ?2
                     ORDER BY created_at DESC LIMIT ?3",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![rid, sid, lim], map_row)
                .map_err(|e| e.to_string())?;
            rows.flatten().collect()
        }
        (Some(rid), None) => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, run_id, session_id, stage, status, candidate_sha, summary, proof_json, artifact_paths_json, created_at
                     FROM proofs WHERE run_id = ?1
                     ORDER BY created_at DESC LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![rid, lim], map_row)
                .map_err(|e| e.to_string())?;
            rows.flatten().collect()
        }
        (None, Some(sid)) => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, run_id, session_id, stage, status, candidate_sha, summary, proof_json, artifact_paths_json, created_at
                     FROM proofs WHERE session_id = ?1
                     ORDER BY created_at DESC LIMIT ?2",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![sid, lim], map_row)
                .map_err(|e| e.to_string())?;
            rows.flatten().collect()
        }
        (None, None) => {
            let mut stmt = conn
                .prepare(
                    "SELECT id, run_id, session_id, stage, status, candidate_sha, summary, proof_json, artifact_paths_json, created_at
                     FROM proofs
                     ORDER BY created_at DESC LIMIT ?1",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![lim], map_row)
                .map_err(|e| e.to_string())?;
            rows.flatten().collect()
        }
    };

    Ok(entries)
}

fn parse_discovered_proof_file(proof_path: &Path, fallback_run_id: &str) -> Option<ProofEntry> {
    let meta = fs::metadata(proof_path).ok()?;
    if !meta.is_file() || meta.len() > MAX_PROOF_JSON_BYTES {
        return None;
    }
    let raw = fs::read_to_string(proof_path).ok()?;
    let val: Value = serde_json::from_str(&raw).ok()?;
    if !val.is_object() {
        return None;
    }

    let run_id = val
        .get("run_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_run_id)
        .to_string();
    let status = normalize_discovered_status(val.get("status").and_then(Value::as_str)).to_string();
    let candidate_sha = val
        .get("candidate_sha")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string();
    let summary = val
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let created_at = val
        .get("created_at")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            meta.modified()
                .map(system_time_to_iso)
                .unwrap_or_else(|_| now_iso())
        });

    let fingerprint = val
        .get("content_fingerprint")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let attempt = val.get("attempt").and_then(Value::as_u64);
    let id = match (fingerprint, attempt) {
        (Some(fp), _) => format!("wb:{run_id}:{fp}"),
        (None, Some(a)) => format!("wb:{run_id}:a{a}"),
        (None, None) => format!("wb:{run_id}"),
    };

    // Gather proof.json itself + any screenshot paths from `runtime_artifacts` (filtered for safety).
    let mut raw_paths = vec![proof_path.to_string_lossy().into_owned()];
    if let Some(arr) = val.get("runtime_artifacts").and_then(Value::as_array) {
        for item in arr {
            if let Some(sp) = item
                .get("screenshot_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                raw_paths.push(sp.to_string());
            }
        }
    }
    let (artifact_paths, artifacts) = sanitize_artifact_paths(&raw_paths);

    let (reasons, command_checks, runtime_artifacts, fresh_verifier) =
        extract_proof_highlights(&val);
    Some(ProofEntry {
        id,
        run_id: Some(run_id),
        session_id: None,
        stage: "proof_verify".to_string(),
        status,
        candidate_sha,
        summary,
        reasons,
        command_checks,
        runtime_artifacts,
        fresh_verifier,
        proof: val,
        artifact_paths,
        artifacts,
        source: "wb_artifact".to_string(),
        created_at,
    })
}

/// Auto-discover recent Workbench `proof.json` files (schema v1) under `<artifacts_dir>/<run_id>/proof.json`.
pub fn discover_wb_proofs(
    artifacts_dir: &Path,
    run_id_filter: Option<&str>,
    max_entries: usize,
) -> Vec<ProofEntry> {
    if !artifacts_dir.is_dir() || max_entries == 0 {
        return Vec::new();
    }

    if let Some(rid) = run_id_filter {
        if !is_valid_id_token(rid, 128) || rid.contains('/') || rid.contains('\\') {
            return Vec::new();
        }
        let path = artifacts_dir.join(rid).join("proof.json");
        return parse_discovered_proof_file(&path, rid).into_iter().collect();
    }

    let Ok(entries) = fs::read_dir(artifacts_dir) else {
        return Vec::new();
    };
    let mut candidates: Vec<(SystemTime, PathBuf, String)> = Vec::new();
    for entry in entries.flatten() {
        let dir_path = entry.path();
        if !dir_path.is_dir() {
            continue;
        }
        let Some(dir_name) = dir_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if dir_name.starts_with('.') {
            continue;
        }
        let proof_file = dir_path.join("proof.json");
        if let Ok(meta) = fs::metadata(&proof_file) {
            if meta.is_file() && meta.len() <= MAX_PROOF_JSON_BYTES {
                let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
                candidates.push((mtime, proof_file, dir_name.to_string()));
            }
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.2.cmp(&a.2)));
    let mut out = Vec::new();
    for (_, proof_path, run_name) in candidates.into_iter().take(max_entries) {
        if let Some(parsed) = parse_discovered_proof_file(&proof_path, &run_name) {
            out.push(parsed);
        }
    }
    out
}

/// Merge SQLite proof records with auto-discovered `proof.json` files, deduplicating by
/// `(run_id, candidate_sha)` when a SQLite record already represents that run+commit proof.
pub fn list_combined_proofs(
    db: &EvaDb,
    artifacts_dir: &Path,
    run_id: Option<&str>,
    session_id: Option<&str>,
    limit: usize,
) -> Result<Vec<ProofEntry>, String> {
    let lim = limit.clamp(1, MAX_LIST_LIMIT);
    let mut combined = list_sqlite_proofs(db, run_id, session_id, lim)?;

    // Only scan Workbench `proof.json` artifacts when not filtering strictly by a Work Session ID
    // (unless `run_id` was also explicitly requested).
    if session_id.is_none() || run_id.is_some() {
        let mut seen_run_sha: HashSet<(String, String)> = combined
            .iter()
            .filter_map(|p| {
                let rid = p.run_id.as_ref()?;
                Some((rid.clone(), p.candidate_sha.clone()))
            })
            .collect();

        for discovered in discover_wb_proofs(artifacts_dir, run_id, lim) {
            let key = discovered
                .run_id
                .as_ref()
                .map(|rid| (rid.clone(), discovered.candidate_sha.clone()));
            if let Some(k) = key {
                if !seen_run_sha.insert(k) {
                    continue;
                }
            }
            combined.push(discovered);
        }
    }

    combined.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    combined.truncate(lim);
    Ok(combined)
}

fn check_owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Cloudflare Zero Trust Access header missing or email not allowlisted",
                "code": "forbidden"
            })),
        )
            .into_response())
    }
}

/// `GET /api/local/proofs` (optional `?run_id=`, `?session_id=`, `?limit=`)
pub async fn api_list_proofs(
    State(st): State<ProofApiState>,
    headers: HeaderMap,
    Query(q): Query<ListProofsQuery>,
) -> Response {
    if let Err(resp) = check_owner(&st.cfg, &headers) {
        return resp;
    }

    let run_id = q
        .run_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref rid) = run_id {
        if !is_valid_id_token(rid, 128) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "Invalid run_id filter.", "code": "invalid_run_id" })),
            )
                .into_response();
        }
    }
    let session_id = q
        .session_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref sid) = session_id {
        if !is_valid_id_token(sid, 128) {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": "Invalid session_id filter.", "code": "invalid_session_id" })),
            )
                .into_response();
        }
    }

    let limit = q.limit.unwrap_or(DEFAULT_LIST_LIMIT).clamp(1, MAX_LIST_LIMIT);
    let db = st.db.clone();
    let artifacts_dir = st.effective_artifacts_dir();

    match tokio::task::spawn_blocking(move || {
        list_combined_proofs(
            &db,
            &artifacts_dir,
            run_id.as_deref(),
            session_id.as_deref(),
            limit,
        )
    })
    .await
    {
        Ok(Ok(proofs)) => Json(json!({ "proofs": proofs })).into_response(),
        Ok(Err(err)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": err, "code": "proofs_query_failed" })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Listing proofs failed.", "code": "internal" })),
        )
            .into_response(),
    }
}

/// `POST /api/local/proofs`
pub async fn api_create_proof(
    State(st): State<ProofApiState>,
    headers: HeaderMap,
    Json(body): Json<CreateProofRequest>,
) -> Response {
    let actor = match check_owner(&st.cfg, &headers) {
        Ok(a) => a,
        Err(resp) => return resp,
    };

    let db = st.db.clone();
    let res = tokio::task::spawn_blocking(move || record_proof(&db, body)).await;

    match res {
        Ok(Ok(entry)) => {
            st.db.append_audit(
                &actor,
                "record_proof",
                &format!(
                    "id={} status={} sha={}",
                    entry.id, entry.status, entry.candidate_sha
                ),
            );
            (
                StatusCode::CREATED,
                Json(json!({ "ok": true, "proof": entry })),
            )
                .into_response()
        }
        Ok(Err(msg)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": msg, "code": "invalid_proof" })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Recording proof failed.", "code": "internal" })),
        )
            .into_response(),
    }
}

/// Mount `GET /api/local/proofs` and `POST /api/local/proofs`.
pub fn routes<S: Clone + Send + Sync + 'static>(cfg: Arc<EvaConfig>, db: EvaDb) -> Router<S> {
    routes_with_state(ProofApiState::new(cfg, db))
}

pub fn routes_with_state<S: Clone + Send + Sync + 'static>(state: ProofApiState) -> Router<S> {
    Router::new()
        .route("/api/local/proofs", get(api_list_proofs).post(api_create_proof))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn safe_artifact_ref_allows_images_and_logs_and_blocks_html_traversal_and_secrets() {
        let png = build_safe_artifact_ref("/tmp/demo-repo/artifacts/browser-0.png")
            .expect("png allowed");
        assert!(png.is_image);
        assert_eq!(png.file_name, "browser-0.png");
        assert!(png.url.starts_with("/api/files/artifact?path="));

        let proof_json = build_safe_artifact_ref("/home/user/.workbench-cli/artifacts/run-1/proof.json")
            .expect("proof.json allowed");
        assert!(!proof_json.is_image);
        assert_eq!(proof_json.file_name, "proof.json");
        assert!(proof_json.url.starts_with("/api/files/artifact?path="));

        for bad in [
            "",
            "/tmp/report.html",
            "/tmp/report.HTM",
            "/tmp/payload.svg",
            "/tmp/script.js",
            "/tmp/../etc/passwd.txt",
            "/home/user/.freehand/auth.json",
            "/tmp/secrets.env",
            "/tmp/id_ed25519.txt",
            "https://example.com/img.png",
            "javascript:alert(1).png",
            "/tmp/bad\0name.png",
        ] {
            assert!(
                build_safe_artifact_ref(bad).is_none(),
                "must reject unsafe artifact ref: {bad}"
            );
        }
    }

    #[tokio::test]
    async fn proofs_api_records_queries_filters_and_discovers_wb_proof_json() {
        let dir = std::env::temp_dir().join(format!(
            "eva-proofs-api-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let artifacts_dir = dir.join("wb-artifacts");
        let run_verified_dir = artifacts_dir.join("run-20261208-001");
        let run_unproven_dir = artifacts_dir.join("run-20261208-002");
        fs::create_dir_all(&run_verified_dir).unwrap();
        fs::create_dir_all(&run_unproven_dir).unwrap();

        let shot_path = run_verified_dir.join("browser-0.png");
        fs::write(&shot_path, b"\x89PNG\r\n\x1a\nfake").unwrap();

        // Schema v1 proof.json (verified) with one valid screenshot and one unsafe HTML path that
        // must be stripped cleanly.
        let proof_v1 = json!({
            "schema_version": 1,
            "run_id": "run-20261208-001",
            "attempt": 1,
            "status": "verified",
            "candidate_sha": "abc12345deadbeef",
            "base_commit": "000111222",
            "diff_sha": "f1e2d3c4",
            "working_tree_dirty": false,
            "created_at": "2026-12-08T19:00:00Z",
            "summary": "All checks passed and screenshot captured.",
            "reasons": [],
            "diff_scope": {
                "ok": true,
                "changed_files": [{ "path": "src/lib.rs", "status": "M" }],
                "protected_path_violations": [],
                "deleted_test_files": [],
                "skipped_tests": []
            },
            "command_checks": [{
                "command": "cargo test --locked",
                "outcome": "pass",
                "exit_code": 0,
                "timed_out": false,
                "output_excerpt": "12 passed; 0 failed"
            }],
            "runtime_artifacts": [
                {
                    "url": "http://127.0.0.1:4310/app/",
                    "kind": "browser_cdp",
                    "status": "captured",
                    "screenshot_path": shot_path.to_string_lossy(),
                    "console_errors": [],
                    "detail": "ok"
                },
                {
                    "url": "http://127.0.0.1:4310/app/",
                    "kind": "browser_cdp",
                    "status": "captured",
                    "screenshot_path": "/tmp/evil-active.html",
                    "console_errors": [],
                    "detail": "must be filtered out"
                }
            ],
            "content_fingerprint": "fp001"
        });
        fs::write(
            run_verified_dir.join("proof.json"),
            serde_json::to_vec_pretty(&proof_v1).unwrap(),
        )
        .unwrap();

        // Schema v1 proof.json (unproven)
        let proof_unproven = json!({
            "schema_version": 1,
            "run_id": "run-20261208-002",
            "attempt": 1,
            "status": "unproven",
            "candidate_sha": "def67890cafebabe",
            "base_commit": "000111222",
            "diff_sha": "99887766",
            "working_tree_dirty": false,
            "created_at": "2026-12-08T19:05:00Z",
            "summary": "Headless browser unavailable; artifact not captured.",
            "reasons": ["browser_cdp unavailable"],
            "content_fingerprint": "fp002"
        });
        fs::write(
            run_unproven_dir.join("proof.json"),
            serde_json::to_vec_pretty(&proof_unproven).unwrap(),
        )
        .unwrap();

        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let cfg = Arc::new(EvaConfig::default());
        let state = ProofApiState::with_artifacts_dir(cfg, db, artifacts_dir);
        let app: Router = routes_with_state(state);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let shot_str = shot_path.to_string_lossy().into_owned();
        tokio::task::spawn_blocking(move || {
            // 1. POST a SQLite proof entry bound to a session_id and candidate_sha.
            let post_res = ureq::post(&format!("{base}/api/local/proofs"))
                .send_json(json!({
                    "session_id": "ws-demo-1",
                    "run_id": "run-20261208-003",
                    "stage": "proof_verify",
                    "status": "failed",
                    "candidate_sha": "111222333444",
                    "summary": "Protected path violation detected.",
                    "proof": { "reasons": ["protected path modified"] },
                    "artifact_paths": [shot_str]
                }))
                .unwrap();
            assert_eq!(post_res.status(), 201);
            let created: Value = post_res.into_json().unwrap();
            assert_eq!(created["ok"], true);
            assert_eq!(created["proof"]["status"], "failed");
            assert_eq!(created["proof"]["candidate_sha"], "111222333444");
            assert_eq!(created["proof"]["source"], "sqlite");
            assert!(created["proof"]["artifacts"][0]["url"]
                .as_str()
                .unwrap()
                .starts_with("/api/files/artifact?path="));

            // 2. Reject invalid POSTs (missing candidate_sha, bad status, active HTML artifact).
            let bad_sha = ureq::post(&format!("{base}/api/local/proofs")).send_json(json!({
                "status": "verified",
                "candidate_sha": "   ",
                "summary": "nope"
            }));
            assert!(matches!(bad_sha, Err(ureq::Error::Status(400, _))));

            let bad_status = ureq::post(&format!("{base}/api/local/proofs")).send_json(json!({
                "status": "mostly_fine",
                "candidate_sha": "abcdef12",
                "summary": "nope"
            }));
            assert!(matches!(bad_status, Err(ureq::Error::Status(400, _))));

            let bad_html = ureq::post(&format!("{base}/api/local/proofs")).send_json(json!({
                "status": "verified",
                "candidate_sha": "abcdef12",
                "summary": "nope",
                "artifact_paths": ["/tmp/xss.html"]
            }));
            assert!(matches!(bad_html, Err(ureq::Error::Status(400, _))));

            // 3. GET /api/local/proofs returns combined SQLite + discovered proof.json files!
            let all: Value = ureq::get(&format!("{base}/api/local/proofs"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            let list = all["proofs"].as_array().unwrap();
            assert_eq!(list.len(), 3, "expected 1 sqlite + 2 discovered proofs: {list:?}");

            let verified = list
                .iter()
                .find(|p| p["run_id"] == "run-20261208-001")
                .expect("discovered verified proof");
            assert_eq!(verified["status"], "verified");
            assert_eq!(verified["candidate_sha"], "abc12345deadbeef");
            assert_eq!(verified["source"], "wb_artifact");
            let arts = verified["artifacts"].as_array().unwrap();
            assert_eq!(arts.len(), 2, "proof.json + browser-0.png only (HTML stripped): {arts:?}");
            assert!(arts.iter().all(|a| !a["path"].as_str().unwrap().ends_with(".html")));
            assert!(arts.iter().all(|a| a["url"].as_str().unwrap().starts_with("/api/files/artifact?path=")));

            let unproven = list
                .iter()
                .find(|p| p["run_id"] == "run-20261208-002")
                .expect("discovered unproven proof");
            assert_eq!(unproven["status"], "unproven");

            // 4. Filter by `?run_id=`
            let by_run: Value = ureq::get(&format!("{base}/api/local/proofs?run_id=run-20261208-001"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(by_run["proofs"].as_array().unwrap().len(), 1);
            assert_eq!(by_run["proofs"][0]["run_id"], "run-20261208-001");

            // 5. Filter by `?session_id=` returns ONLY matching session SQLite proofs
            let by_sess: Value = ureq::get(&format!("{base}/api/local/proofs?session_id=ws-demo-1"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(by_sess["proofs"].as_array().unwrap().len(), 1);
            assert_eq!(by_sess["proofs"][0]["session_id"], "ws-demo-1");

            // 6. Posting a SQLite proof for the same (run_id, candidate_sha) deduplicates against disk proof.json!
            let _ = ureq::post(&format!("{base}/api/local/proofs"))
                .send_json(json!({
                    "run_id": "run-20261208-001",
                    "status": "verified",
                    "candidate_sha": "abc12345deadbeef",
                    "summary": "Recorded in ledger."
                }))
                .unwrap();
            let deduped: Value = ureq::get(&format!("{base}/api/local/proofs?run_id=run-20261208-001"))
                .call()
                .unwrap()
                .into_json()
                .unwrap();
            assert_eq!(deduped["proofs"].as_array().unwrap().len(), 1);
            assert_eq!(deduped["proofs"][0]["source"], "sqlite");
        })
        .await
        .unwrap();

        let _ = fs::remove_dir_all(&dir);
    }
}

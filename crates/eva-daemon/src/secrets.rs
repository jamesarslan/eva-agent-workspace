//! Ephemeral in-memory pasted-secret vault & reversible obfuscation (OMP-style).
//!
//! Pasted or incoming credentials are replaced at the boundary with deterministic,
//! session-scoped lock placeholders (`$$<KIND>_<HEX8>:L$$`). Raw secret values stay
//! strictly in process memory (never written to SQLite, transcripts, or memory stores)
//! and are restored only on local execution tool arguments when `restore_in_tools`
//! is enabled, with tool outputs immediately scrubbed back to placeholders.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::Extension;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::db::{now_iso, EvaDb};
use crate::evidence_gate::find_secret_spans;

const SECRETS_CONFIG_KEY: &str = "secrets.config";
const MAX_VAULT_ENTRIES: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SecretsMode {
    #[default]
    Auto,
    On,
    Off,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecretsConfig {
    pub mode: SecretsMode,
    pub restore_in_tools: bool,
}

impl Default for SecretsConfig {
    fn default() -> Self {
        Self {
            mode: SecretsMode::Auto,
            restore_in_tools: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretDetection {
    pub placeholder: String,
    pub kind: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObfuscateResult {
    pub text: String,
    pub detections: Vec<SecretDetection>,
}

#[derive(Default)]
struct VaultInner {
    placeholder_to_raw: HashMap<String, String>,
    raw_to_placeholder: HashMap<String, (String, &'static str)>,
    insertion_order: Vec<String>,
}

impl VaultInner {
    fn register(&mut self, raw: &str, kind: &'static str) -> String {
        if let Some((existing, _)) = self.raw_to_placeholder.get(raw) {
            return existing.clone();
        }
        let mut hasher = Sha256::new();
        hasher.update(raw.as_bytes());
        let digest = hasher.finalize();
        let hex8 = format!(
            "{:02X}{:02X}{:02X}{:02X}",
            digest[0], digest[1], digest[2], digest[3]
        );
        let placeholder = format!("$${kind}_{hex8}:L$$");
        if self.placeholder_to_raw.len() >= MAX_VAULT_ENTRIES {
            if let Some(oldest) = self.insertion_order.first().cloned() {
                self.insertion_order.remove(0);
                if let Some(old_raw) = self.placeholder_to_raw.remove(&oldest) {
                    self.raw_to_placeholder.remove(&old_raw);
                }
            }
        }
        self.placeholder_to_raw
            .insert(placeholder.clone(), raw.to_string());
        self.raw_to_placeholder
            .insert(raw.to_string(), (placeholder.clone(), kind));
        self.insertion_order.push(placeholder.clone());
        placeholder
    }
}

/// Strictly in-memory session vault mapping lock placeholders back to raw secrets.
#[derive(Default)]
pub struct SessionSecretVault {
    inner: Mutex<VaultInner>,
}

impl SessionSecretVault {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn count(&self) -> usize {
        self.inner.lock().map(|g| g.placeholder_to_raw.len()).unwrap_or(0)
    }

    pub fn clear(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.placeholder_to_raw.clear();
            g.raw_to_placeholder.clear();
            g.insertion_order.clear();
        }
    }

    /// Obfuscate all detected secret spans (and, if `scrub_known` is true, any already-vaulted
    /// raw secret values) into deterministic `$$<KIND>_<HEX8>:L$$` placeholders.
    pub fn obfuscate_text(&self, text: &str, scrub_known: bool) -> ObfuscateResult {
        if text.is_empty() {
            return ObfuscateResult {
                text: String::new(),
                detections: Vec::new(),
            };
        }
        let spans = find_secret_spans(text);
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut detections = Vec::new();
        let mut out = if spans.is_empty() {
            text.to_string()
        } else {
            let mut buf = String::with_capacity(text.len());
            let mut cursor = 0usize;
            for sp in spans {
                if sp.start < cursor || sp.end > text.len() {
                    continue;
                }
                buf.push_str(&text[cursor..sp.start]);
                let raw = &text[sp.start..sp.end];
                let placeholder = guard.register(raw, sp.kind);
                buf.push_str(&placeholder);
                detections.push(SecretDetection {
                    placeholder,
                    kind: sp.kind.to_string(),
                    label: sp.label.to_string(),
                });
                cursor = sp.end;
            }
            buf.push_str(&text[cursor..]);
            buf
        };

        if scrub_known && !guard.raw_to_placeholder.is_empty() {
            // Longest raw values first so shorter substrings never tear longer tokens.
            let mut pairs: Vec<(String, String, &'static str)> = guard
                .raw_to_placeholder
                .iter()
                .map(|(r, (p, k))| (r.clone(), p.clone(), *k))
                .collect();
            pairs.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
            for (raw, placeholder, kind) in pairs {
                if raw.len() >= 8 && out.contains(&raw) {
                    out = out.replace(&raw, &placeholder);
                    if !detections.iter().any(|d| d.placeholder == placeholder) {
                        detections.push(SecretDetection {
                            placeholder,
                            kind: kind.to_string(),
                            label: "Known session secret redacted".to_string(),
                        });
                    }
                }
            }
        }

        ObfuscateResult {
            text: out,
            detections,
        }
    }

    /// Obfuscate incoming text when database protection mode is `Auto` or `On`.
    pub fn obfuscate_if_enabled(&self, db: &EvaDb, text: &str) -> ObfuscateResult {
        let cfg = read_secrets_config(db);
        match cfg.mode {
            SecretsMode::Off => ObfuscateResult {
                text: text.to_string(),
                detections: Vec::new(),
            },
            SecretsMode::Auto => self.obfuscate_text(text, false),
            SecretsMode::On => self.obfuscate_text(text, true),
        }
    }

    /// Restore any registered `$$...$$` lock placeholders inside a string for local execution.
    pub fn restore_str(&self, text: &str) -> String {
        if !text.contains("$$") {
            return text.to_string();
        }
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.placeholder_to_raw.is_empty() {
            return text.to_string();
        }
        let mut out = text.to_string();
        for (placeholder, raw) in &guard.placeholder_to_raw {
            if out.contains(placeholder.as_str()) {
                out = out.replace(placeholder.as_str(), raw);
            }
        }
        out
    }

    /// Deep-walk JSON values and restore placeholders in string leaves.
    pub fn restore_in_json(&self, val: Value) -> Value {
        match val {
            Value::String(s) => Value::String(self.restore_str(&s)),
            Value::Array(arr) => {
                Value::Array(arr.into_iter().map(|v| self.restore_in_json(v)).collect())
            }
            Value::Object(map) => {
                let mut out = serde_json::Map::with_capacity(map.len());
                for (k, v) in map {
                    out.insert(k, self.restore_in_json(v));
                }
                Value::Object(out)
            }
            other => other,
        }
    }

    /// Scrub both newly matched secret patterns and any already-vaulted raw secrets in text.
    pub fn scrub_output(&self, text: &str) -> String {
        self.obfuscate_text(text, true).text
    }
}

/// Bridges Eva's in-memory [`SessionSecretVault`] into [`eva_harness`] tool execution.
pub struct DaemonToolSecretHook {
    pub vault: Arc<SessionSecretVault>,
    pub db: EvaDb,
}

impl eva_harness::ToolSecretHook for DaemonToolSecretHook {
    fn restore_args(&self, tool_name: &str, args: Value) -> Value {
        if matches!(
            tool_name,
            "remember"
                | "eva_memory_remember"
                | "eva_memory_record"
                | "save_to_space"
                | "eva_save_to_space"
                | "queue_draft"
                | "send_file"
        ) {
            return args;
        }
        let cfg = read_secrets_config(&self.db);
        if cfg.mode == SecretsMode::Off || !cfg.restore_in_tools {
            return args;
        }
        self.vault.restore_in_json(args)
    }

    fn scrub_output(&self, text: &str) -> String {
        let cfg = read_secrets_config(&self.db);
        if cfg.mode == SecretsMode::Off {
            return text.to_string();
        }
        self.vault.scrub_output(text)
    }
}

pub fn read_secrets_config(db: &EvaDb) -> SecretsConfig {
    let Ok(conn) = db.open_conn() else {
        return SecretsConfig::default();
    };
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![SECRETS_CONFIG_KEY],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten();
    raw.and_then(|s| serde_json::from_str::<SecretsConfig>(&s).ok())
        .unwrap_or_default()
}

pub fn write_secrets_config(db: &EvaDb, cfg: &SecretsConfig) -> Result<SecretsConfig, String> {
    let conn = db.open_conn()?;
    let val = serde_json::to_string(cfg).map_err(|e| e.to_string())?;
    let now = now_iso();
    conn.execute(
        "INSERT INTO settings (key, value, updated_at, updated_by)
         VALUES (?1, ?2, ?3, 'owner')
         ON CONFLICT(key) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
        params![SECRETS_CONFIG_KEY, val, now],
    )
    .map_err(|e| e.to_string())?;
    Ok(cfg.clone())
}

#[derive(Clone)]
struct SecretsHttpState {
    db: EvaDb,
    vault: Arc<SessionSecretVault>,
}

#[derive(Deserialize)]
struct ObfuscateInput {
    text: String,
}

#[derive(Deserialize)]
struct UpdateConfigInput {
    #[serde(default)]
    mode: Option<SecretsMode>,
    #[serde(default)]
    restore_in_tools: Option<bool>,
}

fn config_payload(cfg: &SecretsConfig, vault: &SessionSecretVault) -> Value {
    serde_json::json!({
        "mode": cfg.mode,
        "restore_in_tools": cfg.restore_in_tools,
        "vaulted_count": vault.count(),
    })
}

async fn api_get_config(Extension(st): Extension<SecretsHttpState>) -> Response {
    let cfg = read_secrets_config(&st.db);
    Json(config_payload(&cfg, &st.vault)).into_response()
}

async fn api_put_config(
    Extension(st): Extension<SecretsHttpState>,
    Json(input): Json<UpdateConfigInput>,
) -> Response {
    let mut cfg = read_secrets_config(&st.db);
    if let Some(m) = input.mode {
        cfg.mode = m;
    }
    if let Some(r) = input.restore_in_tools {
        cfg.restore_in_tools = r;
    }
    match write_secrets_config(&st.db, &cfg) {
        Ok(saved) => Json(config_payload(&saved, &st.vault)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

async fn api_obfuscate(
    Extension(st): Extension<SecretsHttpState>,
    Json(input): Json<ObfuscateInput>,
) -> Response {
    if input.text.len() > 200_000 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Input too large to scan." })),
        )
            .into_response();
    }
    let res = st.vault.obfuscate_if_enabled(&st.db, &input.text);
    Json(serde_json::json!({
        "text": res.text,
        "detections": res.detections,
        "vaulted_count": st.vault.count(),
    }))
    .into_response()
}

async fn api_clear_vault(Extension(st): Extension<SecretsHttpState>) -> Response {
    st.vault.clear();
    Json(serde_json::json!({
        "ok": true,
        "vaulted_count": 0,
    }))
    .into_response()
}

pub fn routes<S: Clone + Send + Sync + 'static>(
    db: EvaDb,
    vault: Arc<SessionSecretVault>,
) -> Router<S> {
    let state = SecretsHttpState { db, vault };
    Router::new()
        .route("/api/local/secrets/config", get(api_get_config).put(api_put_config))
        .route("/api/local/secrets/obfuscate", post(api_obfuscate))
        .route("/api/local/secrets/vault", delete(api_clear_vault))
        .layer(Extension(state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::ToolSecretHook;

    #[test]
    fn vault_obfuscates_restores_and_scrubs_round_trip() {
        let vault = SessionSecretVault::new();
        let fake_key = format!("{}{}", "AIza", "SyDummyKeyForVaultRoundTrip_12345");
        let input = format!("Use key {fake_key} for this curl command.");
        let first = vault.obfuscate_text(&input, false);
        assert_eq!(first.detections.len(), 1);
        let ph = &first.detections[0].placeholder;
        assert!(ph.starts_with("$$GOOGLE_KEY_") && ph.ends_with(":L$$"));
        assert!(!first.text.contains(&fake_key));

        // Re-scanning obfuscated text is idempotent and yields no duplicate spans.
        let second = vault.obfuscate_text(&first.text, false);
        assert!(second.detections.is_empty());
        assert_eq!(second.text, first.text);

        // Local tool argument JSON restores placeholders cleanly.
        let restored = vault.restore_in_json(serde_json::json!({
            "command": format!("curl -H 'x-goog-api-key: {ph}' https://example.com")
        }));
        assert!(restored["command"].as_str().unwrap().contains(&fake_key));

        // Output echoing the raw key is scrubbed back to the exact same placeholder.
        let scrubbed = vault.scrub_output(&format!("Echoed: {fake_key}"));
        assert_eq!(scrubbed, format!("Echoed: {ph}"));

        vault.clear();
        assert_eq!(vault.count(), 0);
        // After clear, restore leaves placeholders untouched.
        assert_eq!(vault.restore_str(ph), *ph);
    }

    #[test]
    fn config_persists_without_secrets_and_mode_off_passes_through() {
        let dir = std::env::temp_dir().join(format!(
            "eva-secrets-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let vault = Arc::new(SessionSecretVault::new());
        assert_eq!(read_secrets_config(&db), SecretsConfig::default());

        let fake_sk = format!("{}{}", "sk-", "proj-abcdefghijklmnopqrstuvwxyz99");
        let res_auto = vault.obfuscate_if_enabled(&db, &fake_sk);
        assert_eq!(res_auto.detections.len(), 1);
        assert!(!res_auto.text.contains(&fake_sk));

        // Verify persistence tools are never given restored raw secrets.
        let hook = DaemonToolSecretHook {
            vault: Arc::clone(&vault),
            db: db.clone(),
        };
        let keep_ph = hook.restore_args("remember", serde_json::json!({ "value": res_auto.text }));
        assert!(!keep_ph["value"].as_str().unwrap().contains(&fake_sk));

        let off_cfg = SecretsConfig {
            mode: SecretsMode::Off,
            restore_in_tools: false,
        };
        write_secrets_config(&db, &off_cfg).unwrap();
        assert_eq!(read_secrets_config(&db), off_cfg);

        let res_off = vault.obfuscate_if_enabled(&db, &fake_sk);
        assert_eq!(res_off.text, fake_sk);
        assert!(res_off.detections.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

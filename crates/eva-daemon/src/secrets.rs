//! Ephemeral in-memory pasted-secret vault & reversible obfuscation (OMP-style).
//!
//! Pasted or incoming credentials are replaced at the boundary with opaque,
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
        // Stable in this vault only. Re-entering the same value after a
        // clear or restart must not reactivate an archived lock.
        let placeholder = loop {
            let id = uuid::Uuid::new_v4().simple().to_string();
            let candidate = format!("$${kind}_{}:L$$", id[..8].to_ascii_uppercase());
            if !self.placeholder_to_raw.contains_key(&candidate) {
                break candidate;
            }
        };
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
    /// raw secret values) into session-local `$$<KIND>_<HEX8>:L$$` placeholders.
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
                if (raw.len() >= 6 || raw == out) && out.contains(&raw) {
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

    fn current_locks(&self, user_text: &str) -> Vec<String> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.placeholder_to_raw.keys()
            .filter(|lock| user_text.contains(lock.as_str()))
            .cloned()
            .collect()
    }

    fn restore_str(&self, text: &str, locks: &[String]) -> String {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = text.to_string();
        for lock in locks {
            if let Some(raw) = guard.placeholder_to_raw.get(lock) {
                out = out.replace(lock, raw);
            }
        }
        out
    }

    /// Redact output without ever turning an agent's own output into a
    /// restorable credential. Existing locks stay stable across tool echoes.
    pub fn scrub_output(&self, text: &str) -> String {
        let mut safe = text.to_owned();
        if let Ok(guard) = self.inner.lock() {
            let mut matching: Vec<_> = guard.raw_to_placeholder.iter()
                .filter(|(raw, _)| (raw.len() >= 6 || raw.as_str() == text) && text.contains(raw.as_str()))
                .collect();
            matching.sort_by_key(|(raw, _)| std::cmp::Reverse(raw.len()));
            for (raw, (placeholder, _)) in matching {
                safe = safe.replace(raw, placeholder);
            }
        }
        // Replace from the end so earlier byte offsets remain valid.
        for span in find_secret_spans(&safe).into_iter().rev() {
            safe.replace_range(span.start..span.end, "[REDACTED]");
        }
        safe
    }

    pub fn scrub_event(&self, value: &mut Value) {
        match value {
            Value::String(s) => *s = self.scrub_output(s),
            Value::Array(values) => values.iter_mut().for_each(|v| self.scrub_event(v)),
            Value::Object(map) => map.values_mut().for_each(|v| self.scrub_event(v)),
            _ => {}
        }
    }

    pub fn unsafe_for_memory(&self, text: &str) -> bool {
        text.contains(":L$$") || self.scrub_output(text) != text
    }
}

/// Bridges Eva's in-memory [`SessionSecretVault`] into [`eva_harness`] tool execution.
pub struct DaemonToolSecretHook {
    db: EvaDb,
    locks: Vec<String>,
}

impl DaemonToolSecretHook {
    pub fn new(db: &EvaDb, user_text: &str) -> Self {
        Self {
            db: db.clone(),
            locks: db.secrets_vault.current_locks(user_text),
        }
    }
}

impl eva_harness::ToolSecretHook for DaemonToolSecretHook {
    fn restore_args(&self, tool_name: &str, mut args: Value) -> Value {
        // The setting authorizes the built-in local command runner only.
        // File writes, plugins, memory, and future tools must keep the locks.
        if tool_name != "run_command" || self.locks.is_empty() {
            return args;
        }
        let cfg = read_secrets_config(&self.db);
        if cfg.mode == SecretsMode::Off || !cfg.restore_in_tools {
            return args;
        }
        // Never change a reviewed executable or working directory. Only
        // this turn's explicitly submitted locks can appear in arguments.
        if let Some(arguments) = args.get_mut("args").and_then(Value::as_array_mut) {
            for argument in arguments {
                if let Value::String(s) = argument {
                    *s = self.db.secrets_vault.restore_str(s, &self.locks);
                }
            }
        }
        args
    }

    fn scrub_output(&self, text: &str) -> String {
        let cfg = read_secrets_config(&self.db);
        if cfg.mode == SecretsMode::Off {
            return text.to_string();
        }
        self.db.secrets_vault.scrub_output(text)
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

        let locks = vault.current_locks(&first.text);
        assert!(vault.restore_str(ph, &locks) == fake_key);

        // Output echoing the raw key is scrubbed back to the exact same placeholder.
        let scrubbed = vault.scrub_output(&format!("Echoed: {fake_key}"));
        assert_eq!(scrubbed, format!("Echoed: {ph}"));

        vault.clear();
        assert_eq!(vault.count(), 0);
        // After clear, restore leaves placeholders untouched.
        assert_eq!(vault.restore_str(ph, &locks), *ph);
        let fresh = vault.obfuscate_text(&input, false);
        assert_ne!(fresh.text, first.text);
        assert_eq!(vault.restore_str(ph, &locks), *ph);
    }

    #[test]
    fn pasted_values_stay_out_of_chat_logs_and_memory_across_restart() {
        use crate::db::{MessageNotice, ToolUsageRecord};
        let root = std::env::temp_dir().join(format!("eva-protected-chat-{}", uuid::Uuid::new_v4().simple()));
        let project = root.join("demo");
        std::fs::create_dir_all(&project).unwrap();
        let db = EvaDb::open(root.join("eva.db")).unwrap();
        crate::activity::init_schema(&db).unwrap();
        let fake = ["sk", "or", "v1", &"fixture".repeat(4)].join("-");
        let password = ["mock", "42"].concat();
        let json = format!(r#"{{"password" : "{password}","api_key" : "{fake}"}}"#);
        let hidden = db.secrets_vault.obfuscate_if_enabled(&db, &json);
        assert_eq!(hidden.detections.len(), 2);
        assert!(!hidden.text.contains(&password) && !hidden.text.contains(&fake));
        let hook = DaemonToolSecretHook::new(&db, &hidden.text);
        let args = serde_json::json!({ "program": "demo", "args": [hidden.text], "cwd": hidden.text });
        for prompt in ["", "Another conversation"] {
            let other = DaemonToolSecretHook::new(&db, prompt);
            assert_eq!(other.restore_args("run_command", args.clone()), args);
        }
        for tool in ["remember", "eva_memory_record", "write_file", "queue_draft", "plugin_demo", "unknown"] {
            assert_eq!(hook.restore_args(tool, args.clone()), args);
        }
        let restored = hook.restore_args("run_command", args.clone());
        assert!(restored["args"][0].as_str().unwrap() == json);
        assert_eq!(restored["cwd"], hidden.text);
        write_secrets_config(&db, &SecretsConfig { mode: SecretsMode::On, restore_in_tools: false }).unwrap();
        assert_eq!(hook.restore_args("run_command", args.clone()), args);
        let opaque = ["testBearer", "FakeOnly"].concat();
        let unregistered = format!("Authorization: Bearer {opaque}");
        assert!(!hook.scrub_output(&unregistered).contains(&opaque));
        assert_eq!(db.secrets_vault.count(), 2, "tool output never adds a restorable value");
        assert!(!db.secrets_vault.scrub_output(&["$$", &fake, "$$"].concat()).contains(&fake));

        let thread = db.create_thread("eva", &fake).unwrap();
        let turn = db.for_turn("eva", &thread.id, "protected", &fake, None).unwrap();
        let echo = format!("Echo {fake} {password} {unregistered}");
        let msg = turn.append_message_with_meta("eva", &thread.id, "assistant", "fixture", &echo,
            &[MessageNotice::new("info", &echo)],
            &[ToolUsageRecord { name: "demo".into(), summary: echo.clone(), duration_ms: 0, failed: false }],
            0).unwrap();
        turn.finish_question("done").unwrap();
        db.append_audit("owner", "demo", &echo);
        let recorder = crate::activity::TurnRecorder::start(&db, "eva", &thread.id, Box::new(|_| {}));
        recorder.finish_failed(&echo);
        let turn_id = recorder.turn_id().to_owned();
        drop(recorder);
        let scope = db.bind_memory_scope(project.to_str(), None, true, true).unwrap();
        db.patch_core_state("theme", "green", "style").unwrap();
        db.append_archive("test", "plan", "Stay local").unwrap();
        for value in [&fake, &password, &hidden.text, &unregistered] {
            assert!(db.patch_core_state("theme", value, "fact").is_err());
            assert!(db.patch_core_state(value, "ok", "fact").is_err());
            assert!(db.append_archive("test", "plan", value).is_err());
            assert!(db.record_scoped_memory(&scope.id, "lesson", "note", value, &[], "user").is_err());
            assert!(!db.remember_marked_line(Some(&project), &format!("Lesson: {value}")).unwrap());
        }
        assert!(db.patch_core_state("password", "example-field-value", "fact").is_err());
        assert!(db.record_scoped_memory(&scope.id, "lesson", "note", "ok", std::slice::from_ref(&fake), "user").is_err());
        drop(hook);
        drop(turn);
        drop(db);
        let reopened = EvaDb::open(root.join("eva.db")).unwrap();
        assert_eq!(reopened.secrets_vault.count(), 0);
        let fresh = reopened.secrets_vault.obfuscate_if_enabled(&reopened, &json);
        assert_ne!(fresh.text, hidden.text);
        assert!(reopened.secrets_vault.current_locks(&hidden.text).is_empty());
        assert!(!read_secrets_config(&reopened).restore_in_tools);
        let durable = serde_json::json!([
            thread, msg, reopened.list_threads("eva", 5).unwrap(),
            reopened.list_messages_for_thread("eva", &thread.id, 5).unwrap(),
            reopened.list_audit(20).unwrap(), crate::activity::load_turn(&reopened, &turn_id).unwrap(),
            reopened.list_core_state().unwrap(), reopened.list_recent_archive(5).unwrap(),
            reopened.search_scoped_memories(Some(&scope.id), None, None, 10).unwrap(),
        ]).to_string();
        for raw in [&fake, &password, &opaque] {
            assert!(!durable.contains(raw), "protected value appeared in stored records");
        }
        assert!(durable.contains("green") && durable.contains("Stay local"));
        assert!(durable.contains(":L$$") && durable.contains("[REDACTED]"));
        std::fs::remove_dir_all(&root).unwrap();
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
        let vault = Arc::clone(&db.secrets_vault);
        assert_eq!(read_secrets_config(&db), SecretsConfig::default());

        let fake_sk = format!("{}{}", "sk-", "proj-abcdefghijklmnopqrstuvwxyz99");
        let res_auto = vault.obfuscate_if_enabled(&db, &fake_sk);
        assert_eq!(res_auto.detections.len(), 1);
        assert!(!res_auto.text.contains(&fake_sk));

        // Verify persistence tools are never given restored raw secrets.
        let hook = DaemonToolSecretHook::new(&db, &res_auto.text);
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

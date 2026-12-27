//! Ephemeral in-memory pasted-secret vault & reversible obfuscation (OMP-style).
//!
//! Pasted or incoming credentials are replaced at the boundary with opaque,
//! session-scoped lock placeholders (`$$<KIND>_<HEX8>:L$$`). Raw secret values stay
//! strictly in process memory (never written to SQLite, transcripts, or memory stores)
//! and are restored only on local execution tool arguments when `restore_in_tools`
//! is enabled, with tool outputs immediately scrubbed back to placeholders.

use std::sync::Arc;

use axum::extract::Extension;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::Value;

use crate::db::{now_iso, EvaDb};
use eva_agent::secrets::Chosen;
pub(crate) use eva_agent::secrets::{without_keys, without_locks, ObfuscateResult};
pub use eva_agent::secrets::{SecretsConfig, SecretsMode, SessionSecretVault};

const SECRETS_CONFIG_KEY: &str = "secrets.config";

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
    fn restore_args(&self, tool_name: &str, args: Value) -> Value {
        eva_agent::secrets::restore_args(&self.db.secrets_vault, &self.db, &self.locks, tool_name, args)
    }

    fn scrub_output(&self, text: &str) -> String {
        match read_secrets_config(&self.db).mode {
            SecretsMode::Off => text.to_string(),
            _ => self.db.secrets_vault.scrub_output(text),
        }
    }
}

impl Chosen for EvaDb {
    fn secrets(&self) -> SecretsConfig {
        read_secrets_config(self)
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
    /// The whole text is one value of this kind, which the message box has already recognised.
    #[serde(default)]
    whole: Option<String>,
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
    let res = match input.whole.as_deref().map(|kind| st.vault.keep(&st.db, &input.text, kind)) {
        Some(Some(kept)) => ObfuscateResult { text: kept.placeholder.clone(), detections: vec![kept] },
        _ => st.vault.obfuscate_if_enabled(&st.db, &input.text),
    };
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

    /// Half a private key is not recognised, so the command tool has to ask before it cuts.
    #[cfg(unix)]
    #[test]
    fn a_long_output_that_is_cut_inside_a_private_key_shows_nothing_of_it() {
        use eva_harness::{tools::RunCommandTool, Tool, ToolContext, Workspace};
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let hook = DaemonToolSecretHook::new(&db, "");
        let key = format!("-----BEGIN {0}-----\n{1}-----END {0}-----\n", "PRIVATE KEY", format!("{}\n", "Zq9x".repeat(16)).repeat(25));
        let workspace = Workspace::new(dir.path()).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let ctx = ToolContext { output_limit: 6_000, secret_hook: Some(&hook), ..ToolContext::new(&workspace, &cancel) };
        for rows_after in [100, 150, 200] {
            let rows = |count: usize| (0..count).map(|n| format!("row {n:05} of log\n")).collect::<String>();
            std::fs::write(dir.path().join("log.txt"), format!("{}{key}{}", rows(800), rows(rows_after))).unwrap();
            let out = RunCommandTool.run(serde_json::json!({"program": "cat", "args": ["log.txt"]}), &ctx);
            let shown = hook.scrub_output(&out.content);
            assert!(!shown.contains("Zq9x") && shown.contains("left out here]"), "{rows_after}: {shown}");
        }
    }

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
            &[ToolUsageRecord { allowed: false, name: "demo".into(), summary: echo.clone(), duration_ms: 0, failed: false }],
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

//! Both interfaces read this catalog from the owner's data folder.
mod common;
use common::run_eva_cmd;
use serde_json::{json, Value};
use std::process::Command;

#[test]
fn native_preset_cli_saves_selects_and_clears_without_changing_provider_settings() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let config = r#"
[[lanes]]
id = "desk"
kind = "openai"
base_url = "http://127.0.0.1:8080/v1"
model = "demo-model"
[[lanes]]
id = "offline"
kind = "openai"
enabled = false
base_url = "http://127.0.0.1:8081/v1"
model = "demo-small"
[[lanes]]
id = "plan"
kind = "codex"
model = "demo-large"
[[lanes]]
id = "mixed"
kind = "codex"
model = "demo-large"
api_key_env = "DEMO_KEY"
[[lanes]]
id = "program"
kind = "cli"
model = "demo-large"
[[lanes]]
id = "unnamed"
kind = "openai"
base_url = "http://127.0.0.1:8082/v1"
"#;
    let file = data.join("eva.toml");
    std::fs::write(&file, config).unwrap();
    let run = |args: &[&str], success: bool, nested: bool| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
        cmd.args(["--json", "native"])
            .args(args)
            .current_dir(data)
            .env("HOME", data)
            .env("USERPROFILE", data)
            .env("EVA_HOME", data)
            .env("EVA_NO_FIXED_PATHS", "1")
            .env_remove("EVA_STARTED_BY_EVA");
        if nested {
            cmd.env("EVA_STARTED_BY_EVA", "1");
        }
        let output = run_eva_cmd(&mut cmd);
        assert_eq!(output.status.success(), success, "{args:?} {output:?}");
        if !success {
            return Value::Null;
        }
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let ok = |args: &[&str]| run(args, true, false);
    assert_eq!(ok(&[])["presets"], json!([]));
    run(
        &["add", "coding", "--primary", "desk", "--worker", "offline"],
        false,
        false,
    );
    for invalid in ["mixed", "program", "unnamed"] {
        run(&["add", "coding", "--primary", "desk", "--worker", invalid], false, false);
    }
    let routed = ok(&["add", "review", "--primary", "desk", "--role", "reviewer=plan"]);
    assert_eq!(routed["presets"][0]["routes"]["reviewer"], "plan");
    ok(&["remove", "review"]);
    let list = ok(&["add", "coding", "--primary", "desk"]);
    assert_eq!(list["presets"], json!([{"name":"coding","primary":"desk"}]));
    assert!(list["active"].is_null());
    run(&["use", "coding"], false, true);
    assert!(ok(&["list"])["active"].is_null());
    assert_eq!(ok(&["use", "coding"])["active"], "coding");
    run(&["remove", "coding"], false, false);
    assert_eq!(ok(&["list"])["active"], "coding");
    assert!(ok(&["clear"])["active"].is_null());
    assert_eq!(ok(&["remove", "coding"])["presets"], json!([]));
    let db = rusqlite::Connection::open(data.join("eva.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )
    .unwrap();
    db.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES ('models.order', ?1)",
        [json!({"off":["plan"]}).to_string()],
    ).unwrap();
    run(&["add", "skipped", "--primary", "desk", "--worker", "plan"], false, false);
    ok(&["add", "allowed", "--primary", "desk"]);
    db.execute(
        "INSERT OR REPLACE INTO settings(key,value) VALUES ('model_router.providers', ?1)",
        [json!([{"id":"desk","enabled":false}]).to_string()],
    )
    .unwrap();
    run(&["add", "stale", "--primary", "desk"], false, false);
    db.execute(
        "UPDATE settings SET value='broken' WHERE key='model_router.providers'",
        [],
    )
    .unwrap();
    run(&["add", "unknown", "--primary", "desk"], false, false);
    assert_eq!(std::fs::read_to_string(file).unwrap(), config);
}

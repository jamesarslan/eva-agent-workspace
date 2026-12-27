#![cfg(feature = "full")]
#![forbid(unsafe_code)]

mod common;

use common::run_eva_cmd;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "eva-cli-look-{tag}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        Self { path: dir }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn eva_command(args: &[&str], scratch: &ScratchDir) -> Command {
    let home = scratch.path().join("home");
    let eva_home = scratch.path().join("eva-home");
    fs::create_dir_all(&home).expect("create temp home");
    fs::create_dir_all(&eva_home).expect("create temp eva_home");

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("EVA_HOME", &eva_home)
        .env("HOME", &home)
        .env("USERPROFILE", &home);
    cmd
}

#[test]
fn eva_look_plain_and_json_and_secret_redaction() {
    let scratch = ScratchDir::new("basic");
    let repo = scratch.path().join("demo-repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(
        repo.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(repo.join("src/lib.rs"), "#[test]\nfn ok() {}\n").unwrap();

    let env_secret = "VERY_PRIVATE_ENV_TOKEN_11223344";
    fs::write(repo.join(".env"), format!("SECRET={env_secret}\n")).unwrap();

    let repo_str = repo.to_string_lossy().into_owned();

    // Plain output
    let plain_out = run_eva_cmd(&mut eva_command(&["look", &repo_str], &scratch));
    assert!(
        plain_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&plain_out.stderr)
    );
    let plain = String::from_utf8_lossy(&plain_out.stdout);
    assert!(plain.contains("Languages: Rust"));
    assert!(plain.contains("cargo"));
    assert!(plain.contains(".env"));
    assert!(!plain.contains(env_secret), "plain output must not leak .env content");
    let proposed_idx = plain.find("Proposed check:").expect("Proposed check section");
    let risks_idx = plain.find("Risks:").expect("Risks section");
    assert!(proposed_idx > risks_idx, "Proposed check must appear last");

    // JSON output
    let json_out = run_eva_cmd(&mut eva_command(&["look", "--json", &repo_str], &scratch));
    assert!(
        json_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let json_text = String::from_utf8_lossy(&json_out.stdout);
    assert!(!json_text.contains(env_secret), "JSON output must not leak .env content");
    let parsed: Value = serde_json::from_str(&json_text).expect("valid JSON");
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["languages"][0]["name"], "Rust");
    assert_eq!(parsed["proposed_check"]["commands"][0], "cargo test");
}

#[test]
fn eva_look_missing_folder_returns_one_sentence_and_nonzero() {
    let scratch = ScratchDir::new("missing");
    let missing = scratch.path().join("nope");
    let missing_str = missing.to_string_lossy().into_owned();

    let out = run_eva_cmd(&mut eva_command(&["look", &missing_str], &scratch));
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    let trimmed = stderr.trim();
    assert!(!trimmed.is_empty());
    assert_eq!(trimmed.lines().count(), 1, "error should be one sentence: {trimmed}");
    assert!(trimmed.contains("does not exist"));

    let json_out = run_eva_cmd(&mut eva_command(&["look", "--json", &missing_str], &scratch));
    assert!(!json_out.status.success());
    let parsed: Value = serde_json::from_slice(&json_out.stdout).expect("JSON error object");
    assert!(parsed["error"].as_str().unwrap().contains("does not exist"));
}

#[test]
fn look_agents_prints_and_emits_json() {
    let scratch = ScratchDir::new("look-agents");
    let repo = scratch.path().join("demo-repo");
    fs::create_dir_all(repo.join(".github")).unwrap();
    fs::create_dir_all(repo.join(".workbench-cli")).unwrap();
    fs::write(repo.join("AGENTS.md"), "# Agent rules\n").unwrap();
    fs::write(repo.join("CLAUDE.md"), "# Claude rules\n").unwrap();
    fs::write(repo.join(".cursorrules"), "Be concise.\n").unwrap();
    fs::write(repo.join(".github/copilot-instructions.md"), "Keep diffs small.\n").unwrap();
    fs::write(repo.join(".workbench-cli/policy.toml"), "mode = \"safe\"\n").unwrap();

    let repo_str = repo.to_string_lossy().into_owned();

    let plain = run_eva_cmd(&mut eva_command(&["look", &repo_str, "--agents"], &scratch));
    assert!(
        plain.status.success(),
        "plain eva look --agents failed: {}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(stdout.contains("Claude Code:"), "stdout:\n{stdout}");
    assert!(stdout.contains("CLAUDE.md"), "stdout:\n{stdout}");
    assert!(stdout.contains("GitHub Copilot:"), "stdout:\n{stdout}");
    assert!(stdout.contains(".github/copilot-instructions.md"), "stdout:\n{stdout}");
    assert!(stdout.contains("Workbench CLI:"), "stdout:\n{stdout}");
    assert!(stdout.contains(".workbench-cli/policy.toml"), "stdout:\n{stdout}");

    let json_out = run_eva_cmd(&mut eva_command(
        &["look", &repo_str, "--agents", "--json"],
        &scratch,
    ));
    assert!(
        json_out.status.success(),
        "json eva look --agents failed: {}",
        String::from_utf8_lossy(&json_out.stderr)
    );
    let parsed: Value = serde_json::from_slice(&json_out.stdout).expect("valid JSON");
    let with_instructions = parsed["agents_with_instructions"]
        .as_array()
        .expect("agents_with_instructions array");
    assert!(with_instructions.iter().any(|v| v == "Claude Code"));
    assert!(with_instructions.iter().any(|v| v == "Cursor"));
    assert!(with_instructions.iter().any(|v| v == "GitHub Copilot"));
    assert!(with_instructions.iter().any(|v| v == "Workbench CLI"));
}

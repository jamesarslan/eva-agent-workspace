#![cfg(feature = "full")]
mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use common::{run_eva_cmd, wait_child_with_timeout, DEFAULT_CMD_TIMEOUT};
use eva_factory::{
    default_protected_paths, DeliverConfig, DeliverMode, ExtraStages, FactoryLevel, FactoryRecipe,
    FactoryState, FactoryStore, LimitsConfig, ProofConfig, RECIPE_VERSION,
};
use eva_packs::{save_registry, InstalledPackRecord, PacksRegistry, PACKS_SCHEMA_VERSION};
use serde_json::Value;

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "eva-templates-cli-{prefix}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn eva_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_eva"))
}

fn eva_cmd(eva_home: &Path, cwd: &Path) -> Command {
    let mut cmd = Command::new(eva_bin());
    cmd.env_remove("EVA_STARTED_BY_EVA").current_dir(cwd);
    cmd.env("EVA_HOME", eva_home);
    cmd.env("EVA_NO_FIXED_PATHS", "1");
    cmd.env("NO_COLOR", "1");
    cmd
}

#[test]
fn templates_list_default_and_filtered_plain_and_json() {
    let home = TempDir::new("list");
    let work = TempDir::new("list-cwd");

    // Bare `eva templates` lists all three groups.
    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.arg("templates");
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Chat starters"));
    assert!(stdout.contains("Work recipes"));
    assert!(stdout.contains("Code factory jobs"));
    assert!(stdout.contains("explain-new"));
    assert!(stdout.contains("summarize-web-page"));
    assert!(stdout.contains("fix-failing-test"));
    assert!(stdout.contains("eva packs setup research-reading"));

    // `--kind work --json` returns only work templates.
    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "list", "--kind", "work", "--json"]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let parsed: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    let templates = parsed["templates"].as_array().expect("templates array");
    assert!(templates.len() >= 6);
    assert!(templates.iter().all(|t| t["template"]["kind"] == "work"));

    // `--level build --json` returns only factory templates.
    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "list", "--level", "build", "--json"]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let parsed: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    let templates = parsed["templates"].as_array().expect("templates array");
    assert!(templates.len() >= 6);
    assert!(templates.iter().all(|t| t["template"]["level"] == "build"));
}

#[test]
fn templates_show_plain_and_json() {
    let home = TempDir::new("show");
    let work = TempDir::new("show-cwd");

    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "show", "explain-new"]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("Explain something from scratch"));
    assert!(stdout.contains("Blanks"));
    assert!(stdout.contains("topic"));
    assert!(stdout.contains("length"));

    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "show", "explain-new", "--json"]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let parsed: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert_eq!(parsed["template"]["id"], "explain-new");
    assert_eq!(parsed["source"], "built_in");
    assert_eq!(parsed["ready"], true);
}

#[test]
fn user_template_and_builtin_override_in_cli() {
    let home = TempDir::new("override");
    let work = TempDir::new("override-cwd");
    let tpl_dir = home.0.join("templates");
    fs::create_dir_all(&tpl_dir).expect("create templates dir");

    fs::write(
        tpl_dir.join("my-custom.toml"),
        r#"id = "my-custom"
title = "My custom starter"
description = "A personal template from EVA_HOME."
kind = "chat"
level = "chat"
words = "Write a short poem about {subject}."

[[blanks]]
name = "subject"
question = "What is the poem about?"
"#,
    )
    .expect("write custom template");

    fs::write(
        tpl_dir.join("override-explain.toml"),
        r#"id = "explain-new"
title = "Custom explain-new"
description = "User version replacing the built-in."
kind = "chat"
level = "chat"
words = "Explain {topic} briefly."

[[blanks]]
name = "topic"
question = "Topic?"
"#,
    )
    .expect("write override template");

    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "list", "--kind", "chat"]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("my-custom"));
    assert!(stdout.contains("[custom]"));
    assert!(stdout.contains("Custom explain-new [custom, replaces built-in]"));

    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "list", "--kind", "chat", "--json"]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let parsed: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    let list = parsed["templates"].as_array().expect("array");
    let overridden = list
        .iter()
        .find(|t| t["template"]["id"] == "explain-new")
        .expect("explain-new entry");
    assert_eq!(overridden["source"], "user_overrides_built_in");
    assert_eq!(overridden["overrides_built_in"], true);
}

#[test]
fn templates_check_valid_and_broken_reports_line() {
    let home = TempDir::new("check");
    let work = TempDir::new("check-cwd");

    let good_file = work.0.join("good.toml");
    fs::write(
        &good_file,
        r#"id = "good-one"
title = "Good template"
description = "Valid one-line description."
kind = "chat"
level = "chat"
words = "Hello {name}."

[[blanks]]
name = "name"
question = "What is your name?"
"#,
    )
    .expect("write good.toml");

    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "check", good_file.to_str().unwrap()]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("OK:"));

    let bad_file = work.0.join("bad.toml");
    fs::write(
        &bad_file,
        r#"id = "bad-one"
title = "Bad template"
description = "Has an undeclared placeholder."
kind = "chat"
level = "chat"
words = "Hello {unknown_blank}."
"#,
    )
    .expect("write bad.toml");

    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "check", bad_file.to_str().unwrap()]);
    let out = run_eva_cmd(&mut cmd);
    assert!(!out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("line 6"), "stdout was: {stdout}");

    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "check", bad_file.to_str().unwrap(), "--json"]);
    let out = run_eva_cmd(&mut cmd);
    assert!(!out.status.success());
    let parsed: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["issue"]["line"], 6);
}

#[test]
fn templates_use_with_all_set_with_prompted_blank_and_with_print() {
    let home = TempDir::new("use");
    let work = TempDir::new("use-cwd");

    // 1. `--print` with all blanks set via `--set`.
    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args([
        "templates",
        "use",
        "explain-new",
        "--set",
        "topic=sourdough starters",
        "--set",
        "length=two paragraphs",
        "--print",
    ]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("sourdough starters"));
    assert!(stdout.contains("two paragraphs"));
    assert!(!stdout.contains("eva chat"));

    // 2. One blank set, one blank asked via stdin, `--print`.
    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args([
        "templates",
        "use",
        "explain-new",
        "--set",
        "length=one paragraph",
        "--print",
    ]);
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn eva");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        writeln!(stdin, "solar eclipses").expect("write answer");
    }
    let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("solar eclipses"));
    assert!(stdout.contains("one paragraph"));

    // 3. Work routine template prints `eva routines add "..."` and missing needs.
    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args([
        "templates",
        "use",
        "morning-brief",
        "--set",
        "time=07:30",
        "--set",
        "topics=project status",
    ]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("eva routines add \""), "stdout: {stdout}");
    assert!(stdout.contains("07:30"));
    assert!(stdout.contains("eva packs setup paid-chat"));

    // 4. `--json` form of `use`.
    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args([
        "templates",
        "use",
        "summarize-web-page",
        "--set",
        "url=https://example.com/article",
        "--set",
        "focus=key facts",
        "--json",
    ]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let parsed: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert_eq!(parsed["filled"]["id"], "summarize-web-page");
    assert!(parsed["next_command"]
        .as_str()
        .unwrap()
        .starts_with("eva run \""));
    assert_eq!(parsed["ready"], false);
}

#[test]
fn needs_transition_from_unmet_to_met() {
    let home = TempDir::new("needs");
    let work = TempDir::new("needs-cwd");

    // Initially `summarize-web-page` needs pack `research-reading` and a tool model.
    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "show", "summarize-web-page", "--json"]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let before: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert_eq!(before["ready"], false);

    // Mark `research-reading` and `paid-chat` packs complete in temp EVA_HOME/packs.json.
    let mut reg = PacksRegistry {
        schema: PACKS_SCHEMA_VERSION,
        ..Default::default()
    };
    reg.packs.insert(
        "research-reading".to_string(),
        InstalledPackRecord {
            pack_id: "research-reading".to_string(),
            complete: true,
            without_local_model: false,
            existing_local_model: None,
            engine_backend: None,
            model_id: None,
            kits: Vec::new(),
            files: Vec::new(),
        },
    );
    reg.packs.insert(
        "paid-chat".to_string(),
        InstalledPackRecord {
            pack_id: "paid-chat".to_string(),
            complete: true,
            without_local_model: true,
            existing_local_model: None,
            engine_backend: None,
            model_id: None,
            kits: Vec::new(),
            files: Vec::new(),
        },
    );
    save_registry(&home.0, &reg).expect("save packs registry");

    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args(["templates", "show", "summarize-web-page", "--json"]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let after: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert_eq!(after["ready"], true);

    // Now test factory need transition: create a code folder marker + saved factory recipe.
    fs::create_dir_all(work.0.join(".git")).expect("create .git dir");
    let store = FactoryStore::new(&home.0);
    let checks = vec!["true".to_string()];
    let recipe = FactoryRecipe {
        version: RECIPE_VERSION,
        name: "demo-app".to_string(),
        folder: work.0.display().to_string(),
        rules_file: None,
        checks: checks.clone(),
        worker: "auto".to_string(),
        level: FactoryLevel::Guarded,
        repair_passes: 2,
        deliver: DeliverConfig {
            mode: DeliverMode::Branch,
            target_branch: None,
            merge_to_main: false,
        },
        plugins: Vec::new(),
        kits: Vec::new(),
        protected_paths: default_protected_paths(&checks, None),
        limits: LimitsConfig::default(),
        stages: ExtraStages::default(),
        proof: ProofConfig::default(),
        notes: None,
        purpose: None,
        planner_model: None,
    };
    store
        .save_eva_only(&recipe, &FactoryState::default())
        .expect("save factory recipe");
    let mut cmd = eva_cmd(&home.0, &work.0);
    cmd.args([
        "templates",
        "use",
        "fix-failing-test",
        "--set",
        "test_name=demo_test",
        "--set",
        "symptom=fails",
        "--json",
    ]);
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success());
    let factory_use: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert_eq!(factory_use["ready"], true);
    assert!(factory_use["next_command"]
        .as_str()
        .unwrap()
        .starts_with("eva factory run demo-app \""));
}

#[test]
fn templates_fail_strictly_on_broken_eva_toml_and_succeed_when_absent_or_valid() {
    let home = TempDir::new("broken-toml");
    let work = TempDir::new("broken-toml-cwd");

    // 1. Fresh install (eva.toml absent): list, show, and use --print all succeed.
    for args in [
        &["templates", "list"][..],
        &["templates", "show", "explain-new"][..],
        &[
            "templates",
            "use",
            "explain-new",
            "--set",
            "topic=rust ownership",
            "--print",
        ][..],
    ] {
        let mut cmd = eva_cmd(&home.0, &work.0);
        cmd.args(args);
        let out = run_eva_cmd(&mut cmd);
        assert!(
            out.status.success(),
            "expected success with absent eva.toml for {:?}, stderr: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 2. Broken eva.toml: list, show, and use --print all fail with the exact shared
    //    one-sentence settings-file error matching `eva settings show`.
    let config_path = home.0.join("eva.toml");
    fs::write(&config_path, "lanes = [broken\n").expect("write broken eva.toml");

    let mut settings_cmd = eva_cmd(&home.0, &work.0);
    settings_cmd.args(["settings", "show"]);
    let settings_out = run_eva_cmd(&mut settings_cmd);
    assert!(!settings_out.status.success());
    let expected_err = String::from_utf8_lossy(&settings_out.stderr)
        .trim()
        .to_string();
    assert!(
        expected_err.contains(&format!(
            "Settings file {} could not be read at line ",
            config_path.display()
        )),
        "unexpected reference error from settings show: {expected_err}"
    );
    assert!(
        expected_err.contains(", column "),
        "expected column in reference error: {expected_err}"
    );

    for args in [
        &["templates", "list"][..],
        &["templates", "show", "explain-new"][..],
        &["templates", "use", "explain-new", "--print"][..],
        &[
            "templates",
            "use",
            "explain-new",
            "--set",
            "topic=rust ownership",
            "--print",
        ][..],
    ] {
        let mut cmd = eva_cmd(&home.0, &work.0);
        cmd.args(args);
        let out = run_eva_cmd(&mut cmd);
        assert!(
            !out.status.success(),
            "expected failure on broken eva.toml for {:?}, stdout: {}",
            args,
            String::from_utf8_lossy(&out.stdout)
        );
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        assert_eq!(
            stderr, expected_err,
            "error mismatch for {:?}\ngot:      {stderr}\nexpected: {expected_err}",
            args
        );
    }

    // 3. Valid eva.toml: list, show, and use --print all succeed again.
    fs::write(&config_path, "[web]\nreader_url = \"http://127.0.0.1:3002\"\n")
        .expect("write valid eva.toml");
    for args in [
        &["templates", "list"][..],
        &["templates", "show", "explain-new"][..],
        &[
            "templates",
            "use",
            "explain-new",
            "--set",
            "topic=rust ownership",
            "--print",
        ][..],
    ] {
        let mut cmd = eva_cmd(&home.0, &work.0);
        cmd.args(args);
        let out = run_eva_cmd(&mut cmd);
        assert!(
            out.status.success(),
            "expected success with valid eva.toml for {:?}, stderr: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

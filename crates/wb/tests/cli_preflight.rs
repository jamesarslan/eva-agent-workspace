use std::path::PathBuf;
use std::process::{Command, Output};

#[cfg(windows)]
const VERIFY_PASS: &str = "cmd /C exit 0";
#[cfg(not(windows))]
const VERIFY_PASS: &str = "true";

#[cfg(windows)]
const VERIFY_FAIL: &str = "cmd /C exit 1";
#[cfg(not(windows))]
const VERIFY_FAIL: &str = "false";

fn temp_profile(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "wb-cli-test-{label}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_wb(profile_dir: &PathBuf, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wb")).env_remove("EVA_STARTED_BY_EVA")
        .args(args)
        .env("USERPROFILE", profile_dir)
        .env("EVA_HOME", profile_dir)
        .output()
        .expect("spawn wb")
}

#[test]
fn doctor_ready_route_exits_zero_plain_and_json() {
    let home = temp_profile("doctor-ready");

    let plain = run_wb(&home, &["doctor", "--profile", "replay"]);
    assert!(
        plain.status.success(),
        "expected exit 0, got {:?}: stdout={} stderr={}",
        plain.status.code(),
        String::from_utf8_lossy(&plain.stdout),
        String::from_utf8_lossy(&plain.stderr)
    );
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(stdout.contains("READY"), "expected READY in plain output, got:\n{stdout}");

    let json_out = run_wb(&home, &["doctor", "--profile", "replay", "--json"]);
    assert!(json_out.status.success(), "expected exit 0 for --json");
    let v: serde_json::Value = serde_json::from_slice(&json_out.stdout).expect("valid doctor json");
    assert_eq!(v["route_preflight"]["ready"], serde_json::json!(true));
    for key in [
        "version",
        "engine",
        "system",
        "openrouter_key_configured",
        "harnesses",
        "local_endpoints",
        "route_preflight",
        "registry_db",
    ] {
        assert!(v.get(key).is_some(), "missing expected JSON key `{key}`");
    }

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn doctor_unknown_policy_exits_nonzero_plain_and_json() {
    let home = temp_profile("doctor-bogus-policy");

    let plain = run_wb(&home, &["doctor", "--policy", "bogus"]);
    assert!(!plain.status.success(), "expected non-zero exit for unknown policy");
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(stdout.contains("BLOCKED"), "expected BLOCKED in output, got:\n{stdout}");

    let json_out = run_wb(&home, &["doctor", "--policy", "bogus", "--json"]);
    assert!(!json_out.status.success(), "expected non-zero exit for unknown policy --json");
    let v: serde_json::Value = serde_json::from_slice(&json_out.stdout).expect("valid doctor json");
    assert_eq!(v["route_preflight"]["ready"], serde_json::json!(false));
    assert!(v.get("version").is_some());
    assert!(v.get("system").is_some());
    assert!(v.get("harnesses").is_some());
    assert!(v.get("route_preflight").is_some());

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn doctor_agy_only_refused_profile_exits_nonzero_plain_and_json() {
    let home = temp_profile("doctor-agy-refused");

    let plain = run_wb(&home, &["doctor", "--policy", "agy-only", "--profile", "omp-claude"]);
    assert!(!plain.status.success(), "expected non-zero exit for agy-only refusal");
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(stdout.contains("BLOCKED"), "expected BLOCKED in output, got:\n{stdout}");

    let json_out = run_wb(
        &home,
        &["doctor", "--policy", "agy-only", "--profile", "omp-claude", "--json"],
    );
    assert!(!json_out.status.success(), "expected non-zero exit for agy-only refusal --json");
    let v: serde_json::Value = serde_json::from_slice(&json_out.stdout).expect("valid doctor json");
    assert_eq!(v["route_preflight"]["ready"], serde_json::json!(false));

    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn refused_run_exits_nonzero_and_leaves_run_list_empty() {
    let home = temp_profile("refused-run");

    let r1 = run_wb(&home, &["run", "test task", "--policy", "bogus"]);
    assert!(!r1.status.success(), "expected non-zero exit for refused plain run");

    let r2 = run_wb(
        &home,
        &[
            "run",
            "test task",
            "--policy",
            "agy-only",
            "--profile",
            "omp-claude",
            "--json",
        ],
    );
    assert!(!r2.status.success(), "expected non-zero exit for refused --json run");
    let err_json: serde_json::Value = serde_json::from_slice(&r2.stdout).expect("valid error json");
    assert!(err_json.get("error").and_then(|v| v.as_str()).is_some());

    let list_out = run_wb(&home, &["list", "--json"]);
    assert!(list_out.status.success(), "wb list --json should succeed");
    let list_json: serde_json::Value = serde_json::from_slice(&list_out.stdout).expect("valid list json");
    let instances = list_json["instances"]
        .as_array()
        .expect("list json should contain instances array");
    assert!(
        instances.is_empty(),
        "refused runs must not leave rows in list, got: {instances:?}"
    );

    let _ = std::fs::remove_dir_all(&home);
}

fn init_temp_git_repo(label: &str) -> (PathBuf, PathBuf) {
    let root = temp_profile(label);
    let repo = root.join("demo-repo");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [
        vec!["init"],
        vec!["config", "user.name", "Test User"],
        vec!["config", "user.email", "test@example.com"],
    ] {
        let out = Command::new("git").args(["-C", &repo.to_string_lossy()]).args(args).output().unwrap();
        assert!(out.status.success(), "git init failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    std::fs::write(repo.join("README.md"), "# demo-repo\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "target/\n").unwrap();
    for args in [vec!["add", "-A"], vec!["commit", "-m", "initial"]] {
        let out = Command::new("git").args(["-C", &repo.to_string_lossy()]).args(args).output().unwrap();
        assert!(out.status.success(), "git commit failed: {}", String::from_utf8_lossy(&out.stderr));
    }
    (root, repo)
}

fn make_isolated_bin_dir(root: &std::path::Path) -> PathBuf {
    let bin_dir = root.join("bin");
    std::fs::create_dir_all(&bin_dir).unwrap();
    #[cfg(unix)]
    {
        for tool in ["git", "sh", "true", "false"] {
            if let Ok(found) = which::which(tool) {
                let dst = bin_dir.join(tool);
                let _ = std::os::unix::fs::symlink(found, dst);
            }
        }
    }
    bin_dir
}

fn write_stub_cli(bin_dir: &std::path::Path, name: &str, unix_body: &str, win_body: &str) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let _ = unix_body;
        let p = bin_dir.join(format!("{name}.cmd"));
        std::fs::write(&p, format!("@echo off\r\n{win_body}\r\n")).unwrap();
        p
    }
    #[cfg(not(target_os = "windows"))]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = win_body;
        let p = bin_dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{unix_body}\n")).unwrap();
        let mut perms = std::fs::metadata(&p).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&p, perms).unwrap();
        p
    }
}

fn run_wb_isolated(profile_dir: &std::path::Path, bin_dir: &std::path::Path, args: &[&str]) -> Output {
    #[cfg(windows)]
    let isolated_path = {
        let mut dirs = vec![bin_dir.to_path_buf()];
        if let Ok(git) = which::which("git") {
            if let Some(parent) = git.parent() {
                dirs.push(parent.to_path_buf());
            }
        }
        if let Some(sys_root) = std::env::var_os("SystemRoot") {
            dirs.push(PathBuf::from(sys_root).join("System32"));
        }
        std::env::join_paths(dirs).expect("join isolated PATH")
    };
    #[cfg(not(windows))]
    let isolated_path = bin_dir.as_os_str();

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wb"));
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .current_dir(profile_dir)
        .env("USERPROFILE", profile_dir)
        .env("HOME", profile_dir)
        .env("EVA_HOME", profile_dir)
        .env("PATH", isolated_path)
        .env_remove("WB_OMP_BIN")
        .env_remove("WB_CLAUDE_BIN")
        .env_remove("WB_PI_BIN")
        .env_remove("WB_AGY_BIN")
        .env_remove("WB_LAUNCH_BIN")
        .env_remove("OMP_PROFILE")
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("WB_OMP_CONFIG");
    cmd.output().expect("spawn wb")
}

#[test]
fn pinned_omp_preflight_launch_and_run_use_only_one_named_worker() {
    let (root, repo) = init_temp_git_repo("pinned-omp");
    let home = root.join("home");
    let cfg = home.join(".omp").join("agent");
    std::fs::create_dir_all(&cfg).unwrap();
    let path = cfg.join("config.yml");
    std::fs::write(&path, "modelPresets:\n  Studio.v2_A:\n    default: example\n  Backup:\n    default: backup\n").unwrap();
    let bin = make_isolated_bin_dir(&root);
    stub_new_omp(&bin);
    let name = "omp-preset:Studio.v2_A";
    let project = repo.to_str().unwrap();
    let call = |args: &[&str]| run_wb_isolated(&home, &bin, args);
    let check = call(&["doctor", "--profile", name, "--read-only", "--json"]);
    let doc: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    let route = &doc["route_preflight"];
    assert!(check.status.success(), "{route}");
    assert_eq!(route["fallback_chain"], serde_json::json!(["Studio.v2_A"]));
    assert_eq!(route["resolved_argv"], serde_json::json!([
        "-p", "--no-session", "--mode", "json", "--preset", "Studio.v2_A",
        "--no-tools", "--tools", "read,grep,glob", "<stdin>"
    ]));
    let launch = ["launch", "--repo", project, "--profile", name, "--trust", "--dry-run", "--json"];
    let result = call(&launch);
    let plan: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(result.status.success(), "{plan}");
    assert_eq!(plan["plan"]["args"], serde_json::json!(["--preset", "Studio.v2_A"]));
    assert_eq!(plan["launched"], false);
    let run = ["run", "pinned review", "--workflow", "direct", "--repo", project, "--profile", name,
        "--min-free-ram-gb", "0.05", "--verify-cmd", VERIFY_PASS, "--json"];
    let result = call(&run);
    let receipt: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(result.status.success(), "{receipt}");
    assert_eq!(receipt["profile"], name);
    assert_eq!(receipt["check_outcome"], "pass");
    // A rename after a saved selection is a refusal, never permission to pick another account.
    std::fs::write(path, "modelPresets:\n  Backup:\n    default: backup\n").unwrap();
    for args in [&launch[..], &run[..]] {
        let rejected = call(args);
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stdout).contains("selected OMP preset"));
    }
    std::fs::remove_dir_all(root).unwrap();
}

fn stub_old_omp(bin_dir: &std::path::Path) {
    write_stub_cli(
        bin_dir,
        "omp",
        r#"
if [ "$1" = "--version" ]; then echo "omp/19.1.0"; exit 0; fi
if [ "$1" = "--help" ]; then echo "Usage: omp [options]"; echo "  --approval-mode <mode>"; exit 0; fi
exit 1
"#,
        "if \"%1\"==\"--version\" (echo omp/19.1.0 & exit /b 0)\r\nif \"%1\"==\"--help\" (echo   --approval-mode & exit /b 0)\r\nexit /b 1",
    );
}

fn stub_new_omp(bin_dir: &std::path::Path) {
    write_stub_cli(
        bin_dir,
        "omp",
        r#"
if [ "$1" = "--version" ]; then echo "omp/19.4.0"; exit 0; fi
if [ "$1" = "--help" ]; then echo "Usage: omp [options]"; echo "  --preset <name>"; echo "  --no-tools"; echo "  --tools <names>"; echo "  --approval-mode <mode>"; exit 0; fi
echo "change from omp" > changed.txt
echo '{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"done"}],"usage":{"input":10,"output":5}}}'
"#,
        "if \"%1\"==\"--version\" (echo omp/19.4.0 & exit /b 0)\r\nif \"%1\"==\"--help\" (echo   --preset & echo   --no-tools & echo   --tools & echo   --approval-mode & exit /b 0)\r\necho change from omp > changed.txt\r\necho {\"type\":\"message_end\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"done\"}],\"usage\":{\"input\":10,\"output\":5}}}",
    );
}

fn stub_claude(bin_dir: &std::path::Path, write_secret: bool) {
    let edit_unix = if write_secret {
        // Constructed at runtime so secret scanners never see a literal token in test source.
        r#"printf 'key=%s%s\n' 'ghp_' 'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789' > leaked.txt"#
    } else {
        r#"echo "change from claude" > changed.txt"#
    };
    let edit_win = if write_secret {
        "set \"P=ghp_\"\r\necho key=%P%ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789> leaked.txt"
    } else {
        "echo change from claude > changed.txt"
    };
    write_stub_cli(
        bin_dir,
        "claude",
        &format!(
            r#"
if [ "$1" = "--version" ]; then echo "2.1.0 (Claude Code)"; exit 0; fi
{edit_unix}
echo '{{"result":"done","usage":{{"input_tokens":12,"output_tokens":6}}}}'
"#
        ),
        &format!(
            "if \"%1\"==\"--version\" (echo 2.1.0 & exit /b 0)\r\n{edit_win}\r\necho {{\"result\":\"done\",\"usage\":{{\"input_tokens\":12,\"output_tokens\":6}}}}"
        ),
    );
}

fn stub_agy(bin_dir: &std::path::Path) {
    write_stub_cli(
        bin_dir,
        "agy",
        r#"
if [ "$1" = "--version" ]; then echo "agy 1.2.3"; exit 0; fi
echo "change from agy" > changed.txt
echo '{"type":"result","result":"done"}'
"#,
        "if \"%1\"==\"--version\" (echo agy 1.2.3 & exit /b 0)\r\necho change from agy > changed.txt\r\necho {\"type\":\"result\",\"result\":\"done\"}",
    );
}

#[test]
fn auto_skips_old_omp_to_claude_cli_in_doctor_and_run_and_explicit_omp_refused() {
    let (root, repo) = init_temp_git_repo("auto-old-omp-claude");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let bin_dir = make_isolated_bin_dir(&root);
    stub_old_omp(&bin_dir);
    stub_claude(&bin_dir, false);

    // wb doctor (default = auto), plain and --json
    let doc_plain = run_wb_isolated(&home, &bin_dir, &["doctor"]);
    assert!(doc_plain.status.success(), "doctor plain failed: {}", String::from_utf8_lossy(&doc_plain.stderr));
    let doc_stdout = String::from_utf8_lossy(&doc_plain.stdout);
    assert!(doc_stdout.contains("auto -> claude-cli"), "expected auto -> claude-cli:\n{doc_stdout}");
    assert!(doc_stdout.contains("omp-claude") && doc_stdout.contains("--preset"), "expected skipped omp-claude reason:\n{doc_stdout}");

    let doc_json = run_wb_isolated(&home, &bin_dir, &["doctor", "--profile", "auto", "--json"]);
    assert!(doc_json.status.success());
    let dv: serde_json::Value = serde_json::from_slice(&doc_json.stdout).unwrap();
    assert_eq!(dv["route_preflight"]["ready"], true);
    assert_eq!(dv["route_preflight"]["effective_profile"], "claude-cli");
    let skipped = dv["route_preflight"]["auto_skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0]["profile"], "omp-claude");
    assert!(skipped[0]["reason"].as_str().unwrap().contains("--preset"));

    // wb run -p auto takes claude-cli and records the choice + skipped reason in event 1
    let run_out = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run",
            "demo task",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "direct",
            "-p",
            "auto",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
    );
    assert!(
        run_out.status.success(),
        "auto run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    let rv: serde_json::Value = serde_json::from_slice(&run_out.stdout).unwrap();
    assert_eq!(rv["profile"], "claude-cli");
    let run_id = rv["run_id"].as_str().unwrap();

    let ev_out = run_wb_isolated(&home, &bin_dir, &["events", "--run", run_id, "--json"]);
    assert!(ev_out.status.success());
    let ev_v: serde_json::Value = serde_json::from_slice(&ev_out.stdout).unwrap();
    let events = ev_v.as_array().unwrap();
    assert!(!events.is_empty());
    let first_reason = events[0]["reason"].as_str().unwrap();
    assert!(
        first_reason.contains("claude-cli") && first_reason.contains("omp-claude") && first_reason.contains("--preset"),
        "first event must name chosen profile and skipped profile + reason, got: {first_reason}"
    );

    // Explicit -p omp-claude with old omp is refused as today and leaves no new row
    let before_count = {
        let l = run_wb_isolated(&home, &bin_dir, &["list", "--json"]);
        let lv: serde_json::Value = serde_json::from_slice(&l.stdout).unwrap();
        lv["instances"].as_array().unwrap().len()
    };
    let exp = run_wb_isolated(
        &home,
        &bin_dir,
        &["run", "explicit old omp", "--repo", &repo.to_string_lossy(), "-p", "omp-claude"],
    );
    assert!(!exp.status.success(), "explicit -p omp-claude with old omp must fail");
    let err_txt = String::from_utf8_lossy(&exp.stderr);
    assert!(err_txt.contains("--preset"), "expected --preset refusal, got: {err_txt}");
    let after_count = {
        let l = run_wb_isolated(&home, &bin_dir, &["list", "--json"]);
        let lv: serde_json::Value = serde_json::from_slice(&l.stdout).unwrap();
        lv["instances"].as_array().unwrap().len()
    };
    assert_eq!(before_count, after_count, "refused explicit run must not leave a row");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn auto_nothing_present_fails_lists_all_reasons_and_leaves_no_row() {
    let (root, repo) = init_temp_git_repo("auto-none");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let bin_dir = make_isolated_bin_dir(&root);

    let run_out = run_wb_isolated(
        &home,
        &bin_dir,
        &["run", "no harness task", "--repo", &repo.to_string_lossy(), "-p", "auto"],
    );
    assert!(!run_out.status.success(), "auto with no harnesses must fail");
    let stderr = String::from_utf8_lossy(&run_out.stderr);
    for profile in ["omp-claude", "claude-cli", "pi", "agy-cli"] {
        assert!(stderr.contains(profile), "expected {profile} in error:\n{stderr}");
    }

    let list_out = run_wb_isolated(&home, &bin_dir, &["list", "--json"]);
    let lv: serde_json::Value = serde_json::from_slice(&list_out.stdout).unwrap();
    assert!(lv["instances"].as_array().unwrap().is_empty(), "must leave no row in list");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn auto_with_new_omp_takes_omp_claude_and_agy_only_stays_agy_cli() {
    let (root, repo) = init_temp_git_repo("auto-new-omp-and-agy-only");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let bin_dir = make_isolated_bin_dir(&root);
    stub_new_omp(&bin_dir);
    stub_claude(&bin_dir, false);

    // Capable omp present -> auto picks omp-claude
    let doc = run_wb_isolated(&home, &bin_dir, &["doctor", "--profile", "auto", "--json"]);
    assert!(doc.status.success(), "doctor failed: {}", String::from_utf8_lossy(&doc.stdout));
    let dv: serde_json::Value = serde_json::from_slice(&doc.stdout).unwrap();
    assert_eq!(dv["route_preflight"]["effective_profile"], "omp-claude");
    assert!(dv["route_preflight"]["auto_skipped"].as_array().unwrap().is_empty());

    let run_omp = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "capable omp task", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "auto",
            "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(
        run_omp.status.success(),
        "auto run with capable omp failed: stdout={} stderr={}",
        String::from_utf8_lossy(&run_omp.stdout),
        String::from_utf8_lossy(&run_omp.stderr)
    );
    let rov: serde_json::Value = serde_json::from_slice(&run_omp.stdout).unwrap();
    assert_eq!(rov["profile"], "omp-claude");

    // Under agy-only, auto stays agy-cli (refused when agy absent even though omp & claude exist)
    let agy_missing = run_wb_isolated(&home, &bin_dir, &["doctor", "--policy", "agy-only", "--profile", "auto", "--json"]);
    assert!(!agy_missing.status.success());
    let amv: serde_json::Value = serde_json::from_slice(&agy_missing.stdout).unwrap();
    assert_eq!(amv["route_preflight"]["effective_profile"], "agy-cli");
    assert_eq!(amv["route_preflight"]["ready"], false);

    // Once agy is present, agy-only + auto is ready as agy-cli
    stub_agy(&bin_dir);
    let agy_ok = run_wb_isolated(&home, &bin_dir, &["doctor", "--policy", "agy-only", "--profile", "auto", "--json"]);
    assert!(agy_ok.status.success());
    let aov: serde_json::Value = serde_json::from_slice(&agy_ok.stdout).unwrap();
    assert_eq!(aov["route_preflight"]["effective_profile"], "agy-cli");
    assert_eq!(aov["route_preflight"]["ready"], true);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn closing_event_kinds_and_repo_git_exclude_across_outcomes() {
    let (root, repo) = init_temp_git_repo("closing-kinds-and-exclude");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let bin_dir = make_isolated_bin_dir(&root);
    stub_claude(&bin_dir, false);

    let orig_gitignore = std::fs::read_to_string(repo.join(".gitignore")).unwrap();

    // 1. Completed run (committed, not merged) -> run_completed
    let r_comp = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "commit only", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", VERIFY_PASS, "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(r_comp.status.success(), "completed run failed: {}", String::from_utf8_lossy(&r_comp.stderr));
    let v_comp: serde_json::Value = serde_json::from_slice(&r_comp.stdout).unwrap();
    assert_eq!(v_comp["status"], "completed");
    let id_comp = v_comp["run_id"].as_str().unwrap();
    let ev_comp: serde_json::Value = serde_json::from_slice(
        &run_wb_isolated(&home, &bin_dir, &["events", "--run", id_comp, "--json"]).stdout,
    ).unwrap();
    assert_eq!(ev_comp.as_array().unwrap().last().unwrap()["kind"], "run_completed");

    // Check git status --porcelain is empty and .gitignore unchanged
    let status_out = Command::new("git")
        .args(["-C", &repo.to_string_lossy(), "status", "--porcelain"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&status_out.stdout).trim(),
        "",
        "git status --porcelain must be empty after run"
    );
    assert_eq!(std::fs::read_to_string(repo.join(".gitignore")).unwrap(), orig_gitignore);

    // 2. Merged run (--merge with passing verify) -> run_merged
    let r_merge = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "merge task", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", VERIFY_PASS, "--merge", "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(r_merge.status.success(), "merged run failed: {}", String::from_utf8_lossy(&r_merge.stderr));
    let v_merge: serde_json::Value = serde_json::from_slice(&r_merge.stdout).unwrap();
    assert_eq!(v_merge["status"], "merged");
    let id_merge = v_merge["run_id"].as_str().unwrap();
    let ev_merge: serde_json::Value = serde_json::from_slice(
        &run_wb_isolated(&home, &bin_dir, &["events", "--run", id_merge, "--json"]).stdout,
    ).unwrap();
    assert_eq!(ev_merge.as_array().unwrap().last().unwrap()["kind"], "run_merged");

    // Across two runs, .workbench-cli/ is written exactly once in .git/info/exclude
    let exclude_txt = std::fs::read_to_string(repo.join(".git").join("info").join("exclude")).unwrap();
    assert_eq!(
        exclude_txt.lines().filter(|l| l.trim() == ".workbench-cli/").count(),
        1,
        "expected .workbench-cli/ once in .git/info/exclude:\n{exclude_txt}"
    );
    assert_eq!(std::fs::read_to_string(repo.join(".gitignore")).unwrap(), orig_gitignore);

    // 3. Failed check (--verify-cmd false) -> run_failed
    let r_fail = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "fail check", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", VERIFY_FAIL, "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert_eq!(r_fail.status.code(), Some(1), "verify-fail run should exit 1 while returning JSON summary");
    let v_fail: serde_json::Value = serde_json::from_slice(&r_fail.stdout).unwrap();
    assert_eq!(v_fail["status"], "failed");
    let id_fail = v_fail["run_id"].as_str().unwrap();
    let ev_fail: serde_json::Value = serde_json::from_slice(
        &run_wb_isolated(&home, &bin_dir, &["events", "--run", id_fail, "--json"]).stdout,
    ).unwrap();
    assert_eq!(ev_fail.as_array().unwrap().last().unwrap()["kind"], "run_failed");

    // 4. Blocked check (missing verification binary -> rc 127) -> run_blocked
    let r_blk = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "blocked check", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", "nonexistent_verify_tool_xyz", "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert_eq!(r_blk.status.code(), Some(1), "verify-blocked run should exit 1 while returning JSON summary");
    let v_blk: serde_json::Value = serde_json::from_slice(&r_blk.stdout).unwrap();
    assert_eq!(v_blk["status"], "blocked");
    let id_blk = v_blk["run_id"].as_str().unwrap();
    let ev_blk: serde_json::Value = serde_json::from_slice(
        &run_wb_isolated(&home, &bin_dir, &["events", "--run", id_blk, "--json"]).stdout,
    ).unwrap();
    assert_eq!(ev_blk.as_array().unwrap().last().unwrap()["kind"], "run_blocked");

    // 5. Guard block (stand-in writes a secret) -> run_blocked
    stub_claude(&bin_dir, true);
    let r_guard = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "guard block", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", VERIFY_PASS, "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(!r_guard.status.success(), "guardrail-blocked run must exit non-zero");
    let list_v: serde_json::Value = serde_json::from_slice(
        &run_wb_isolated(&home, &bin_dir, &["list", "--json"]).stdout,
    ).unwrap();
    let guard_inst = list_v["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["task"] == "guard block")
        .expect("guard block instance in list");
    assert_eq!(guard_inst["status"], "blocked");
    let id_guard = guard_inst["instance_id"].as_str().unwrap();
    let ev_guard: serde_json::Value = serde_json::from_slice(
        &run_wb_isolated(&home, &bin_dir, &["events", "--run", id_guard, "--json"]).stdout,
    ).unwrap();
    assert_eq!(ev_guard.as_array().unwrap().last().unwrap()["kind"], "run_blocked");

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn agent_committed_work_guardrails_empty_run_and_commit_failures() {
    use std::os::unix::fs::PermissionsExt;

    let (root, repo) = init_temp_git_repo("agent-commit-cases");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let bin_dir = make_isolated_bin_dir(&root);

    let write_agent_stub = |body: &str| {
        write_stub_cli(
            &bin_dir,
            "claude",
            &format!(
                r#"
if [ "$1" = "--version" ]; then echo "2.1.0 (Claude Code)"; exit 0; fi
{body}
echo '{{"result":"done","usage":{{"input_tokens":10,"output_tokens":5}},"total_cost_usd":0.01}}'
"#
            ),
            "",
        );
    };

    let distil_line = |run_id: &str| -> String {
        let out = run_wb_isolated(&home, &bin_dir, &["events", "--run", run_id, "--json"]);
        let evs: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        evs.as_array()
            .unwrap()
            .last()
            .unwrap()["reason"]
            .as_str()
            .unwrap()
            .to_string()
    };

    let git_head_in = |dir: &std::path::Path| -> String {
        let out = Command::new("git")
            .args(["-C", &dir.to_string_lossy(), "rev-parse", "HEAD"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };

    // 1a. Stand-in agent commits 1 commit itself (no --merge).
    write_agent_stub(
        r#"
echo "c1" > one.txt
git add one.txt
git -c user.name=Agent -c user.email=agent@example.com commit -q -m "agent commit 1"
"#,
    );
    let r1 = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "agent one commit", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", "true", "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(r1.status.success(), "1-commit run failed: {}", String::from_utf8_lossy(&r1.stderr));
    let v1: serde_json::Value = serde_json::from_slice(&r1.stdout).unwrap();
    assert_eq!(v1["status"], "completed");
    let branch1 = v1["branch"].as_str().unwrap();
    let head1 = {
        let out = Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "rev-parse", branch1])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert_eq!(v1["commit_sha"].as_str().unwrap(), head1);
    let line1 = distil_line(v1["run_id"].as_str().unwrap());
    assert!(line1.contains("Agent committed the work itself (1 commit)"), "line1={line1}");

    // 1b. Stand-in agent commits 2 commits itself (no --merge).
    write_agent_stub(
        r#"
echo "a" > two_a.txt
git add two_a.txt
git -c user.name=Agent -c user.email=agent@example.com commit -q -m "agent commit a"
echo "b" > two_b.txt
git add two_b.txt
git -c user.name=Agent -c user.email=agent@example.com commit -q -m "agent commit b"
"#,
    );
    let r2 = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "agent two commits", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", "true", "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(r2.status.success(), "2-commit run failed: {}", String::from_utf8_lossy(&r2.stderr));
    let v2: serde_json::Value = serde_json::from_slice(&r2.stdout).unwrap();
    assert_eq!(v2["status"], "completed");
    let branch2 = v2["branch"].as_str().unwrap();
    let head2 = {
        let out = Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "rev-parse", branch2])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    };
    assert_eq!(v2["commit_sha"].as_str().unwrap(), head2);
    let line2 = distil_line(v2["run_id"].as_str().unwrap());
    assert!(line2.contains("Agent committed the work itself (2 commits)"), "line2={line2}");

    // 1c. Stand-in agent commits 2 commits with --merge -> merged into base branch.
    let base_before_merge = git_head_in(&repo);
    let r3 = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "agent two commits merge", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", "true", "--merge", "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(r3.status.success(), "2-commit merge run failed: {}", String::from_utf8_lossy(&r3.stderr));
    let v3: serde_json::Value = serde_json::from_slice(&r3.stdout).unwrap();
    assert_eq!(v3["status"], "merged");
    assert_ne!(git_head_in(&repo), base_before_merge);
    assert!(repo.join("two_a.txt").exists() && repo.join("two_b.txt").exists());
    let line3 = distil_line(v3["run_id"].as_str().unwrap());
    assert!(line3.contains("Agent committed the work itself (2 commits)"), "line3={line3}");

    // 1d. Stand-in agent commits a file containing a made-up token -> guard still blocks and nothing merged.
    let base_before_sec = git_head_in(&repo);
    write_agent_stub(
        r#"
printf 'tok=%s%s\n' 'ghp_' 'ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789' > secret_committed.txt
git add secret_committed.txt
git -c user.name=Agent -c user.email=agent@example.com commit -q -m "commit secret"
"#,
    );
    let r_sec = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "agent committed secret", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", "true", "--merge", "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(!r_sec.status.success(), "agent-committed secret must be blocked");
    assert_eq!(git_head_in(&repo), base_before_sec, "blocked secret must not merge");
    let list_sec: serde_json::Value = serde_json::from_slice(
        &run_wb_isolated(&home, &bin_dir, &["list", "--json"]).stdout,
    ).unwrap();
    let sec_inst = list_sec["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["task"] == "agent committed secret")
        .unwrap();
    assert_eq!(sec_inst["status"], "blocked");

    // 1e. Clean tree and nothing new -> completed with empty commit_sha (no changes).
    write_agent_stub(":");
    let r_empty = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "agent no changes", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", "true", "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(r_empty.status.success(), "empty run failed: {}", String::from_utf8_lossy(&r_empty.stderr));
    let v_empty: serde_json::Value = serde_json::from_slice(&r_empty.stdout).unwrap();
    assert_eq!(v_empty["status"], "completed");
    assert_eq!(v_empty["delivery_state"], "verified");
    assert_eq!(v_empty["commit_sha"], "");
    let line_empty = distil_line(v_empty["run_id"].as_str().unwrap());
    assert!(line_empty.contains("no uncommitted file diff"), "line_empty={line_empty}");

    // 2a. Locked index (.git/index.lock exists) -> failed, one plain sentence, empty commit, worktree & branch kept, not merged.
    let base_before_lock = git_head_in(&repo);
    write_agent_stub(
        r#"
echo "dirty" > locked_change.txt
GITDIR=$(git rev-parse --git-dir)
echo "locked" > "$GITDIR/index.lock"
"#,
    );
    let r_lock = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "locked index case", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", "true", "--merge", "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert_eq!(r_lock.status.code(), Some(1));
    let v_lock: serde_json::Value = serde_json::from_slice(&r_lock.stdout).unwrap();
    assert_eq!(v_lock["status"], "failed");
    assert_eq!(v_lock["commit_sha"], "");
    assert_eq!(git_head_in(&repo), base_before_lock);
    let lock_id = v_lock["run_id"].as_str().unwrap();
    let lock_branch = v_lock["branch"].as_str().unwrap();
    assert!(repo.join(".workbench-cli").join("worktrees").join(lock_id).exists(), "worktree must be preserved on locked index");
    let lock_branch_exists = Command::new("git")
        .args(["-C", &repo.to_string_lossy(), "rev-parse", "--verify", lock_branch])
        .output()
        .unwrap()
        .status
        .success();
    assert!(lock_branch_exists, "branch must be preserved on locked index");
    let line_lock = distil_line(lock_id);
    assert!(!line_lock.contains('\n'), "closing line must be single line: {line_lock}");
    assert!(line_lock.contains("index.lock"), "closing line should explain locked index: {line_lock}");

    // 2b. Refusing pre-commit hook -> failed, one plain sentence, empty commit, worktree & branch kept, not merged.
    let hook_path = repo.join(".git").join("hooks").join("pre-commit");
    std::fs::write(&hook_path, "#!/bin/sh\necho \"pre-commit hook refused: formatting check failed\" >&2\nexit 1\n").unwrap();
    let mut perms = std::fs::metadata(&hook_path).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&hook_path, perms).unwrap();

    let base_before_hook = git_head_in(&repo);
    write_agent_stub(r#"echo "hooked" > hook_change.txt"#);
    let r_hook = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "refusing hook case", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli",
            "--verify-cmd", "true", "--merge", "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert_eq!(r_hook.status.code(), Some(1));
    let v_hook: serde_json::Value = serde_json::from_slice(&r_hook.stdout).unwrap();
    assert_eq!(v_hook["status"], "failed");
    assert_eq!(v_hook["commit_sha"], "");
    assert_eq!(git_head_in(&repo), base_before_hook);
    let hook_id = v_hook["run_id"].as_str().unwrap();
    let hook_branch = v_hook["branch"].as_str().unwrap();
    assert!(repo.join(".workbench-cli").join("worktrees").join(hook_id).exists(), "worktree must be preserved on hook refusal");
    let hook_branch_exists = Command::new("git")
        .args(["-C", &repo.to_string_lossy(), "rev-parse", "--verify", hook_branch])
        .output()
        .unwrap()
        .status
        .success();
    assert!(hook_branch_exists, "branch must be preserved on hook refusal");
    let line_hook = distil_line(hook_id);
    assert!(!line_hook.contains('\n'), "closing line must be single line: {line_hook}");
    assert!(
        line_hook.contains("pre-commit hook refused: formatting check failed"),
        "closing line should explain hook failure: {line_hook}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn three_stage_run_cost_equals_sum_in_list_status_and_distil_event() {
    let (root, repo) = init_temp_git_repo("three-stage-cost");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let bin_dir = make_isolated_bin_dir(&root);
    let counter_file = root.join("omp_stage_counter.txt");
    let gate_flag = root.join("gate_pass_second_time.txt");

    // Stand-in omp emits multi-turn NDJSON with distinct costs per stage:
    //   Stage 1 (SPEC):      0.50 + 0.25 = 0.75
    //   Stage 2 (BUILD 1/2): 1.10 + 0.40 = 1.50
    //   Stage 3 (BUILD 2/2): 0.08 + 0.06 = 0.14
    //   Expected total:      0.75 + 1.50 + 0.14 = 2.39
    write_stub_cli(
        &bin_dir,
        "omp",
        &format!(
            r#"
if [ "$1" = "--version" ]; then echo "omp/19.4.0"; exit 0; fi
if [ "$1" = "--help" ]; then echo "Usage: omp [options]"; echo "  --preset <name>"; echo "  --no-tools"; echo "  --tools <names>"; echo "  --approval-mode <mode>"; exit 0; fi
COUNT=0
if [ -f "{counter}" ]; then read -r COUNT < "{counter}"; fi
COUNT=$((COUNT + 1))
echo "$COUNT" > "{counter}"
if [ "$COUNT" -eq 1 ]; then
  echo '{{"type":"message_end","message":{{"role":"assistant","content":[],"usage":{{"input":100,"output":20,"cost":{{"total":0.50}}}}}}}}'
  echo '{{"type":"turn_end","message":{{"role":"assistant","content":[],"usage":{{"input":100,"output":20,"cost":{{"total":0.50}}}}}}}}'
  echo '{{"type":"message_end","message":{{"role":"assistant","content":[{{"type":"text","text":"plan ready"}}],"usage":{{"input":80,"output":15,"cost":{{"total":0.25}}}}}}}}'
  echo '{{"type":"turn_end","message":{{"role":"assistant","content":[{{"type":"text","text":"plan ready"}}],"usage":{{"input":80,"output":15,"cost":{{"total":0.25}}}}}}}}'
elif [ "$COUNT" -eq 2 ]; then
  echo "attempt 1" > work.txt
  echo '{{"type":"message_end","message":{{"role":"assistant","content":[],"usage":{{"input":200,"output":40,"cost":{{"total":1.10}}}}}}}}'
  echo '{{"type":"turn_end","message":{{"role":"assistant","content":[],"usage":{{"input":200,"output":40,"cost":{{"total":1.10}}}}}}}}'
  echo '{{"type":"message_end","message":{{"role":"assistant","content":[{{"type":"text","text":"build 1"}}],"usage":{{"input":150,"output":30,"cost":{{"total":0.40}}}}}}}}'
  echo '{{"type":"turn_end","message":{{"role":"assistant","content":[{{"type":"text","text":"build 1"}}],"usage":{{"input":150,"output":30,"cost":{{"total":0.40}}}}}}}}'
else
  echo "attempt 2" > work.txt
  echo '{{"type":"message_end","message":{{"role":"assistant","content":[],"usage":{{"input":50,"output":10,"cost":{{"total":0.08}}}}}}}}'
  echo '{{"type":"turn_end","message":{{"role":"assistant","content":[],"usage":{{"input":50,"output":10,"cost":{{"total":0.08}}}}}}}}'
  echo '{{"type":"message_end","message":{{"role":"assistant","content":[{{"type":"text","text":"build 2"}}],"usage":{{"input":40,"output":10,"cost":{{"total":0.06}}}}}}}}'
  echo '{{"type":"turn_end","message":{{"role":"assistant","content":[{{"type":"text","text":"build 2"}}],"usage":{{"input":40,"output":10,"cost":{{"total":0.06}}}}}}}}'
fi
"#,
            counter = counter_file.to_string_lossy()
        ),
        "",
    );

    // Verify command fails on first attempt, passes on second attempt -> triggers 3 stages total.
    let verify_cmd = format!(
        "if [ -f '{f}' ]; then exit 0; else : > '{f}'; exit 1; fi",
        f = gate_flag.to_string_lossy()
    );
    let run_out = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "three stage cost test", "--repo", &repo.to_string_lossy(),
            "--workflow", "sdlc", "--mode", "dark", "--max-loops", "2",
            "-p", "omp-claude", "--verify-cmd", &verify_cmd,
            "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(
        run_out.status.success(),
        "3-stage run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    let run_v: serde_json::Value = serde_json::from_slice(&run_out.stdout).unwrap();
    assert_eq!(run_v["status"], "completed");
    let run_id = run_v["run_id"].as_str().unwrap();
    let expected_total = 2.39_f64;
    assert!((run_v["cost_usd"].as_f64().unwrap() - expected_total).abs() < 1e-6);

    // wb list --json
    let list_out = run_wb_isolated(&home, &bin_dir, &["list", "--json"]);
    assert!(list_out.status.success());
    let list_v: serde_json::Value = serde_json::from_slice(&list_out.stdout).unwrap();
    let inst = list_v["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["instance_id"] == run_id)
        .expect("run in wb list --json");
    assert!(
        (inst["cost_usd"].as_f64().unwrap() - expected_total).abs() < 1e-6,
        "wb list --json cost_usd={} expected={expected_total}",
        inst["cost_usd"]
    );

    // wb status <id> --json
    let status_out = run_wb_isolated(&home, &bin_dir, &["status", run_id, "--json"]);
    assert!(status_out.status.success());
    let status_v: serde_json::Value = serde_json::from_slice(&status_out.stdout).unwrap();
    assert!(
        (status_v["instance"]["cost_usd"].as_f64().unwrap() - expected_total).abs() < 1e-6,
        "wb status --json cost_usd={} expected={expected_total}",
        status_v["instance"]["cost_usd"]
    );

    // Closing [DISTIL] event names both its own stage figure ($0.1400) and the total ($2.3900).
    let ev_out = run_wb_isolated(&home, &bin_dir, &["events", "--run", run_id, "--json"]);
    let evs: serde_json::Value = serde_json::from_slice(&ev_out.stdout).unwrap();
    let distil_reason = evs.as_array().unwrap().last().unwrap()["reason"].as_str().unwrap();
    assert!(
        distil_reason.contains("stage=$0.1400") && distil_reason.contains("total=$2.3900"),
        "DISTIL event must name both stage and total cost, got: {distil_reason}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn retry_pass_all_fail_blocked_and_live_pass_progress() {
    let (root, repo) = init_temp_git_repo("retry-watch-flow");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let bin_dir = make_isolated_bin_dir(&root);
    let wb_bin = env!("CARGO_BIN_EXE_wb");

    // 1. First pass fails, second passes (`--max-loops 3`):
    // On pass 2, the stand-in agent captures `wb list` and `wb status <id>` while the run is running
    // to verify live progress shows "check 2 of 3, the first failed".
    let gate_flag = root.join("gate_pass_second.txt");
    let list_capture = root.join("live_list.txt");
    let status_capture = root.join("live_status.txt");

    write_stub_cli(
        &bin_dir,
        "claude",
        &format!(
            r#"
if [ "$1" = "--version" ]; then echo "claude 1.0.0"; exit 0; fi
if [ "$1" = "--help" ]; then echo "Usage: claude"; exit 0; fi
if [ -f "{flag}" ]; then
  HOME="{home}" USERPROFILE="{home}" EVA_HOME="{home}" "{wb}" list > "{list_out}" 2>&1 || true
  HOME="{home}" USERPROFILE="{home}" EVA_HOME="{home}" "{wb}" status 1 > "{status_out}" 2>&1 || true
  echo "pass 2" > repair.txt
  echo "repaired on pass 2"
else
  echo "pass 1" > repair.txt
  echo "attempt 1"
fi
"#,
            flag = gate_flag.to_string_lossy(),
            home = home.to_string_lossy(),
            wb = wb_bin,
            list_out = list_capture.to_string_lossy(),
            status_out = status_capture.to_string_lossy(),
        ),
        "",
    );

    let retry_verify = format!(
        "if [ -f '{f}' ]; then exit 0; else : > '{f}'; echo 'first pass check failed' >&2; exit 1; fi",
        f = gate_flag.to_string_lossy()
    );
    let r_repair = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "repairable task", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli", "--max-loops", "3",
            "--verify-cmd", &retry_verify, "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert!(
        r_repair.status.success(),
        "repair run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&r_repair.stdout),
        String::from_utf8_lossy(&r_repair.stderr)
    );
    let v_repair: serde_json::Value = serde_json::from_slice(&r_repair.stdout).unwrap();
    assert_eq!(v_repair["status"], "completed");
    let repair_id = v_repair["run_id"].as_str().unwrap();

    // Live `wb list` and `wb status <id>` during pass 2 showed "check 2 of 3, the first failed".
    let live_list = std::fs::read_to_string(&list_capture).unwrap_or_default();
    let live_status = std::fs::read_to_string(&status_capture).unwrap_or_default();
    assert!(
        live_list.contains("check 2 of 3, the first failed"),
        "wb list did not show check pass progress:\n{live_list}"
    );
    assert!(
        live_status.contains("check 2 of 3, the first failed"),
        "wb status did not show check pass progress:\n{live_status}"
    );

    let ev_repair_out = run_wb_isolated(&home, &bin_dir, &["events", "--run", repair_id, "--json"]);
    let ev_repair: Vec<serde_json::Value> = serde_json::from_slice(&ev_repair_out.stdout).unwrap();
    let repair_kinds: Vec<&str> = ev_repair.iter().filter_map(|e| e["kind"].as_str()).collect();
    assert_eq!(repair_kinds.iter().filter(|&&k| k == "gate_retry").count(), 1, "kinds: {repair_kinds:?}");
    assert!(repair_kinds.contains(&"info"), "expected info for [LOOP] handoff: {repair_kinds:?}");
    assert_eq!(repair_kinds.iter().filter(|&&k| k == "gate_passed").count(), 1, "kinds: {repair_kinds:?}");
    assert_eq!(repair_kinds.iter().filter(|&&k| k == "run_completed").count(), 1, "kinds: {repair_kinds:?}");
    assert_eq!(repair_kinds.iter().filter(|&&k| k == "gate_failed").count(), 0, "kinds: {repair_kinds:?}");
    assert_eq!(repair_kinds.iter().filter(|&&k| k == "run_failed").count(), 0, "kinds: {repair_kinds:?}");

    let w1 = run_wb_isolated(&home, &bin_dir, &["watch-events", "--watcher-id", "test-w", "--once", "--json"]);
    assert!(w1.status.success());
    let w1_v: serde_json::Value = serde_json::from_slice(&w1.stdout).unwrap();
    assert!(
        w1_v["digest"].as_array().unwrap().is_empty(),
        "repaired run must emit no watcher failure item: {w1_v}"
    );

    // 2. Run that fails all passes (`--max-loops 2`): 1 gate_retry, 1 gate_failed, 1 run_failed, 1 watcher item.
    write_stub_cli(
        &bin_dir,
        "claude",
        "if [ \"$1\" = \"--version\" ]; then echo 'claude 1.0.0'; exit 0; fi\nif [ \"$1\" = \"--help\" ]; then echo 'Usage: claude'; exit 0; fi\necho 'still broken' > broken.txt\necho 'attempted fix'\n",
        "",
    );
    let r_fail = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "always failing task", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli", "--max-loops", "2",
            "--verify-cmd", "echo 'assertion failed: expected 42' >&2; exit 1",
            "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert_eq!(r_fail.status.code(), Some(1));
    let v_fail: serde_json::Value = serde_json::from_slice(&r_fail.stdout).unwrap();
    assert_eq!(v_fail["status"], "failed");
    let fail_id = v_fail["run_id"].as_str().unwrap();

    let ev_fail_out = run_wb_isolated(&home, &bin_dir, &["events", "--run", fail_id, "--json"]);
    let ev_fail: Vec<serde_json::Value> = serde_json::from_slice(&ev_fail_out.stdout).unwrap();
    let fail_kinds: Vec<&str> = ev_fail.iter().filter_map(|e| e["kind"].as_str()).collect();
    assert_eq!(fail_kinds.iter().filter(|&&k| k == "gate_retry").count(), 1, "kinds: {fail_kinds:?}");
    assert_eq!(fail_kinds.iter().filter(|&&k| k == "gate_failed").count(), 1, "kinds: {fail_kinds:?}");
    assert_eq!(fail_kinds.iter().filter(|&&k| k == "run_failed").count(), 1, "kinds: {fail_kinds:?}");

    let w2 = run_wb_isolated(&home, &bin_dir, &["watch-events", "--watcher-id", "test-w", "--once", "--json"]);
    assert!(w2.status.success());
    let w2_v: serde_json::Value = serde_json::from_slice(&w2.stdout).unwrap();
    let w2_digest = w2_v["digest"].as_array().unwrap();
    assert_eq!(w2_digest.len(), 1, "expected exactly 1 watcher item for failed run: {w2_v}");
    assert_eq!(w2_digest[0]["run_id"], fail_id);
    assert_eq!(w2_digest[0]["category"], "terminal_failure");
    let fail_reason = w2_digest[0]["reason"].as_str().unwrap();
    assert!(!fail_reason.contains('\n'), "reason must be one line: {fail_reason}");
    assert!(fail_reason.contains("assertion failed: expected 42"), "got: {fail_reason}");

    // 3. Blocked run (missing check tool): stays `blocked` in watcher.
    let r_blk = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run", "blocked check task", "--repo", &repo.to_string_lossy(),
            "--workflow", "direct", "-p", "claude-cli", "--max-loops", "2",
            "--verify-cmd", "nonexistent_check_tool_xyz",
            "--min-free-ram-gb", "0.05", "--json",
        ],
    );
    assert_eq!(r_blk.status.code(), Some(1));
    let v_blk: serde_json::Value = serde_json::from_slice(&r_blk.stdout).unwrap();
    assert_eq!(v_blk["status"], "blocked");
    let blk_id = v_blk["run_id"].as_str().unwrap();

    let w3 = run_wb_isolated(&home, &bin_dir, &["watch-events", "--watcher-id", "test-w", "--once", "--json"]);
    assert!(w3.status.success());
    let w3_v: serde_json::Value = serde_json::from_slice(&w3.stdout).unwrap();
    let w3_digest = w3_v["digest"].as_array().unwrap();
    assert!(
        w3_digest.iter().any(|d| d["run_id"] == blk_id && d["category"] == "blocked"),
        "expected blocked item for {blk_id}: {w3_v}"
    );
    assert!(
        !w3_digest.iter().any(|d| d["run_id"] == blk_id && d["category"] == "terminal_failure"),
        "blocked run must not emit terminal_failure: {w3_v}"
    );

    // 4. `wb watch-events --help` documents every digest class and `gate_retry`.
    let help_out = run_wb_isolated(&home, &bin_dir, &["watch-events", "--help"]);
    assert!(help_out.status.success());
    let help_txt = String::from_utf8_lossy(&help_out.stdout);
    for term in ["pending_approval", "terminal_failure", "blocked", "stall_detected", "gate_retry"] {
        assert!(help_txt.contains(term), "help text missing `{term}`:\n{help_txt}");
    }

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    assert!(!manifest_dir.join("broken.txt").exists(), "stray broken.txt created in CARGO_MANIFEST_DIR");
    assert!(!manifest_dir.join("repair.txt").exists(), "stray repair.txt created in CARGO_MANIFEST_DIR");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[cfg(unix)]
fn cumulative_cost_accumulates_across_spec_build_verify_deliver() {
    let (root, repo) = init_temp_git_repo("cost-accum");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let bin_dir = make_isolated_bin_dir(&root);

    let counter_file = root.join("stage_counter.txt");
    let gate_flag = root.join("gate_pass.flag");
    write_stub_cli(
        &bin_dir,
        "claude",
        &format!(
            r#"
if [ "$1" = "--version" ]; then echo "claude 1.0.0"; exit 0; fi
if [ "$1" = "--help" ]; then echo "Usage: claude"; exit 0; fi
n=0
if [ -f "{counter}" ]; then read n < "{counter}"; fi
n=$((n + 1))
echo "$n" > "{counter}"
if [ "$n" = "1" ]; then
  echo '{{"type":"result","result":"1. Plan step","total_cost_usd":0.75,"usage":{{"input_tokens":100,"output_tokens":50}}}}'
elif [ "$n" = "2" ]; then
  echo "pass1" > work.txt
  echo '{{"type":"result","result":"build pass 1","total_cost_usd":4.50,"usage":{{"input_tokens":500,"output_tokens":200}}}}'
else
  echo "pass2" > work.txt
  echo '{{"type":"result","result":"repair pass 2","total_cost_usd":0.15,"usage":{{"input_tokens":80,"output_tokens":40}}}}'
fi
"#,
            counter = counter_file.to_string_lossy(),
        ),
        "",
    );

    let verify_cmd = format!(
        "if [ -f '{f}' ]; then exit 0; else : > '{f}'; echo 'verify fail pass 1' >&2; exit 1; fi",
        f = gate_flag.to_string_lossy()
    );
    let run_out = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run",
            "multi-stage cost task",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "-p",
            "claude-cli",
            "--max-loops",
            "2",
            "--verify-cmd",
            &verify_cmd,
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
    );
    assert!(
        run_out.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    let summary: serde_json::Value = serde_json::from_slice(&run_out.stdout).unwrap();
    assert_eq!(summary["status"], "completed");
    let run_id = summary["run_id"].as_str().unwrap();
    let sum_cost = summary["cost_usd"].as_f64().unwrap();
    assert!((sum_cost - 5.40).abs() < 1e-4, "expected cumulative 5.40, got {sum_cost}");

    let list_out = run_wb_isolated(&home, &bin_dir, &["list", "--json"]);
    assert!(list_out.status.success());
    let list_v: serde_json::Value = serde_json::from_slice(&list_out.stdout).unwrap();
    let list_row = list_v["instances"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["instance_id"] == run_id)
        .expect("run in list");
    let list_cost = list_row["cost_usd"].as_f64().unwrap();
    assert!((list_cost - 5.40).abs() < 1e-4, "wb list must show 5.40, got {list_cost}");

    let status_out = run_wb_isolated(&home, &bin_dir, &["status", run_id, "--json"]);
    assert!(status_out.status.success());
    let status_v: serde_json::Value = serde_json::from_slice(&status_out.stdout).unwrap();
    let status_cost = status_v["instance"]["cost_usd"].as_f64().unwrap();
    assert!((status_cost - 5.40).abs() < 1e-4, "wb status must show 5.40, got {status_cost}");

    let logs_out = run_wb_isolated(&home, &bin_dir, &["logs", run_id]);
    assert!(logs_out.status.success());
    let logs_txt = String::from_utf8_lossy(&logs_out.stdout);
    assert!(logs_txt.contains("$5.40"), "wb logs must display cumulative $5.40:\n{logs_txt}");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[cfg(unix)]
fn resume_reply_works_on_stopped_and_completed_runs() {
    let (root, repo) = init_temp_git_repo("resume-reply");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let bin_dir = make_isolated_bin_dir(&root);

    write_stub_cli(
        &bin_dir,
        "claude",
        r#"
if [ "$1" = "--version" ]; then echo "claude 1.0.0"; exit 0; fi
if [ "$1" = "--help" ]; then echo "Usage: claude"; exit 0; fi
echo "updated" >> output.txt
echo '{"type":"result","result":"follow-up applied","total_cost_usd":0.25,"usage":{"input_tokens":50,"output_tokens":20}}'
"#,
        "",
    );

    // 1. Completed run resumed via `wb resume <id> --reply "..."` (without --approve)
    let r_done = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run",
            "initial completed task",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "direct",
            "-p",
            "claude-cli",
            "--verify-cmd",
            "exit 0",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
    );
    assert!(r_done.status.success());
    let v_done: serde_json::Value = serde_json::from_slice(&r_done.stdout).unwrap();
    assert_eq!(v_done["status"], "completed");
    let done_id = v_done["run_id"].as_str().unwrap();

    let r_followup = run_wb_isolated(
        &home,
        &bin_dir,
        &["resume", done_id, "--reply", "add follow-up polish", "--json"],
    );
    assert!(
        r_followup.status.success(),
        "resume --reply on completed failed: stdout={} stderr={}",
        String::from_utf8_lossy(&r_followup.stdout),
        String::from_utf8_lossy(&r_followup.stderr)
    );
    let v_followup: serde_json::Value = serde_json::from_slice(&r_followup.stdout).unwrap();
    assert_eq!(v_followup["status"], "completed");

    // 2. Stopped run resumed via `wb resume <id> --reply "..."` (without --approve)
    let r_wait = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run",
            "stopped run task",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "explain-loop",
            "-p",
            "claude-cli",
            "--verify-cmd",
            "exit 0",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
    );
    assert!(r_wait.status.success());
    let v_wait: serde_json::Value = serde_json::from_slice(&r_wait.stdout).unwrap();
    assert_eq!(v_wait["status"], "awaiting_approval");
    let stopped_id = v_wait["run_id"].as_str().unwrap();

    let stop_out = run_wb_isolated(&home, &bin_dir, &["stop", stopped_id]);
    assert!(stop_out.status.success());

    let r_stopped_resume = run_wb_isolated(
        &home,
        &bin_dir,
        &["resume", stopped_id, "--reply", "proceed with adjustment", "--json"],
    );
    assert!(
        r_stopped_resume.status.success(),
        "resume --reply on stopped failed: stdout={} stderr={}",
        String::from_utf8_lossy(&r_stopped_resume.stdout),
        String::from_utf8_lossy(&r_stopped_resume.stderr)
    );
    let v_stopped_resume: serde_json::Value = serde_json::from_slice(&r_stopped_resume.stdout).unwrap();
    assert_eq!(v_stopped_resume["status"], "completed");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[cfg(unix)]
fn lessons_ledger_records_redacts_injects_and_clears() {
    let (root, repo) = init_temp_git_repo("lessons-e2e");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let bin_dir = make_isolated_bin_dir(&root);

    let gate_flag = root.join("lesson_gate.flag");
    let prompt_log = root.join("captured_prompt.txt");
    let fake_secret = format!("{}{}", "sk-or-v1-", "z".repeat(24));

    write_stub_cli(
        &bin_dir,
        "claude",
        &format!(
            r#"
if [ "$1" = "--version" ]; then echo "claude 1.0.0"; exit 0; fi
if [ "$1" = "--help" ]; then echo "Usage: claude"; exit 0; fi
printf '%s\n' "$@" > "{prompt_log}"
echo "change" >> lesson_work.txt
echo "Repaired missing mock key {secret}"
"#,
            prompt_log = prompt_log.to_string_lossy(),
            secret = fake_secret,
        ),
        "",
    );

    // 1. Trigger a repair pass where verification fails once (with a secret in stderr) and then passes.
    let verify_cmd = format!(
        "if [ -f '{f}' ]; then exit 0; else : > '{f}'; echo 'failed with token {sec}' >&2; exit 1; fi",
        f = gate_flag.to_string_lossy(),
        sec = fake_secret,
    );
    let r_rep = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run",
            "repair lesson test",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "direct",
            "-p",
            "claude-cli",
            "--max-loops",
            "2",
            "--verify-cmd",
            &verify_cmd,
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
    );
    assert!(r_rep.status.success());
    let v_rep: serde_json::Value = serde_json::from_slice(&r_rep.stdout).unwrap();
    assert_eq!(v_rep["status"], "completed");

    // 2. Verify `wb lessons list --repo <repo> --json` contains redacted repair lesson.
    let list_out = run_wb_isolated(
        &home,
        &bin_dir,
        &["lessons", "list", "--repo", &repo.to_string_lossy(), "--json"],
    );
    assert!(list_out.status.success());
    let lessons: Vec<serde_json::Value> = serde_json::from_slice(&list_out.stdout).unwrap();
    assert_eq!(lessons.len(), 1, "expected 1 recorded lesson: {lessons:?}");
    assert_eq!(lessons[0]["category"], "repair");
    let lesson_str = lessons[0]["lesson"].as_str().unwrap();
    assert!(!lesson_str.contains("sk-or-v1-"), "secret leaked into lesson: {lesson_str}");
    assert!(lesson_str.contains("[REDACTED]"), "expected redaction marker: {lesson_str}");

    // 3. New run on same repo injects lesson into prompt by default.
    let r_with = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run",
            "second task with lessons",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "direct",
            "-p",
            "claude-cli",
            "--verify-cmd",
            "exit 0",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
    );
    assert!(r_with.status.success());
    let captured_with = std::fs::read_to_string(&prompt_log).unwrap();
    assert!(
        captured_with.contains("REPO LESSONS"),
        "expected injected REPO LESSONS in prompt:\n{captured_with}"
    );

    // 4. `--no-lessons` suppresses lesson injection.
    let r_without = run_wb_isolated(
        &home,
        &bin_dir,
        &[
            "run",
            "third task without lessons",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "direct",
            "-p",
            "claude-cli",
            "--no-lessons",
            "--verify-cmd",
            "exit 0",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
    );
    assert!(r_without.status.success());
    let captured_without = std::fs::read_to_string(&prompt_log).unwrap();
    assert!(
        !captured_without.contains("REPO LESSONS"),
        "--no-lessons must suppress REPO LESSONS:\n{captured_without}"
    );

    // 5. `wb lessons clear --repo <repo>` clears recorded lessons.
    let clear_out = run_wb_isolated(
        &home,
        &bin_dir,
        &["lessons", "clear", "--repo", &repo.to_string_lossy()],
    );
    assert!(clear_out.status.success());

    let list_after = run_wb_isolated(
        &home,
        &bin_dir,
        &["lessons", "list", "--repo", &repo.to_string_lossy(), "--json"],
    );
    assert!(list_after.status.success());
    let lessons_after: Vec<serde_json::Value> = serde_json::from_slice(&list_after.stdout).unwrap();
    assert!(lessons_after.is_empty(), "expected empty lessons after clear: {lessons_after:?}");

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    assert!(!manifest_dir.join("broken.txt").exists(), "stray broken.txt created in CARGO_MANIFEST_DIR");
    assert!(!manifest_dir.join("repair.txt").exists(), "stray repair.txt created in CARGO_MANIFEST_DIR");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn run_cost_labels_keep_unpriced_and_small_amounts_distinct_without_changing_json() {
    let home = temp_profile("usage");
    let run = |args: &[&str]| {
        let out = run_wb_isolated(&home, &home, args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    run(&["list", "--json"]);
    let db = rusqlite::Connection::open(home.join(".workbench-cli/instances.db")).unwrap();
    let cases = [
        ("demo-unpriced", 0.0, "unavailable"),
        ("demo-small", 0.000001, "under $0.0001"),
        ("demo-first", 0.0001, "$0.0001"),
        ("demo-priced", 0.0003, "$0.0003"),
        ("demo-normal", 0.35, "$0.3500"),
    ];
    for (id, usd, _) in cases {
        db.execute(
            "INSERT INTO instances (instance_id, pid, repo, task, harness, profile_id, status,
             started_at, updated_at, cost_usd) VALUES (?1, 0, 'demo', 'Review', 'replay', 'demo',
             'awaiting_approval', 1, 1, ?2)",
            rusqlite::params![id, usd],
        )
        .unwrap();
    }
    db.execute("UPDATE instances SET prompt_tokens = 41 WHERE instance_id = 'demo-unpriced'", []).unwrap();
    drop(db);
    let attached = run(&["attach", "demo-unpriced"]);
    assert!(attached.contains("41 in / unavailable out"), "{attached}");
    let list = run(&["list"]);
    let inbox = run(&["inbox"]);
    assert!(list.contains("EST. COST"));
    for (command, key) in [("list", "instances"), ("inbox", "sessions")] {
        let json: serde_json::Value = serde_json::from_str(&run(&[command, "--json"])).unwrap();
        let rows = json[key].as_array().unwrap();
        for (id, usd, _) in cases {
            let row = rows.iter().find(|row| row["instance_id"] == id).unwrap();
            assert_eq!(row["cost_usd"], usd);
        }
    }
    for (id, usd, label) in cases {
        assert!(list.lines().any(|line| line.contains(id) && line.contains(label)), "{list}");
        let estimate = format!("Estimated cost {label}");
        assert!(inbox.lines().any(|line| line.contains(id) && line.contains(&estimate)), "{inbox}");
        for cmd in ["status", "logs"] {
            let text = run(&[cmd, id]);
            assert!(text.contains(&estimate), "{text}");
            let json: serde_json::Value = serde_json::from_str(&run(&[cmd, id, "--json"])).unwrap();
            assert_eq!(json["instance"]["cost_usd"], usd);
        }
    }
    std::fs::remove_dir_all(&home).unwrap();
}

#[test]
fn wb_run_exits_one_on_failed_or_blocked_and_zero_on_completed_review_or_bg() {
    let (root, repo) = init_temp_git_repo("run-exit-codes");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let repo_s = repo.to_string_lossy().to_string();

    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_wb"))
            .env_remove("EVA_STARTED_BY_EVA")
            .args(args)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("EVA_HOME", &home)
            .output()
            .expect("spawn wb")
    };

    // Completed -> exit 0.
    let ok = run(&[
        "run", "passing task", "--repo", &repo_s,
        "--workflow", "direct", "--profile", "replay",
        "--verify-cmd", VERIFY_PASS, "--min-free-ram-gb", "0.05", "--json",
    ]);
    assert_eq!(ok.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&ok.stderr));
    let v_ok: serde_json::Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!(v_ok["status"], "completed");

    // Waiting for human review as planned -> exit 0.
    let review = run(&[
        "run", "plan for review", "--repo", &repo_s,
        "--workflow", "explain-loop", "--profile", "replay",
        "--min-free-ram-gb", "0.05", "--json",
    ]);
    assert_eq!(review.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&review.stderr));
    let v_rev: serde_json::Value = serde_json::from_slice(&review.stdout).unwrap();
    assert_eq!(v_rev["status"], "awaiting_approval");

    // Failed run -> exit 1, both with `--json` (still emitting JSON) and plain output.
    let fail_json = run(&[
        "run", "failing task json", "--repo", &repo_s,
        "--workflow", "direct", "--profile", "replay",
        "--verify-cmd", VERIFY_FAIL, "--min-free-ram-gb", "0.05", "--json",
    ]);
    assert_eq!(fail_json.status.code(), Some(1));
    let v_fail: serde_json::Value = serde_json::from_slice(&fail_json.stdout).unwrap();
    assert_eq!(v_fail["status"], "failed");

    let fail_plain = run(&[
        "run", "failing task plain", "--repo", &repo_s,
        "--workflow", "direct", "--profile", "replay",
        "--verify-cmd", VERIFY_FAIL, "--min-free-ram-gb", "0.05",
    ]);
    assert_eq!(fail_plain.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&fail_plain.stdout).contains("[FAILED]"));

    // Held back (blocked) run -> exit 1.
    let blocked = run(&[
        "run", "blocked task", "--repo", &repo_s,
        "--workflow", "direct", "--profile", "replay",
        "--verify-cmd", "nonexistent_wb_check_bin_xyz", "--min-free-ram-gb", "0.05", "--json",
    ]);
    assert_eq!(blocked.status.code(), Some(1));
    let v_blk: serde_json::Value = serde_json::from_slice(&blocked.stdout).unwrap();
    assert_eq!(v_blk["status"], "blocked");

    // Detached `--bg` launch keeps exit 0 when it could start.
    let bg = run(&[
        "run", "bg task", "--repo", &repo_s,
        "--workflow", "explain-loop", "--profile", "replay",
        "--min-free-ram-gb", "0.05", "--bg", "--json",
    ]);
    assert_eq!(bg.status.code(), Some(0), "stderr={}", String::from_utf8_lossy(&bg.stderr));
    let v_bg: serde_json::Value = serde_json::from_slice(&bg.stdout).unwrap();
    assert_eq!(v_bg["detached"], true);
    // Let the quick replay worker finish before removing the scratch folder.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        let list = run(&["list", "--json"]);
        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&list.stdout) {
            let done = v["instances"].as_array().is_some_and(|rows| {
                rows.iter().any(|r| r["task"] == "bg task" && r["status"] != "running")
            });
            if done {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    let _ = std::fs::remove_dir_all(&root);
}

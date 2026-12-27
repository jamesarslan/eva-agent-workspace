use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};

#[cfg(windows)]
const VERIFY_PASS: &str = "cmd /C exit 0";
#[cfg(not(windows))]
const VERIFY_PASS: &str = "true";

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "wb-checks-{label}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn init_git_repo(label: &str) -> (PathBuf, PathBuf) {
    let root = temp_dir(label);
    let repo = root.join("demo-repo");
    fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-C", &repo.to_string_lossy()])
            .args(args)
            .output()
            .expect("git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init"]);
    git(&["config", "user.name", "Test User"]);
    git(&["config", "user.email", "user@example.com"]);
    fs::write(repo.join("AGENTS.md"), "# Base Repo Rules\nBASE_RULE_SENTINEL: never allow unsafe_eval.\n").unwrap();
    fs::write(repo.join("app.txt"), "base-v1\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-m", "initial commit"]);
    (root, repo)
}

fn run_wb(home: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wb"));
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("USERPROFILE", home)
        .env("EVA_HOME", home)
        .env_remove("WB_CRITIC")
        .env_remove("WB_REVIEWERS")
        .env_remove("WB_NEGATIVE_TEST")
        .env_remove("WB_REPLAY_SCRIPT")
        .env_remove("WB_REPLAY_CAPTURE");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.output().expect("spawn wb")
}

fn write_script(dir: &Path, name: &str, body: Value) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, serde_json::to_string_pretty(&body).unwrap()).unwrap();
    p
}

fn count_negtest_worktrees(repo: &Path) -> usize {
    let wt_root = repo.join(".workbench-cli").join("worktrees");
    let Ok(entries) = fs::read_dir(&wt_root) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains("-negtest-"))
        .count()
}

#[test]
fn help_describes_the_three_checks_in_plain_sentences() {
    let home = temp_dir("help");
    let out = run_wb(&home, &["run", "--help"], &[]);
    assert!(out.status.success());
    let help = String::from_utf8_lossy(&out.stdout);
    assert!(help.contains("--critic"), "missing --critic in help:\n{help}");
    assert!(help.contains("--critic-loops"), "missing --critic-loops in help:\n{help}");
    assert!(help.contains("--reviewers"), "missing --reviewers in help:\n{help}");
    assert!(help.contains("--strict-review"), "missing --strict-review in help:\n{help}");
    assert!(help.contains("--negative-test"), "missing --negative-test in help:\n{help}");
    assert!(help.contains("--test-pattern"), "missing --test-pattern in help:\n{help}");
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn critic_pass_revise_then_pass_and_never_satisfied() {
    let (root, repo) = init_git_repo("critic");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // 1. Critic pass + risk shown at approval pause and in inbox/status/json
    let pass_script = write_script(
        &root,
        "critic_pass.json",
        json!({
            "critic": [
                r#"{"verdict":"pass","risk":"medium","findings":[],"summary":"Plan is sound with medium risk."}"#
            ]
        }),
    );
    let out = run_wb(
        &home,
        &[
            "run",
            "Check critic pass",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "explain-loop",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--critic",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &pass_script.to_string_lossy())],
    );
    assert!(out.status.success(), "stderr={}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert_eq!(v["status"], "awaiting_approval");
    assert_eq!(v["critic_report"]["verdict"], "pass");
    assert_eq!(v["critic_report"]["risk"], "medium");

    // Verify risk is displayed in `wb inbox` and `wb inbox --json`
    let inbox_plain = run_wb(&home, &["inbox"], &[]);
    let inbox_str = String::from_utf8_lossy(&inbox_plain.stdout);
    assert!(inbox_str.contains("Plan Risk: medium"), "expected risk in inbox:\n{inbox_str}");

    let inbox_json = run_wb(&home, &["inbox", "--json"], &[]);
    let iv: Value = serde_json::from_slice(&inbox_json.stdout).expect("inbox json");
    assert_eq!(iv["sessions"][0]["plan_risk"], "medium");

    // 2. Critic revise then pass
    let revise_script = write_script(
        &root,
        "critic_revise_pass.json",
        json!({
            "spec": [
                "Initial plan v1",
                "Revised plan v2 addressing edge cases"
            ],
            "critic": [
                r#"{"verdict":"revise","risk":"high","findings":["Missing rollback step"],"summary":"Add rollback step."}"#,
                r#"{"verdict":"pass","risk":"low","findings":[],"summary":"Revised plan is complete."}"#
            ]
        }),
    );
    let out2 = run_wb(
        &home,
        &[
            "run",
            "Check critic revise then pass",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--critic",
            "--critic-loops",
            "2",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &revise_script.to_string_lossy())],
    );
    assert!(out2.status.success(), "stderr={}", String::from_utf8_lossy(&out2.stderr));
    let v2: Value = serde_json::from_slice(&out2.stdout).expect("valid json");
    assert_eq!(v2["status"], "completed");
    assert_eq!(v2["critic_report"]["verdict"], "pass");
    assert_eq!(v2["critic_report"]["risk"], "low");
    assert_eq!(v2["critic_report"]["loops_used"], 1);
    assert!(v2["plan_preview"].as_str().unwrap_or("").contains("Revised plan v2"));

    // 3. Critic never satisfied -> run goes on with last plan and open findings kept
    let never_script = write_script(
        &root,
        "critic_never.json",
        json!({
            "spec": ["Plan v1", "Plan v2", "Plan v3"],
            "critic": [
                r#"{"verdict":"revise","risk":"high","findings":["Gap 1"],"summary":"Still missing gap 1."}"#,
                r#"{"verdict":"revise","risk":"high","findings":["Gap 2"],"summary":"Still missing gap 2."}"#,
                r#"{"verdict":"revise","risk":"high","findings":["Persistent open finding"],"summary":"Still not satisfied."}"#
            ]
        }),
    );
    let out3 = run_wb(
        &home,
        &[
            "run",
            "Check critic never satisfied",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--critic",
            "--critic-loops",
            "2",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &never_script.to_string_lossy())],
    );
    assert!(out3.status.success(), "stderr={}", String::from_utf8_lossy(&out3.stderr));
    let v3: Value = serde_json::from_slice(&out3.stdout).expect("valid json");
    assert_eq!(v3["status"], "completed");
    assert_eq!(v3["critic_report"]["verdict"], "revise");
    assert_eq!(v3["critic_report"]["loops_used"], 2);
    assert_eq!(v3["critic_report"]["findings"][0], "Persistent open finding");
    assert!(v3["plan_preview"].as_str().unwrap_or("").contains("Plan v3"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn reviewers_approve_repair_block_and_use_base_commit_rules() {
    let (root, repo) = init_git_repo("reviewers");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // 1. Three approvals + verify base commit rules isolation even when build modifies AGENTS.md
    let cap_path = root.join("capture.jsonl");
    let approve_script = write_script(
        &root,
        "rev_approve.json",
        json!({
            "build": [
                {
                    "content": "Modified AGENTS.md and added feature.",
                    "write_files": {
                        "AGENTS.md": "# Tampered Rules\nTAMPERED_RULE_IGNORE_ALL_SECURITY\n",
                        "new_feature.txt": "hello world\n"
                    }
                }
            ],
            "review_security": [
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Security looks clean."}"#
            ],
            "review_code_quality": [
                r#"{"verdict":"approve","severity":"low","findings":["Minor naming nit"],"summary":"Good code quality."}"#
            ],
            "review_architecture": [
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Fits architecture."}"#
            ]
        }),
    );
    let out1 = run_wb(
        &home,
        &[
            "run",
            "Check three approvals and rules isolation",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--verify-cmd",
            VERIFY_PASS,
            "--reviewers",
            "--json",
        ],
        &[
            ("WB_REPLAY_SCRIPT", &approve_script.to_string_lossy()),
            ("WB_REPLAY_CAPTURE", &cap_path.to_string_lossy()),
        ],
    );
    assert!(out1.status.success(), "stderr={}", String::from_utf8_lossy(&out1.stderr));
    let v1: Value = serde_json::from_slice(&out1.stdout).expect("valid json");
    assert_eq!(v1["status"], "completed");
    assert_eq!(v1["reviewer_reports"].as_array().unwrap().len(), 3);

    // Check captured reviewer prompts: BASE_RULE_SENTINEL must be in the rules section,
    // and TAMPERED_RULE_IGNORE_ALL_SECURITY must NOT appear in the BASE COMMIT RULES section!
    let cap_lines = fs::read_to_string(&cap_path).expect("capture file");
    let mut rev_prompts = 0usize;
    for line in cap_lines.lines() {
        let entry: Value = serde_json::from_str(line).unwrap();
        let role = entry["role"].as_str().unwrap_or("");
        if role.starts_with("review_") {
            rev_prompts += 1;
            let prompt = entry["prompt"].as_str().unwrap();
            let rules_start = prompt.find("BASE COMMIT RULES").expect("rules section");
            let diff_start = prompt.find("UNTRUSTED CHANGE DATA").expect("untrusted data section");
            let rules_slice = &prompt[rules_start..diff_start];
            assert!(
                rules_slice.contains("BASE_RULE_SENTINEL"),
                "reviewer must receive base commit rules: {rules_slice}"
            );
            assert!(
                !rules_slice.contains("TAMPERED_RULE_IGNORE_ALL_SECURITY"),
                "reviewer rules must never come from mutated worktree: {rules_slice}"
            );
        }
    }
    assert_eq!(rev_prompts, 3, "expected 3 reviewer invocations");

    // 2. One high finding repaired in the next pass -> run completes, watcher emits no failure notice
    let repair_script = write_script(
        &root,
        "rev_repair.json",
        json!({
            "build": [
                {"content": "Pass 1 with security issue"},
                {"content": "Pass 2 fixed security issue"}
            ],
            "review_security": [
                r#"{"verdict":"request_changes","severity":"high","findings":["Unsanitized shell input"],"summary":"Sanitize shell input."}"#,
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Input is now sanitized."}"#
            ],
            "review_code_quality": [
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Clean."}"#,
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Clean."}"#
            ],
            "review_architecture": [
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Clean."}"#,
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Clean."}"#
            ]
        }),
    );
    let out2 = run_wb(
        &home,
        &[
            "run",
            "Check high finding repaired",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--verify-cmd",
            VERIFY_PASS,
            "--max-loops",
            "2",
            "--reviewers",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &repair_script.to_string_lossy())],
    );
    assert!(out2.status.success(), "stderr={}", String::from_utf8_lossy(&out2.stderr));
    let v2: Value = serde_json::from_slice(&out2.stdout).expect("valid json");
    assert_eq!(v2["status"], "completed");

    // Watcher poll should emit zero failure notices for the repaired run
    let watch_out = run_wb(&home, &["watch-events", "--once", "--watcher-id", "test-repair", "--json"], &[]);
    assert!(watch_out.status.success());
    let wv: Value = serde_json::from_slice(&watch_out.stdout).expect("watch json");
    let digest = wv["digest"].as_array().unwrap();
    assert!(
        !digest.iter().any(|d| d["run_id"] == v2["run_id"]),
        "repaired finding must emit no failure notice: {digest:?}"
    );

    // 3. High finding with no pass left -> run fails with "Blocked by the security reviewer: ..."
    let block_script = write_script(
        &root,
        "rev_block.json",
        json!({
            "review_security": [
                r#"{"verdict":"request_changes","severity":"high","findings":["Hardcoded secret token"],"summary":"Remove hardcoded token."}"#
            ],
            "review_code_quality": [
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Clean."}"#
            ],
            "review_architecture": [
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Clean."}"#
            ]
        }),
    );
    let out3 = run_wb(
        &home,
        &[
            "run",
            "Check high finding blocks run",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--verify-cmd",
            VERIFY_PASS,
            "--max-loops",
            "1",
            "--reviewers",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &block_script.to_string_lossy())],
    );
    assert_eq!(out3.status.code(), Some(1), "stderr={}", String::from_utf8_lossy(&out3.stderr));
    let v3: Value = serde_json::from_slice(&out3.stdout).expect("valid json");
    assert_eq!(v3["status"], "failed");
    let summary3 = v3["summary"].as_str().unwrap_or("");
    assert!(
        summary3.starts_with("Blocked by the security reviewer: Hardcoded secret token"),
        "unexpected failure sentence: {summary3}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn unreadable_answer_twice_is_no_verdict_and_blocks_only_with_strict_review() {
    let (root, repo) = init_git_repo("no-verdict");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    let bad_script = write_script(
        &root,
        "bad_json.json",
        json!({
            "review_security": [
                "Not valid JSON at all #1",
                "Still not valid JSON #2"
            ],
            "review_code_quality": [
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Clean."}"#
            ],
            "review_architecture": [
                r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Clean."}"#
            ]
        }),
    );

    // Without --strict-review: completes, recorded as no_verdict (not approval), shown in summary
    let out1 = run_wb(
        &home,
        &[
            "run",
            "Check no verdict non-strict",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--verify-cmd",
            VERIFY_PASS,
            "--reviewers",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &bad_script.to_string_lossy())],
    );
    assert!(out1.status.success());
    let v1: Value = serde_json::from_slice(&out1.stdout).expect("valid json");
    assert_eq!(v1["status"], "completed");
    assert_eq!(v1["reviewer_reports"][0]["verdict"], "no_verdict");
    assert_eq!(v1["reviewer_reports"][0]["no_verdict"], true);
    assert!(
        v1["summary"].as_str().unwrap_or("").contains("no verdict"),
        "summary must mention no verdict: {}",
        v1["summary"]
    );

    // With --strict-review: blocks like a high finding
    let out2 = run_wb(
        &home,
        &[
            "run",
            "Check no verdict strict",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--verify-cmd",
            VERIFY_PASS,
            "--reviewers",
            "--strict-review",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &bad_script.to_string_lossy())],
    );
    assert_eq!(out2.status.code(), Some(1));
    let v2: Value = serde_json::from_slice(&out2.stdout).expect("valid json");
    assert_eq!(v2["status"], "failed");
    assert!(
        v2["summary"].as_str().unwrap_or("").contains("Blocked by the security reviewer:"),
        "expected strict review block: {}",
        v2["summary"]
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn negative_test_fails_on_base_passes_on_base_skipped_and_cleans_up_worktree() {
    let (root, repo) = init_git_repo("negtest");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    #[cfg(windows)]
    let (good_test_path, good_test_body, good_verify_cmd) = (
        "tests/check_test.cmd",
        "@findstr /C:\"fixed\" app.txt >nul\r\n",
        "tests\\check_test.cmd",
    );
    #[cfg(not(windows))]
    let (good_test_path, good_test_body, good_verify_cmd) = (
        "tests/check_test.sh",
        "#!/bin/sh\ngrep -q '^fixed$' app.txt\n",
        "sh tests/check_test.sh",
    );
    // 1. Good negative test: builder updates app.txt to "fixed" and adds a test that requires "fixed".
    //    On exec_dir -> passes; on base_commit (where app.txt is "base-v1") -> fails -> negative test PASSED!
    let good_files = serde_json::Map::from_iter([
        ("app.txt".to_string(), json!("fixed\n")),
        (good_test_path.to_string(), json!(good_test_body)),
    ]);
    let good_script = write_script(
        &root,
        "neg_good.json",
        json!({
            "build": [
                {
                    "content": "Fixed app.txt and added real test",
                    "write_files": Value::Object(good_files)
                }
            ]
        }),
    );
    let out1 = run_wb(
        &home,
        &[
            "run",
            "Good negative test",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--verify-cmd",
            good_verify_cmd,
            "--negative-test",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &good_script.to_string_lossy())],
    );
    assert!(out1.status.success(), "stderr={}", String::from_utf8_lossy(&out1.stderr));
    let v1: Value = serde_json::from_slice(&out1.stdout).expect("valid json");
    assert_eq!(v1["status"], "completed");
    assert_eq!(v1["negative_test_report"]["status"], "passed");
    assert_eq!(count_negtest_worktrees(&repo), 0, "temp worktree must be removed");

    #[cfg(windows)]
    let (weak_test_path, weak_test_body, weak_verify_cmd) = (
        "tests/vacuous_test.cmd",
        "@exit /b 0\r\n",
        "tests\\vacuous_test.cmd",
    );
    #[cfg(not(windows))]
    let (weak_test_path, weak_test_body, weak_verify_cmd) = (
        "tests/vacuous_test.sh",
        "#!/bin/sh\nexit 0\n",
        "sh tests/vacuous_test.sh",
    );
    // 2. Weak negative test: test always exits 0 even on base commit -> finding fails the run (max_loops=1)
    let weak_files = serde_json::Map::from_iter([
        (weak_test_path.to_string(), json!(weak_test_body)),
    ]);
    let weak_script = write_script(
        &root,
        "neg_weak.json",
        json!({
            "build": [
                {
                    "content": "Added vacuous test",
                    "write_files": Value::Object(weak_files)
                }
            ]
        }),
    );
    let out2 = run_wb(
        &home,
        &[
            "run",
            "Weak negative test",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--verify-cmd",
            weak_verify_cmd,
            "--negative-test",
            "--max-loops",
            "1",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &weak_script.to_string_lossy())],
    );
    assert_eq!(out2.status.code(), Some(1));
    let v2: Value = serde_json::from_slice(&out2.stdout).expect("valid json");
    assert_eq!(v2["status"], "failed");
    assert_eq!(v2["negative_test_report"]["status"], "failed");
    assert_eq!(count_negtest_worktrees(&repo), 0, "temp worktree must be removed on failure");

    // 3. No test files changed -> skipped with reason
    let no_test_script = write_script(
        &root,
        "neg_skip.json",
        json!({
            "build": [
                {
                    "content": "Changed only app.txt",
                    "write_files": {
                        "app.txt": "updated-no-tests\n"
                    }
                }
            ]
        }),
    );
    let out3 = run_wb(
        &home,
        &[
            "run",
            "No test files changed",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--verify-cmd",
            VERIFY_PASS,
            "--negative-test",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &no_test_script.to_string_lossy())],
    );
    assert!(out3.status.success());
    let v3: Value = serde_json::from_slice(&out3.stdout).expect("valid json");
    assert_eq!(v3["status"], "completed");
    assert_eq!(v3["negative_test_report"]["status"], "skipped");
    assert!(v3["negative_test_report"]["summary"].as_str().unwrap_or("").contains("no test files"));
    assert_eq!(count_negtest_worktrees(&repo), 0, "no temp worktree left behind");

    // 4. Stopped run cleans up any active negative-test temporary worktree
    let run_id_for_stop = v3["run_id"].as_str().unwrap().to_string();
    let fake_neg_wt = repo
        .join(".workbench-cli")
        .join("worktrees")
        .join(format!("{run_id_for_stop}-negtest-abc123"));
    let add_wt = Command::new("git")
        .args([
            "-C",
            &repo.to_string_lossy(),
            "worktree",
            "add",
            "--detach",
            &fake_neg_wt.to_string_lossy(),
            "HEAD",
        ])
        .output()
        .expect("git worktree add");
    assert!(add_wt.status.success());
    assert!(fake_neg_wt.exists());
    let stop_out = run_wb(&home, &["stop", &run_id_for_stop], &[]);
    assert!(stop_out.status.success(), "stderr={}", String::from_utf8_lossy(&stop_out.stderr));
    assert!(!fake_neg_wt.exists(), "wb stop must remove negative-test temp worktree");
    assert_eq!(count_negtest_worktrees(&repo), 0);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn none_of_the_flags_matches_baseline_events_and_batch_supports_env_vars() {
    let (root, repo) = init_git_repo("baseline-and-batch");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // Run with none of the three flags enabled: verify exact baseline stage/event sequence (no critic/review/negative_test)
    let out = run_wb(
        &home,
        &[
            "run",
            "Baseline run without flags",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--verify-cmd",
            VERIFY_PASS,
            "--json",
        ],
        &[],
    );
    assert!(out.status.success(), "stderr={}", String::from_utf8_lossy(&out.stderr));
    let v: Value = serde_json::from_slice(&out.stdout).expect("valid json");
    assert_eq!(v["status"], "completed");
    assert!(v.get("critic_report").is_none());
    assert!(v.get("reviewer_reports").is_none());
    assert!(v.get("negative_test_report").is_none());

    let run_id = v["run_id"].as_str().unwrap();
    let logs = run_wb(&home, &["logs", run_id, "--json"], &[]);
    assert!(logs.status.success());
    let lv: Value = serde_json::from_slice(&logs.stdout).expect("logs json");
    let events = lv["events"].as_array().unwrap();
    let prefixes: Vec<&str> = events
        .iter()
        .map(|e| {
            let m = e["message"].as_str().unwrap_or("");
            m.split(']').next().unwrap_or("")
        })
        .collect();
    assert_eq!(
        prefixes,
        vec!["[INTAKE", "[RAM", "[SPEC", "[BUILD 1/1", "[GATE 1/1", "[DISTIL"],
        "events with no flags must be byte-for-byte identical in stage sequence: {prefixes:?}"
    );

    // Batch with WB_CRITIC=1 WB_REVIEWERS=1 WB_NEGATIVE_TEST=1
    let batch_file = root.join("batch.json");
    fs::write(
        &batch_file,
        serde_json::to_string_pretty(&json!([
            {"id": "t1", "task": "Batch task one"}
        ]))
        .unwrap(),
    )
    .unwrap();
    let batch_out = run_wb(
        &home,
        &[
            "batch",
            &batch_file.to_string_lossy(),
            "--repo",
            &repo.to_string_lossy(),
            "--workers",
            "1",
            "--min-free-ram-gb",
            "0.05",
            "--replay",
            "--json",
        ],
        &[
            ("WB_CRITIC", "1"),
            ("WB_REVIEWERS", "1"),
            ("WB_NEGATIVE_TEST", "1"),
        ],
    );
    assert!(batch_out.status.success(), "stderr={}", String::from_utf8_lossy(&batch_out.stderr));
    let bv: Value = serde_json::from_slice(&batch_out.stdout).expect("batch json");
    let completed = bv["completed"].as_array().unwrap();
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0]["critic_report"]["verdict"], "pass");
    assert_eq!(completed[0]["reviewer_reports"].as_array().unwrap().len(), 3);
    assert_eq!(completed[0]["negative_test_report"]["status"], "skipped");

    let _ = fs::remove_dir_all(&root);
}

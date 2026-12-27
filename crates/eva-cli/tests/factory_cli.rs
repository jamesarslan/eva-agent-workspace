#![cfg(feature = "full")]
//! End-to-end CLI tests for `eva factory` using temporary `EVA_HOME`, `EVA_NO_FIXED_PATHS=1`,
//! and stand-in `wb` scripts (never the real `wb`).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

static COUNTER: AtomicU64 = AtomicU64::new(1);

struct Scratch {
    root: PathBuf,
    home: PathBuf,
    eva_home: PathBuf,
    repo: PathBuf,
    bin_old_wb: PathBuf,
    bin_new_wb: PathBuf,
}

impl Scratch {
    fn new(tag: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "eva-factory-cli-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let home = root.join("home");
        let eva_home = root.join("eva-home");
        let repo = root.join("demo-repo");
        let bin_old_wb = root.join("bin-old");
        let bin_new_wb = root.join("bin-new");

        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&eva_home).unwrap();
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&bin_old_wb).unwrap();
        fs::create_dir_all(&bin_new_wb).unwrap();
        // These tests cover factory levels up to Autonomous, so this computer starts at Turbo.
        // `factory_levels_follow_the_work_level` covers the lower levels.
        eva_worklevel::set(&eva_home, eva_worklevel::WorkLevel::Turbo, eva_worklevel::SetFrom::Computer)
            .unwrap();

        // Stand-in wb #1: current wb (no --merge-into, --protect, --critic, --reviewers, --negative-test).
        write_fake_wb(
            &bin_old_wb,
            "Usage: wb run <TASK> --repo <REPO> --workflow <WF> --profile <P> --mode <M> --max-loops <N> --verify-cmd <CMD> --merge",
        );

        // Stand-in wb #2: future wb with --merge-into, --protect, --critic, --reviewers, --negative-test.
        write_fake_wb(
            &bin_new_wb,
            "Usage: wb run <TASK> --repo <REPO> --workflow <WF> --profile <P> --mode <M> --max-loops <N> --verify-cmd <CMD> --merge-into <BRANCH> --protect <PATH> --critic --reviewers --negative-test --safety <LEVEL>",
        );

        Self {
            root,
            home,
            eva_home,
            repo,
            bin_old_wb,
            bin_new_wb,
        }
    }

    fn eva_cmd(&self, args: &[&str], use_new_wb: bool) -> Command {
        let bin_dir = if use_new_wb {
            &self.bin_new_wb
        } else {
            &self.bin_old_wb
        };
        let path_env = match std::env::var_os("PATH") {
            Some(existing) => {
                let mut paths = vec![bin_dir.clone()];
                paths.extend(std::env::split_paths(&existing));
                std::env::join_paths(paths).unwrap()
            }
            None => std::env::join_paths([bin_dir]).unwrap(),
        };

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
        cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("EVA_HOME", &self.eva_home)
            .env("EVA_NO_FIXED_PATHS", "1")
            .env("NO_COLOR", "1")
            .env("PATH", path_env)
            // The suite itself may be run by a worker Eva started; the tests act as a person.
            .env_remove("EVA_STARTED_BY_EVA")
            .env_remove("EVA_ENDPOINT_KEY");
        cmd
    }

    fn run(&self, args: &[&str], use_new_wb: bool, stdin_text: Option<&str>) -> Output {
        let mut cmd = self.eva_cmd(args, use_new_wb);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        if stdin_text.is_some() {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }
        let mut child = cmd.spawn().expect("spawn eva");
        if let Some(input) = stdin_text {
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input.as_bytes()).unwrap();
        }
        child.wait_with_output().expect("wait eva")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[cfg(unix)]
fn write_fake_wb(dir: &Path, help_line: &str) {
    use std::os::unix::fs::PermissionsExt;
    let script_path = dir.join("wb");
    let body = format!(
        "#!/bin/sh\nif [ \"$1\" = \"run\" ] && [ \"$2\" = \"--help\" ]; then\n  printf '%s\\n' \"{help_line}\"\n  exit 0\nfi\nprintf 'FAKE_WB_CALLED %s\\n' \"$*\"\nexit 0\n"
    );
    fs::write(&script_path, body).unwrap();
    let mut perms = fs::metadata(&script_path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&script_path, perms).unwrap();
}

#[cfg(windows)]
fn write_fake_wb(dir: &Path, help_line: &str) {
    let help_path = dir.join("wb-help.txt");
    fs::write(&help_path, format!("{help_line}\r\n")).unwrap();
    let script_path = dir.join("wb.cmd");
    let body = "@echo off\r\nif \"%~1\"==\"run\" if \"%~2\"==\"--help\" (\r\n  type \"%~dp0wb-help.txt\"\r\n  exit /b 0\r\n)\r\necho FAKE_WB_CALLED %*\r\nexit /b 0\r\n";
    fs::write(&script_path, body).unwrap();
}

fn stdout_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr_str(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn init_git_repo(repo: &Path) {
    let ok = Command::new("git")
        .args(["init", "-b", "main"])
        .current_dir(repo)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !ok {
        let _ = Command::new("git")
            .args(["init"])
            .current_dir(repo)
            .output();
    }
}

#[test]
fn bare_factory_hint_and_full_crud_lifecycle() {
    let s = Scratch::new("crud");
    let repo_str = s.repo.to_string_lossy().to_string();

    // Bare `eva factory` with no saved factories shows hint.
    let empty = s.run(&["factory"], false, None);
    assert!(empty.status.success(), "stderr: {}", stderr_str(&empty));
    let empty_out = stdout_str(&empty);
    assert!(empty_out.contains("No factories saved yet"));
    assert!(empty_out.contains("eva factory new"));

    // Create a factory with passing check.
    let created = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "demo",
            "--check",
            "echo baseline-ok",
            "--rules",
            "AGENTS.md",
            "--trust-folder",
            "--yes",
        ],
        false,
        None,
    );
    assert!(created.status.success(), "stderr: {}", stderr_str(&created));
    assert!(stdout_str(&created).contains("Saved factory 'demo'"));

    // List shows it.
    let listed = s.run(&["factory", "list"], false, None);
    assert!(listed.status.success());
    assert!(stdout_str(&listed).contains("demo"));
    assert!(stdout_str(&listed).contains("Guarded"));

    // Show tree + --explain + --json.
    let shown = s.run(&["factory", "show", "demo", "--explain"], false, None);
    assert!(shown.status.success());
    let shown_txt = stdout_str(&shown);
    assert!(shown_txt.contains("Intake"));
    assert!(shown_txt.contains("Approval"));
    assert!(shown_txt.contains("Check (required)"));
    assert!(shown_txt.contains("Guard (required)"));
    assert!(shown_txt.contains("Why:"));
    assert!(shown_txt.contains("Risk:"));

    let shown_json = s.run(&["factory", "show", "demo", "--json"], false, None);
    assert!(shown_json.status.success());
    let graph: Value = serde_json::from_str(&stdout_str(&shown_json)).unwrap();
    let nodes = graph["nodes"].as_array().unwrap();
    let links = graph["links"].as_array().unwrap();
    assert_eq!(links.len(), nodes.len() - 1);
    assert!(nodes.iter().any(|n| n["id"] == "approval"));
    assert_eq!(
        nodes.iter().find(|n| n["id"] == "check").unwrap()["removable"],
        Value::Bool(false)
    );
    assert_eq!(
        nodes.iter().find(|n| n["id"] == "guard").unwrap()["removable"],
        Value::Bool(false)
    );

    // Remove deletes recipe only, never code folder.
    let removed = s.run(&["factory", "remove", "demo", "--yes"], false, None);
    assert!(removed.status.success());
    assert!(s.repo.is_dir(), "code folder must stay untouched");

    let after = s.run(&["factory", "list"], false, None);
    assert!(stdout_str(&after).contains("No factories saved yet"));
}

#[test]
fn no_check_refused_via_cli_and_hand_edited_file() {
    let s = Scratch::new("no-check");
    let repo_str = s.repo.to_string_lossy().to_string();

    // CLI without --check.
    let res = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "nocheck",
            "--yes",
        ],
        false,
        None,
    );
    assert!(!res.status.success());
    assert!(stderr_str(&res).contains("at least one check"));

    // Create valid, then hand-edit factory.toml to empty checks.
    let ok = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "hand",
            "--check",
            "echo ok",
            "--trust-folder",
            "--yes",
        ],
        false,
        None,
    );
    assert!(ok.status.success());
    let path = s.eva_home.join("factories").join("hand").join("factory.toml");
    let raw = fs::read_to_string(&path).unwrap();
    fs::write(&path, raw.replace("checks = [\"echo ok\"]", "checks = []")).unwrap();

    let show_err = s.run(&["factory", "show", "hand"], false, None);
    assert!(!show_err.status.success());
    assert!(stderr_str(&show_err).contains("at least one check"));
}

#[test]
fn baseline_check_failing_and_skip_baseline_marks_unproven_and_blocks_autonomous() {
    let s = Scratch::new("baseline");
    let repo_str = s.repo.to_string_lossy().to_string();

    // Failing baseline check: must not save, prints output tail, explains untouched folder rule.
    let failed = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "broken",
            "--check",
            "echo FAIL_TAIL_MARKER && exit 1",
            "--trust-folder",
            "--yes",
        ],
        false,
        None,
    );
    assert!(!failed.status.success());
    let err = stderr_str(&failed);
    assert!(err.contains("FAIL_TAIL_MARKER"));
    assert!(err.contains("untouched folder"));
    assert!(
        !s.eva_home
            .join("factories")
            .join("broken")
            .join("factory.toml")
            .exists(),
        "failed baseline must not save recipe"
    );

    // --skip-baseline saves, marks "checks not proven" in list and show, blocks Autonomous.
    let skipped = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "unproven",
            "--check",
            "echo ok",
            "--minutes-per-run",
            "15",
            "--runs-at-once",
            "1",
            "--runs-per-day",
            "5",
            "--skip-baseline",
            "--yes",
        ],
        true,
        None,
    );
    assert!(skipped.status.success(), "stderr: {}", stderr_str(&skipped));

    let listed = s.run(&["factory", "list"], true, None);
    assert!(stdout_str(&listed).contains("checks not proven"));

    let shown = s.run(&["factory", "show", "unproven"], true, None);
    assert!(stdout_str(&shown).contains("checks not proven"));

    let auto_attempt = s.run(
        &[
            "factory",
            "level",
            "unproven",
            "autonomous",
            "--confirm",
            "unproven",
        ],
        true,
        None,
    );
    assert!(!auto_attempt.status.success());
    assert!(stderr_str(&auto_attempt).contains("not proven"));
}

#[test]
fn trust_prompt_asked_once_not_answered_by_yes_and_reasked_on_command_change() {
    let s = Scratch::new("trust");
    let repo_str = s.repo.to_string_lossy().to_string();

    // --yes alone does NOT answer the trust question; declining (n) refuses save.
    let declined = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "t1",
            "--check",
            "echo check-one",
            "--yes",
        ],
        false,
        Some("n\n"),
    );
    assert!(!declined.status.success());
    assert!(stderr_str(&declined).contains("run these here?"));

    // Answering "y" trusts the folder for "echo check-one" and saves.
    let accepted = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "t1",
            "--check",
            "echo check-one",
            "--yes",
        ],
        false,
        Some("y\n"),
    );
    assert!(accepted.status.success(), "stderr: {}", stderr_str(&accepted));
    assert!(stderr_str(&accepted).contains("run these here?"));

    // Second factory on same folder with SAME command does NOT ask again (even with null stdin).
    let second_same = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "t2",
            "--check",
            "echo check-one",
            "--yes",
        ],
        false,
        None,
    );
    assert!(
        second_same.status.success(),
        "stderr: {}",
        stderr_str(&second_same)
    );
    assert!(!stderr_str(&second_same).contains("run these here?"));

    // What the question shows is what would run: no sign of a command is hidden by the terminal.
    let hidden = s.run(
        &["factory", "new", "--folder", &repo_str, "--name", "t4", "--check", "echo ok #\u{1b}[8m\u{200b}", "--yes"],
        false,
        Some("n\n"),
    );
    assert!(!hidden.status.success());
    assert!(stderr_str(&hidden).contains("  echo ok #\\x1b[8m<U+200B>\n"), "{:?}", stderr_str(&hidden));

    // Changed check command on same folder MUST ask again (null stdin -> declined).
    let changed_cmd = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "t3",
            "--check",
            "echo check-two",
            "--yes",
        ],
        false,
        None,
    );
    assert!(!changed_cmd.status.success());
    assert!(stderr_str(&changed_cmd).contains("run these here?"));
}

#[test]
fn levels_dry_run_autonomous_gates_and_no_plain_merge() {
    let s = Scratch::new("levels");
    init_git_repo(&s.repo);
    let repo_str = s.repo.to_string_lossy().to_string();

    // Create Guarded factory without limits first.
    let created = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "pipe",
            "--check",
            "echo c1",
            "--check",
            "echo c2",
            "--trust-folder",
            "--yes",
        ],
        false,
        None,
    );
    assert!(created.status.success(), "stderr: {}", stderr_str(&created));

    // Guarded dry-run.
    let dry_g = s.run(&["factory", "run", "pipe", "Add feature", "--dry-run"], false, None);
    assert!(dry_g.status.success(), "stderr: {}", stderr_str(&dry_g));
    let cmd_g = stdout_str(&dry_g);
    assert!(cmd_g.contains("--mode hands-on"));
    assert!(cmd_g.contains("--max-loops 1"));
    assert!(cmd_g.contains("echo c1 && echo c2"));
    assert!(!cmd_g.contains(" --merge ") && !cmd_g.ends_with(" --merge\n"));

    // Switch to Assisted and check dry-run.
    let to_assisted = s.run(&["factory", "level", "pipe", "assisted"], false, None);
    assert!(to_assisted.status.success());
    let dry_a = s.run(&["factory", "run", "pipe", "Add feature", "--dry-run"], false, None);
    assert!(dry_a.status.success());
    let cmd_a = stdout_str(&dry_a);
    assert!(cmd_a.contains("--mode default"));
    assert!(cmd_a.contains("--max-loops 3"));
    assert!(!cmd_a.contains(" --merge ") && !cmd_a.ends_with(" --merge\n"));

    // Autonomous refused without limits.
    let no_lim = s.run(
        &["factory", "level", "pipe", "autonomous", "--confirm", "pipe"],
        true,
        None,
    );
    assert!(!no_lim.status.success());
    assert!(stderr_str(&no_lim).contains("limits"));

    // Autonomous refused with old wb (missing --merge-into and --protect).
    let old_wb_err = s.run(
        &[
            "factory",
            "level",
            "pipe",
            "autonomous",
            "--minutes-per-run",
            "30",
            "--runs-at-once",
            "2",
            "--runs-per-day",
            "10",
            "--confirm",
            "pipe",
        ],
        false,
        None,
    );
    assert!(!old_wb_err.status.success());
    assert!(stderr_str(&old_wb_err).contains("--merge-into"));
    assert!(stderr_str(&old_wb_err).contains("--protect"));

    // Autonomous refused without confirmation (null stdin).
    let no_conf = s.run(
        &[
            "factory",
            "level",
            "pipe",
            "autonomous",
            "--minutes-per-run",
            "30",
            "--runs-at-once",
            "2",
            "--runs-per-day",
            "10",
        ],
        true,
        None,
    );
    assert!(!no_conf.status.success());
    assert!(stderr_str(&no_conf).contains("not confirmed"));

    // Merge into main branch refused without --merge-to-main.
    let main_refused = s.run(
        &[
            "factory",
            "level",
            "pipe",
            "autonomous",
            "--minutes-per-run",
            "30",
            "--runs-at-once",
            "2",
            "--runs-per-day",
            "10",
            "--merge-into",
            "main",
            "--confirm",
            "pipe",
        ],
        true,
        None,
    );
    assert!(!main_refused.status.success());
    assert!(stderr_str(&main_refused).contains("main"));

    // Autonomous accepted with new wb, limits, non-main merge target, and --confirm.
    let ok_auto = s.run(
        &[
            "factory",
            "level",
            "pipe",
            "autonomous",
            "--minutes-per-run",
            "30",
            "--runs-at-once",
            "2",
            "--runs-per-day",
            "10",
            "--repair-passes",
            "4",
            "--merge-into",
            "staging",
            "--confirm",
            "pipe",
        ],
        true,
        None,
    );
    assert!(ok_auto.status.success(), "stderr: {}", stderr_str(&ok_auto));
    assert!(stdout_str(&ok_auto).contains("[AUTONOMOUS]"));

    // List and show carry visible [AUTONOMOUS] mark.
    let list_out = s.run(&["factory", "list"], true, None);
    assert!(stdout_str(&list_out).contains("[AUTONOMOUS]"));
    let show_out = s.run(&["factory", "show", "pipe"], true, None);
    assert!(stdout_str(&show_out).contains("[AUTONOMOUS]"));
    assert!(!stdout_str(&show_out).contains("Approval"));

    // Autonomous dry-run emits --mode dark, --merge-into staging, --protect, and NEVER plain --merge.
    let dry_auto = s.run(&["factory", "run", "pipe", "Ship it", "--dry-run"], true, None);
    assert!(dry_auto.status.success(), "stderr: {}", stderr_str(&dry_auto));
    let cmd_auto = stdout_str(&dry_auto);
    assert!(cmd_auto.contains("[AUTONOMOUS]"));
    assert!(cmd_auto.contains("--mode dark"));
    assert!(cmd_auto.contains("--max-loops 4"));
    assert!(cmd_auto.contains("--merge-into staging"));
    assert!(cmd_auto.contains("--protect"));
    assert!(!cmd_auto.contains(" --merge ") && !cmd_auto.ends_with(" --merge\n"));
}

#[test]
fn keep_in_folder_tamper_ignores_level_and_limits_and_shows_diff() {
    let s = Scratch::new("tamper");
    let repo_str = s.repo.to_string_lossy().to_string();

    let created = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "shared",
            "--check",
            "echo ok",
            "--keep-in-folder",
            "--trust-folder",
            "--yes",
        ],
        false,
        None,
    );
    assert!(created.status.success(), "stderr: {}", stderr_str(&created));

    let folder_file = s.repo.join(".eva").join("factory.toml");
    assert!(folder_file.is_file());
    let orig = fs::read_to_string(&folder_file).unwrap();
    let tampered = format!(
        "level = \"autonomous\"\n{}\n[limits]\nruns_per_day = 999\n",
        orig.replace("worker = \"auto\"", "worker = \"codex\"")
    );
    fs::write(&folder_file, tampered).unwrap();

    // Next command shows the diff and ignored restricted keys; accepting "y" adopts worker only.
    let shown = s.run(&["factory", "show", "shared"], false, Some("y\n"));
    assert!(shown.status.success(), "stderr: {}", stderr_str(&shown));
    let err = stderr_str(&shown);
    assert!(err.contains("changed outside Eva"));
    assert!(err.contains("level"));
    assert!(err.contains("limits"));
    assert!(err.contains("worker"));

    let out = stdout_str(&shown);
    assert!(out.contains("Guarded"), "level must remain Guarded");
    assert!(!out.contains("[AUTONOMOUS]"));
    assert!(out.contains("Worker:  codex"));
}

#[test]
fn extra_stages_passed_when_supported_and_noticed_when_missing() {
    let s = Scratch::new("stages");
    let repo_str = s.repo.to_string_lossy().to_string();

    let created = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "staged",
            "--check",
            "echo ok",
            "--critic",
            "--reviewers",
            "--negative-test",
            "--trust-folder",
            "--yes",
        ],
        false,
        None,
    );
    assert!(created.status.success(), "stderr: {}", stderr_str(&created));

    // Old wb: omits flags and prints one-sentence notice per stage.
    let dry_old = s.run(&["factory", "run", "staged", "Work", "--dry-run"], false, None);
    assert!(dry_old.status.success());
    let old_out = stdout_str(&dry_old);
    assert!(old_out.contains("does not have the critic stage yet"));
    assert!(old_out.contains("does not have the reviewers stage yet"));
    assert!(old_out.contains("does not have the negative-test stage yet"));
    let cmd_line = old_out.lines().last().unwrap_or("");
    assert!(!cmd_line.contains("--critic"));
    assert!(!cmd_line.contains("--reviewers"));
    assert!(!cmd_line.contains("--negative-test"));

    // New wb: passes all three flags and prints no missing-stage notices.
    let dry_new = s.run(&["factory", "run", "staged", "Work", "--dry-run"], true, None);
    assert!(dry_new.status.success());
    let new_out = stdout_str(&dry_new);
    assert!(new_out.contains("--critic"));
    assert!(new_out.contains("--reviewers"));
    assert!(new_out.contains("--negative-test"));
    assert!(!new_out.contains("does not have the"));
}

#[test]
fn limits_refuse_runs_beyond_daily_cap_and_newer_version_refused() {
    let s = Scratch::new("limits-ver");
    let repo_str = s.repo.to_string_lossy().to_string();

    let created = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "capped",
            "--check",
            "echo ok",
            "--runs-at-once",
            "1",
            "--runs-per-day",
            "1",
            "--trust-folder",
            "--yes",
        ],
        false,
        None,
    );
    assert!(created.status.success());

    // First real run against stand-in wb succeeds.
    let run1 = s.run(&["factory", "run", "capped", "Task 1"], false, None);
    assert!(run1.status.success(), "stderr: {}", stderr_str(&run1));
    assert!(stdout_str(&run1).contains("FAKE_WB_CALLED"));

    // Second run on same day refused in one sentence.
    let run2 = s.run(&["factory", "run", "capped", "Task 2"], false, None);
    assert!(!run2.status.success());
    let err = stderr_str(&run2);
    assert!(err.contains("runs_per_day"));

    // Hand-write a newer schema version recipe and verify load fails in one sentence.
    let future_dir = s.eva_home.join("factories").join("future");
    fs::create_dir_all(&future_dir).unwrap();
    fs::write(
        future_dir.join("factory.toml"),
        "version = 99\nname = \"future\"\nfolder = \"/home/user/demo-repo\"\nchecks = [\"echo ok\"]\n",
    )
    .unwrap();
    let future_err = s.run(&["factory", "show", "future"], false, None);
    assert!(!future_err.status.success());
    let ferr = stderr_str(&future_err);
    assert!(ferr.contains("99"));
    assert!(ferr.contains("newer"));
}

#[test]
fn show_is_honest_about_protection_and_limits_for_both_engines() {
    let s = Scratch::new("show-honesty");
    let repo_str = s.repo.to_string_lossy().to_string();

    // Create a factory with no limits set.
    let created = s.run(
        &[
            "factory",
            "new",
            "--folder",
            &repo_str,
            "--name",
            "honest",
            "--check",
            "echo ok",
            "--trust-folder",
            "--yes",
        ],
        false,
        None,
    );
    assert!(created.status.success(), "stderr: {}", stderr_str(&created));

    let unguarded_phrase = "this engine can not yet stop a run from changing these files; they are listed so you can look at them in the result";

    // 1. Stand-in engine WITHOUT --protect (old wb): tree, --explain, and --json.
    let tree_old = s.run(&["factory", "show", "honest"], false, None);
    assert!(tree_old.status.success(), "stderr: {}", stderr_str(&tree_old));
    let tree_old_out = stdout_str(&tree_old);
    assert!(tree_old_out.contains(unguarded_phrase), "tree:\n{tree_old_out}");
    assert!(!tree_old_out.contains("protected paths were untouched"), "tree:\n{tree_old_out}");
    assert!(tree_old_out.contains("no limits set"), "tree:\n{tree_old_out}");

    let explain_old = s.run(&["factory", "show", "honest", "--explain"], false, None);
    assert!(explain_old.status.success(), "stderr: {}", stderr_str(&explain_old));
    let explain_old_out = stdout_str(&explain_old);
    assert!(explain_old_out.contains(unguarded_phrase), "explain:\n{explain_old_out}");
    assert!(
        !explain_old_out.contains("enforces daily and concurrent run limits"),
        "explain must not claim limits are enforced when none are set:\n{explain_old_out}"
    );
    assert!(explain_old_out.contains("no run limits are set"), "explain:\n{explain_old_out}");

    let json_old = s.run(&["factory", "show", "honest", "--json"], false, None);
    assert!(json_old.status.success(), "stderr: {}", stderr_str(&json_old));
    let parsed_old: Value = serde_json::from_slice(&json_old.stdout).expect("json");
    assert_eq!(parsed_old["protection_enforced"].as_bool(), Some(false));
    let guard_old = parsed_old["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["id"] == "guard")
        .unwrap();
    assert!(guard_old["summary"].as_str().unwrap().contains(unguarded_phrase));

    // 2. Stand-in engine WITH --protect (new wb): tree, --explain, and --json.
    let tree_new = s.run(&["factory", "show", "honest"], true, None);
    assert!(tree_new.status.success(), "stderr: {}", stderr_str(&tree_new));
    let tree_new_out = stdout_str(&tree_new);
    assert!(
        tree_new_out.contains("Verify checks passed and protected paths were untouched"),
        "tree:\n{tree_new_out}"
    );
    assert!(!tree_new_out.contains(unguarded_phrase), "tree:\n{tree_new_out}");

    let json_new = s.run(&["factory", "show", "honest", "--json"], true, None);
    assert!(json_new.status.success(), "stderr: {}", stderr_str(&json_new));
    let parsed_new: Value = serde_json::from_slice(&json_new.stdout).expect("json");
    assert_eq!(parsed_new["protection_enforced"].as_bool(), Some(true));
}

#[test]
fn factory_levels_follow_the_work_level() {
    let s = Scratch::new("work-level");
    let repo_str = s.repo.to_string_lossy().to_string();
    // Start this computer at Safe.
    let lowered = s.run(&["level", "safe"], true, None);
    assert!(lowered.status.success(), "stderr: {}", stderr_str(&lowered));

    // Creating above the ceiling is refused with the plain sentence and the command.
    let refused = s.run(
        &[
            "factory", "new", "--folder", &repo_str, "--name", "lvl", "--check", "echo ok",
            "--level", "assisted", "--trust-folder", "--yes",
        ],
        true,
        None,
    );
    assert_eq!(refused.status.code(), Some(2));
    let err = stderr_str(&refused);
    assert!(
        err.contains("An Assisted factory needs the Balanced level, but this computer is at the Safe level.")
            && err.contains("eva level balanced"),
        "stderr: {err}"
    );
    let refused_json = s.run(
        &[
            "factory", "new", "--folder", &repo_str, "--name", "lvl", "--check", "echo ok",
            "--level", "autonomous", "--trust-folder", "--yes", "--json",
        ],
        true,
        None,
    );
    let body: serde_json::Value = serde_json::from_slice(&refused_json.stdout).expect("json refusal");
    assert_eq!(body["code"], "above_work_level");
    assert_eq!(body["needs"], "turbo");
    assert_eq!(body["command"], "eva level turbo");

    // Guarded is fine at Safe; raising it is refused.
    let created = s.run(
        &["factory", "new", "--folder", &repo_str, "--name", "lvl", "--check", "echo ok", "--trust-folder", "--yes"],
        true,
        None,
    );
    assert!(created.status.success(), "stderr: {}", stderr_str(&created));
    let up = s.run(&["factory", "level", "lvl", "assisted"], true, None);
    assert_eq!(up.status.code(), Some(2));
    assert!(stderr_str(&up).contains("needs the Balanced level"));

    // Raised at the computer, then saved as Assisted, then lowered again: it runs as Guarded.
    assert!(s.run(&["level", "balanced"], true, None).status.success());
    assert!(s.run(&["factory", "level", "lvl", "assisted"], true, None).status.success());
    assert!(s.run(&["level", "safe"], true, None).status.success());
    let note = "Saved as Assisted but runs as Guarded because this computer is at the Safe level.";
    assert!(stdout_str(&s.run(&["factory", "list"], true, None)).contains(note));
    assert!(stdout_str(&s.run(&["factory", "show", "lvl"], true, None)).contains(note));
    let dry = s.run(&["factory", "run", "lvl", "Add a test", "--dry-run"], true, None);
    assert!(dry.status.success(), "stderr: {}", stderr_str(&dry));
    let out = stdout_str(&dry);
    assert!(out.contains(note), "{out}");
    assert!(out.contains("--mode hands-on") && out.contains("--safety safe"), "{out}");

    // An older wb without --safety cannot keep a run to Safe: refused.
    let old = s.run(&["factory", "run", "lvl", "Add a test", "--dry-run"], false, None);
    assert!(!old.status.success());
    assert!(stderr_str(&old).contains("no --safety option"));
}

#[test]
fn level_command_shows_and_turbo_needs_the_phrase_without_a_terminal() {
    let s = Scratch::new("level-cmd");
    assert!(s.run(&["level", "safe"], true, None).status.success());
    let shown = s.run(&["level"], true, None);
    let out = stdout_str(&shown);
    assert!(out.contains("Safety level: Safe — Eva asks first."), "{out}");
    assert!(out.contains("eva level turbo"), "{out}");

    // No terminal and no phrase: refused, in plain words.
    let no_phrase = s.run(&["level", "turbo"], true, None);
    assert_eq!(no_phrase.status.code(), Some(2));
    assert!(stderr_str(&no_phrase).contains("--confirm turbo"));
    // --yes is never enough.
    let yes = s.run(&["level", "turbo", "--yes"], true, None);
    assert_eq!(yes.status.code(), Some(2));
    assert!(stderr_str(&yes).contains("`--yes` is not enough for Turbo"));
    // The explicit phrase works.
    let ok = s.run(&["level", "turbo", "--confirm", "turbo"], true, None);
    assert!(ok.status.success(), "stderr: {}", stderr_str(&ok));
    assert!(stdout_str(&ok).contains("Workers can change or delete files without asking."));
    let json = s.run(&["level", "--json"], true, None);
    let v: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(v["level"], "turbo");
    assert_eq!(v["set_from"], "computer");

    // Doctor warns plainly at Turbo.
    let doc = s.run(&["doctor", "work-level"], true, None);
    let dout = stdout_str(&doc);
    assert!(dout.contains("[warn]") && dout.contains("Workers can change or delete files without asking."), "{dout}");
}

#[test]
fn cli_observes_an_active_claim_and_can_finish_an_independent_task() {
    use eva_factory::{CommandOutput, FactoryStore, RunStatus, WorkLevel};

    let s = Scratch::new("claims");
    let created = s.run(
        &[
            "factory", "new", "--folder", s.repo.to_str().unwrap(), "--name", "shared",
            "--check", "echo ok", "--runs-at-once", "2", "--runs-per-day", "4", "--trust-folder", "--yes",
        ],
        false,
        None,
    );
    assert!(created.status.success(), "{}", stderr_str(&created));
    let store = FactoryStore::new(&s.eva_home);
    let recipe = store.load("shared").unwrap().0;
    store.run_checked(&recipe, "Check notes", WorkLevel::Turbo, false, || {
        let id = store.load_runs("shared").unwrap().runs[0].id.clone();
        let same = s.run(&["factory", "run", "shared", " Check notes ", "--json"], false, None);
        assert_eq!(same.status.code(), Some(2));
        let body: Value = serde_json::from_slice(&same.stdout).unwrap();
        assert_eq!(body["code"], "task_in_progress");
        assert_eq!(body["active_run_id"], id);
        let inspect = format!("eva factory runs shared {id}");
        assert_eq!(body["inspect_command"], inspect);
        let text = s.run(&["factory", "run", "shared", "Check notes"], false, None);
        assert_eq!(text.status.code(), Some(2));
        assert!(stderr_str(&text).contains(&inspect));
        assert!(body["error"].as_str().unwrap().contains(&id));
        assert!(!stdout_str(&same).contains("FAKE_WB_CALLED"));
        let remove = s.run(&["factory", "remove", "shared", "--yes", "--json"], false, None);
        assert_eq!(remove.status.code(), Some(2));
        let conflict: Value = serde_json::from_slice(&remove.stdout).unwrap();
        assert_eq!(conflict["code"], "factory_active");
        assert_eq!(conflict["active_run_id"], id);
        assert_eq!(conflict["inspect_command"], inspect);

        let other = s.run(&["factory", "run", "shared", "Check dates"], false, None);
        assert!(other.status.success(), "{}", stderr_str(&other));
        assert!(stdout_str(&other).contains("FAKE_WB_CALLED"));
        let during = store.load_runs("shared").unwrap();
        assert_eq!(during.runs.len(), 2);
        assert_eq!(during.active_count(), 1);
        assert_eq!(during.runs[1].status, RunStatus::Finished);
        Ok(CommandOutput {
            success: true,
            exit_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        })
    }).unwrap();
    let final_rows = store.load_runs("shared").unwrap();
    assert_eq!(final_rows.runs.len(), 2);
    assert_eq!(final_rows.active_count(), 0);
    let list = s.run(&["factory", "runs", "shared", "--json"], false, None);
    assert!(list.status.success());
    let snapshot: Value = serde_json::from_slice(&list.stdout).unwrap();
    assert_eq!(snapshot["active_count"], 0);
    assert!(snapshot["runs"].as_array().unwrap().is_empty());
}

fn inspection_fixture() -> (Scratch, eva_factory::FactoryStore) {
    let s = Scratch::new("inspect");
    let created = s.run(
        &[
            "factory",
            "new",
            "--folder",
            s.repo.to_str().unwrap(),
            "--name",
            "demo",
            "--check",
            "echo ok",
            "--runs-at-once",
            "2",
            "--runs-per-day",
            "4",
            "--trust-folder",
            "--yes",
        ],
        false,
        None,
    );
    assert!(created.status.success(), "{}", stderr_str(&created));
    let store = eva_factory::FactoryStore::new(&s.eva_home);
    (s, store)
}

#[test]
fn factory_runs_preserves_interrupted_claim_and_tracks_late_finish() {
    use chrono::{Duration, Utc};
    use eva_factory::{CommandOutput, RunLedger, WorkLevel};

    let (s, store) = inspection_fixture();
    let recipe = store.load("demo").unwrap().0;
    let path = store.runs_path("demo");
    let mut ledger = RunLedger::default();
    let old = ledger.start_run("hidden-task", Utc::now() - Duration::days(2));
    ledger.runs[0].worker = Some("hidden-profile".into());
    fs::write(&path, toml::to_string(&ledger).unwrap()).unwrap();

    let read = |id: Option<&str>| {
        let mut args = vec!["factory", "runs", "demo", "--json"];
        args.extend(id);
        let before = fs::read(&path).unwrap();
        let out = s.run(&args, false, None);
        assert!(out.status.success(), "{}", stdout_str(&out));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert!(out.stderr.is_empty());
        for hidden in ["hidden-", "FAKE_WB_CALLED", "demo-repo", "eva-home"] {
            assert!(!stdout_str(&out).contains(hidden));
        }
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(result["runs_at_once"], 2);
        assert_eq!(result["runs_per_day"], 4);
        result
    };

    let mut live_id = String::new();
    let mut reader = None;
    store
        .run_checked(&recipe, "hidden-live", WorkLevel::Turbo, false, || {
            live_id = store.load_runs("demo").unwrap().runs[1].id.clone();
            // A writer that stopped before replacement leaves the last full snapshot in charge.
            let partial = path.with_extension("toml.101-123.tmp");
            fs::write(&partial, "hidden-partial [").unwrap();
            let snapshot = read(None);
            assert_eq!(snapshot["active_count"], 2);
            assert_eq!(snapshot["runs"][0]["id"], old);
            assert_eq!(snapshot["runs"][1]["id"], live_id);
            assert_eq!(snapshot["runs"][1]["status"], "running");
            assert!(snapshot["runs"][1]["finished_at"].is_null());
            let today = &snapshot["as_of"].as_str().unwrap()[..10];
            let live_today = &snapshot["runs"][1]["started_at"].as_str().unwrap()[..10] == today;
            assert_eq!(snapshot["started_today_utc"], usize::from(live_today));
            assert_eq!(fs::read_to_string(partial).unwrap(), "hidden-partial [");
            let text = s.run(&["factory", "runs", "demo", &live_id], false, None);
            assert!(text.status.success());
            let text = stdout_str(&text);
            assert!(text.contains(&live_id) && text.contains("worker"));
            assert!(!text.contains(&old) && !text.contains("hidden-"));

            // Let this reader race the real completion write. Either complete snapshot is valid.
            reader = Some(
                s.eva_cmd(&["factory", "runs", "demo", &live_id, "--json"], false)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap(),
            );
            Ok(CommandOutput {
                success: true,
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            })
        })
        .unwrap();

    let out = reader.unwrap().wait_with_output().unwrap();
    assert!(out.status.success(), "{}", stdout_str(&out));
    let racing: Value = serde_json::from_slice(&out.stdout).unwrap();
    let row = &racing["runs"][0];
    assert_eq!(row["id"], live_id);
    match row["status"].as_str().unwrap() {
        "running" => assert!(racing["active_count"] == 2 && row["finished_at"].is_null()),
        "finished" => assert!(racing["active_count"] == 1 && row["finished_at"].is_string()),
        status => panic!("unexpected status {status}"),
    }

    let later = read(Some(&live_id));
    assert_eq!(later["active_count"], 1);
    assert_eq!(later["runs"].as_array().unwrap().len(), 1);
    assert_eq!(later["runs"][0]["status"], "finished");
    assert!(later["runs"][0]["finished_at"].is_string());
    let remaining = read(None);
    assert_eq!(remaining["runs"].as_array().unwrap().len(), 1);
    assert_eq!(remaining["runs"][0]["id"], old);
    assert_eq!(store.load_runs("demo").unwrap().runs.len(), 2);
}

#[test]
fn factory_runs_rejects_unknown_invalid_or_inconsistent_records_without_echo() {
    use eva_factory::RunLedger;
    let (s, store) = inspection_fixture();
    let path = store.runs_path("demo");
    let check = |args: &[&str], code| {
        let original = fs::read(&path).ok();
        let out = s.run(args, false, None);
        assert_eq!(out.status.code(), Some(code));
        let body: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(body["error"].is_string());
        assert!(body.get("runs").is_none() && body.get("active_count").is_none());
        assert!(body.get("inspect_command").is_none());
        assert!(out.stderr.is_empty());
        assert!(!stdout_str(&out).contains("hidden"));
        assert!(!stdout_str(&out).contains("eva-home"));
        assert_eq!(fs::read(&path).ok(), original);
    };
    let list = ["factory", "runs", "demo", "--json"];
    check(&list, 1);
    check(&["factory", "runs", "unknown", "--json"], 1);
    check(&["factory", "runs", "../hidden", "--json"], 2);
    for id in [
        "../hidden",
        "run-1-2;hidden",
        "run-1-2\nhidden",
        "run-0-0",
        "run-1-02",
        "run-+1-1",
        "run-1--1",
        "run-18446744073709551616-1",
    ] {
        check(&["factory", "runs", "demo", id, "--json"], 2);
    }
    fs::write(&path, "hidden [").unwrap();
    check(&list, 1);
    let mut ledger = RunLedger::default();
    ledger.start_run("hidden", chrono::Utc::now());
    let save = |l: &RunLedger| fs::write(&path, toml::to_string(l).unwrap()).unwrap();
    save(&ledger);
    check(&["factory", "runs", "demo", "run-1-1", "--json"], 1);
    ledger.runs.push(ledger.runs[0].clone());
    save(&ledger);
    check(&list, 1);
    ledger.runs.pop();
    ledger.runs[0].finished_at = Some(chrono::Utc::now());
    save(&ledger);
    check(&list, 1);
    ledger.runs[0].finished_at = None;
    ledger.runs[0].id = "run-1-1;hidden".into();
    save(&ledger);
    check(&list, 1);
    check(&["factory", "remove", "demo", "--yes", "--json"], 1);
    let human = s.run(&["factory", "remove", "demo", "--yes"], false, None);
    assert_eq!(human.status.code(), Some(1));
    assert!(!stderr_str(&human).contains("hidden"));
    assert!(!stderr_str(&human).contains("eva factory runs"));
    ledger.runs[0].id = "run-1-1".into();
    ledger.finish_run("run-1-1", false, chrono::Utc::now());
    save(&ledger);
    let out = s.run(&["factory", "runs", "demo", "run-1-1", "--json"], false, None);
    assert!(out.status.success());
    let snapshot: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(snapshot["runs"][0]["status"], "failed");
    assert_eq!(snapshot["active_count"], 0);
    fs::write(store.state_path("demo"), "hidden [").unwrap();
    check(&list, 1);
}

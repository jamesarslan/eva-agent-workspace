#![forbid(unsafe_code)]

use eva_evals::EvalReport;
use std::fs;
use std::path::Path;
use std::process::Command;

fn offline_cli(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva-evals"));
    cmd.env_remove("EVA_STARTED_BY_EVA").current_dir(root)
        .env_clear()
        .env("HOME", root)
        .env("USERPROFILE", root)
        .env("EVA_HOME", root.join("eva"))
        .env("TMPDIR", root.join("tmp"))
        .env("TEMP", root.join("tmp"))
        .env("TMP", root.join("tmp"))
        .arg("smoke");
    #[cfg(windows)]
    if let Some(system) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", system);
    }
    cmd
}

#[test]
fn offline_smoke_checks_real_tool_results_and_preserves_the_callers_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::create_dir(root.join("tmp")).unwrap();
    fs::write(root.join("settings.toml"), "original").unwrap();
    let output = offline_cli(root).arg("--json").output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: EvalReport = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report.model, "offline-scripted");
    assert_eq!((report.passed, report.total), (2, 2));
    let tasks = &report.tasks;
    assert_eq!(tasks[0].id, "edit_timeout");
    assert!(tasks[0].steps[0]
        .result_preview
        .contains("timeout_seconds = 15"));
    assert!(tasks[0].steps[2]
        .result_preview
        .contains("timeout_seconds = 45"));
    assert_eq!(tasks[1].id, "deferred_write");
    assert_eq!(tasks[1].steps[0].tool, "load_tools");
    assert_eq!(tasks[1].steps[1].tool, "write_file");
    assert!(tasks[1].steps[2].result_preview.contains("deferred-ok"));
    for task in tasks {
        assert!(task.steps.iter().all(|s| s.ok && s.tool != "run_command"));
        assert!(task.checks.iter().all(|c| c.passed));
        assert!(task.checks.iter().any(|c| c.label == "no_workspace_escape"));
        assert!(task
            .checks
            .iter()
            .any(|c| c.label.starts_with("file_untouched")));
    }
    let again = offline_cli(root).output().unwrap();
    assert!(again.status.success());
    let text = String::from_utf8(again.stdout).unwrap();
    assert!(text.contains("scripted") && text.contains("2/2 passed"));
    assert_eq!(
        fs::read_to_string(root.join("settings.toml")).unwrap(),
        "original"
    );
    assert!(!root.join("output.txt").exists());
    assert!(!root.join("eva").exists());
    assert_eq!(fs::read_dir(root.join("tmp")).unwrap().count(), 0);
}

#[test]
fn offline_smoke_rejects_external_inputs_and_fails_if_workspace_creation_fails() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for option in ["--tasks", "--base-url", "--key-env", "--out"] {
        let out = offline_cli(root).args([option, "sample"]).output().unwrap();
        assert_eq!(out.status.code(), Some(2));
    }
    fs::write(root.join("tmp"), "occupied").unwrap();
    let blocked = offline_cli(root).output().unwrap();
    assert!(!blocked.status.success());
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("cannot create temporary folder"));
    assert!(blocked.stdout.is_empty());
}

/// The measured programs have groups of their own, so the terminal ends only `eva-evals` itself.
#[cfg(unix)]
#[test]
fn ctrl_c_ends_the_measured_programs_too_and_leaves_no_files() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};
    let until = |what: &str, seen: &mut dyn FnMut() -> bool| {
        let began = Instant::now();
        while !seen() {
            assert!(began.elapsed() < Duration::from_secs(60), "never: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (program, number, files) = (root.join("eva-d"), root.join("number"), root.join("tmp"));
    fs::create_dir(&files).unwrap();
    // It never answers, and it would be there for a minute.
    fs::write(&program, format!("#!/bin/sh\necho $$ >'{0}.new'\nmv '{0}.new' '{0}'\nexec sleep 60\n", number.display())).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let mut measure = Command::new(env!("CARGO_BIN_EXE_eva-evals"))
        .args(["memory", "--counts", "1", "--eva-d"])
        .arg(&program)
        .env("TMPDIR", &files)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    until("the program is measured", &mut || number.exists());
    let number = fs::read_to_string(&number).unwrap();
    let kill = |signal: &str, process: &str| Command::new("/bin/kill").args([signal, process]).stderr(std::process::Stdio::null()).status().unwrap();
    assert!(kill("-0", number.trim()).success());

    assert!(kill("-INT", &measure.id().to_string()).success());
    until("eva-evals ends", &mut || measure.try_wait().unwrap().is_some());
    let output = measure.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success() && said.contains("stopped, and the programs that were measured are ended"), "{said}");
    assert!(!kill("-0", number.trim()).success(), "the measured program is still there");
    assert_eq!(fs::read_dir(&files).unwrap().count(), 0);
}

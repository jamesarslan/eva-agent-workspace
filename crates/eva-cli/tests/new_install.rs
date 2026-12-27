//! The level of a new install, whichever command makes the data folder.
use std::path::Path;
use std::process::Command;

fn level_after(words: &[&str], mark: Option<&str>, before: impl Fn(&Path)) -> Option<String> {
    let temp = tempfile::tempdir().unwrap();
    let (home, data) = (temp.path().join("home"), temp.path().join("home/data/eva"));
    let project = home.join("demo-repo");
    std::fs::create_dir_all(&project).unwrap();
    before(&data);
    let mut eva = Command::new(env!("CARGO_BIN_EXE_eva"));
    eva.env_remove("EVA_STARTED_BY_EVA").args(words).current_dir(&project).env_clear();
    for keep in ["PATH", "SystemRoot", "TEMP", "TMP"] {
        eva.envs(std::env::var_os(keep).map(|value| (keep, value)));
    }
    eva.env("EVA_HOME", &data).env("HOME", &home).env("USERPROFILE", &home).env("EVA_NO_FIXED_PATHS", "1");
    eva.envs(mark.map(|mark| ("EVA_STARTED_BY_EVA", mark)));
    let said = eva.output().unwrap();
    assert!(data.is_dir(), "{words:?}: {}", String::from_utf8_lossy(&said.stderr));
    eva_worklevel::read(&data).unwrap().set_at.map(|_| eva_worklevel::current_level(&data).to_string())
}

#[test]
fn a_new_install_begins_the_same_with_every_command_that_writes_first() {
    let usual = eva_worklevel::usual(Path::new("/nowhere/eva")).to_string();
    let run: &[&str] = &["run", "Say hello", "--provider", "local", "--server", "http://127.0.0.1:9/v1", "--model", "demo"];
    let lane: &[&str] = &["lanes", "add", "demo", "--url", "http://127.0.0.1:9/v1", "--model", "demo", "--save-anyway"];
    for words in [run, lane, &["judge", "off"], &["mcp", "add", "--yes", "http://127.0.0.1:9/mcp"], &["settings", "set", "model.provider", "vertex"], &["settings", "set", "web.search", "off"]] {
        assert_eq!(level_after(words, None, |_| {}), Some(usual.clone()), "{words:?}");
        let empty = |data: &Path| std::fs::create_dir_all(data).unwrap();
        assert_eq!(level_after(words, None, empty), Some(usual.clone()), "somebody made the folder for her: {words:?}");
        // One that was used before keeps what counts there, and a program of Eva chooses nothing.
        let used = |data: &Path| {
            std::fs::create_dir_all(data).unwrap();
            std::fs::write(data.join("eva.toml"), "").unwrap();
        };
        assert_eq!(level_after(words, None, used), None, "{words:?}");
    }
    assert_eq!(level_after(run, Some("1"), |_| {}), None);
}

/// The check comes before the first task when another agent sets Eva up.
#[test]
fn the_health_check_leaves_no_folder_that_makes_a_new_eva_look_used() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data/eva");
    assert!(eva_doctor::env::can_write_in(&data));
    assert!(!temp.path().join("data").exists());
    std::fs::create_dir(temp.path().join("data")).unwrap();
    assert!(eva_doctor::env::can_write_in(&data) && temp.path().join("data").is_dir() && !data.exists());
    #[cfg(unix)]
    assert!(!eva_doctor::env::can_write_in(Path::new("/dev/null/eva")));
}

fn run_in(words: &[&str], mark: Option<&str>, home: &Path, data: &Path, project: &Path) -> std::process::Output {
    let mut eva = Command::new(env!("CARGO_BIN_EXE_eva"));
    eva.env_remove("EVA_STARTED_BY_EVA").args(words).current_dir(project).env_clear();
    for keep in ["PATH", "SystemRoot", "TEMP", "TMP"] {
        eva.envs(std::env::var_os(keep).map(|value| (keep, value)));
    }
    eva.env("EVA_HOME", data).env("HOME", home).env("USERPROFILE", home).env("EVA_NO_FIXED_PATHS", "1");
    eva.envs(mark.map(|mark| ("EVA_STARTED_BY_EVA", mark)));
    eva.output().unwrap()
}

#[test]
fn a_look_as_first_command_leaves_eva_new_and_an_older_one_as_it_was() {
    // After `eva doctor` as the first command, `eva level` sees Balanced and the first command
    //    that writes records it.
    let temp = tempfile::tempdir().unwrap();
    let (home, data, project) = (temp.path().join("home"), temp.path().join("home/data/eva"), temp.path().join("home/demo-repo"));
    std::fs::create_dir_all(&project).unwrap();
    let doc = run_in(&["doctor", "data-dir"], None, &home, &data, &project);
    assert!(doc.status.success(), "doctor failed: {}", String::from_utf8_lossy(&doc.stderr));
    let shown = run_in(&["level"], None, &home, &data, &project);
    assert!(String::from_utf8_lossy(&shown.stdout).contains("Safety level: Balanced"), "{}", String::from_utf8_lossy(&shown.stdout));
    let wrote = run_in(&["settings", "set", "web.search", "off"], None, &home, &data, &project);
    assert!(wrote.status.success(), "{}", String::from_utf8_lossy(&wrote.stderr));
    assert_eq!(eva_worklevel::current_level(&data), eva_worklevel::WorkLevel::Balanced);

    // A program that Eva started gives no level.
    let temp_eva = tempfile::tempdir().unwrap();
    let (home_e, data_e, project_e) = (temp_eva.path().join("home"), temp_eva.path().join("home/data/eva"), temp_eva.path().join("home/demo-repo"));
    std::fs::create_dir_all(&project_e).unwrap();
    assert!(run_in(&["doctor", "data-dir"], None, &home_e, &data_e, &project_e).status.success());
    let _ = run_in(&["run", "Say hello", "--provider", "local", "--server", "http://127.0.0.1:9/v1", "--model", "demo"], Some("1"), &home_e, &data_e, &project_e);
    assert_eq!(eva_worklevel::read(&data_e).unwrap().set_at, None);

    // An older install with eva.db or sessions stays Safe even after doctor + settings set.
    for old in ["eva.db", "sessions"] {
        let temp4 = tempfile::tempdir().unwrap();
        let (home4, data4, project4) = (temp4.path().join("home"), temp4.path().join("home/data/eva"), temp4.path().join("home/demo-repo"));
        std::fs::create_dir_all(&project4).unwrap();
        std::fs::create_dir_all(&data4).unwrap();
        if old == "sessions" {
            std::fs::create_dir_all(data4.join(old)).unwrap();
        } else {
            std::fs::write(data4.join(old), "").unwrap();
        }
        let _ = run_in(&["doctor", "data-dir"], None, &home4, &data4, &project4);
        let _ = run_in(&["settings", "set", "web.search", "off"], None, &home4, &data4, &project4);
        assert_eq!(eva_worklevel::read(&data4).unwrap().set_at, None, "{old}");
        assert_eq!(eva_worklevel::current_level(&data4), eva_worklevel::WorkLevel::Safe, "{old}");
    }
}

#[cfg(feature = "full")]
#[test]
fn a_download_as_first_command_leaves_eva_new() {
    // `eva models get` as first command (with a plain http:// non-loopback hub, refused offline
    //    right after `prepare()` creates `<EVA_HOME>/models/...`) leaves Balanced.
    let temp = tempfile::tempdir().unwrap();
    let (home, data, project) = (temp.path().join("home"), temp.path().join("home/data/eva"), temp.path().join("home/demo-repo"));
    std::fs::create_dir_all(&project).unwrap();
    let _ = run_in(&["models", "get", "try-qwen3.5-4b", "--hub", "http://example.com"], None, &home, &data, &project);
    assert!(data.join("models").is_dir(), "models get should create models/");
    let wrote = run_in(&["settings", "set", "web.search", "off"], None, &home, &data, &project);
    assert!(wrote.status.success(), "{}", String::from_utf8_lossy(&wrote.stderr));
    assert_eq!(eva_worklevel::current_level(&data), eva_worklevel::WorkLevel::Balanced);

    // `eva engines plan` + the folders/lock that `eva engines install` creates leave Balanced.
    let temp3 = tempfile::tempdir().unwrap();
    let (home3, data3, project3) = (temp3.path().join("home"), temp3.path().join("home/data/eva"), temp3.path().join("home/demo-repo"));
    std::fs::create_dir_all(&project3).unwrap();
    let plan = run_in(&["engines", "plan"], None, &home3, &data3, &project3);
    assert!(plan.status.success(), "{}", String::from_utf8_lossy(&plan.stderr));
    std::fs::create_dir_all(data3.join("runtime/llama")).unwrap();
    std::fs::write(data3.join("engines.lock"), "").unwrap();
    let wrote3 = run_in(&["settings", "set", "web.search", "off"], None, &home3, &data3, &project3);
    assert!(wrote3.status.success(), "{}", String::from_utf8_lossy(&wrote3.stderr));
    assert_eq!(eva_worklevel::current_level(&data3), eva_worklevel::WorkLevel::Balanced);
}

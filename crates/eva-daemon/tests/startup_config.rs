use std::fs;
use std::process::Command;

#[test]
fn daemon_help_and_invalid_arguments_never_start_the_service() {
    let dir = tempfile::tempdir().unwrap();
    // Fail fast if an information request ever reaches service startup.
    fs::write(dir.path().join("eva.toml"), "[server\n").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_eva-d"))
            .current_dir(dir.path())
            .env("EVA_HOME", dir.path())
            .env("HOME", dir.path())
            .env("USERPROFILE", dir.path())
            .args(args)
            .output()
            .unwrap()
    };
    for args in [
        &["--help"][..],
        &["-h"],
        &["--home", ".", "--help"],
        &["help"],
    ] {
        let out = run(args);
        assert!(out.status.success(), "{args:?}: {out:?}");
        assert!(out.stderr.is_empty());
        let help = String::from_utf8(out.stdout).unwrap();
        assert!(help.contains("Usage: eva-d") && help.contains("evidence-check"));
    }
    let evidence = run(&["evidence-check", "--help"]);
    assert!(evidence.status.success());
    assert!(String::from_utf8(evidence.stdout).unwrap().contains("--title"));
    for args in [
        &["--bad-option"][..],
        &["--version", "extra"],
        &["typo"],
        &["--home=.", "--home", "."],
    ] {
        let out = run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {out:?}");
        assert!(!String::from_utf8(out.stderr).unwrap().contains("eva.toml"));
    }
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}

#[test]
fn daemon_version_exits_without_loading_settings_or_starting_services() {
    let dir = std::env::temp_dir().join(format!("eva-d-version-{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir(&dir).unwrap();
    // Also prevents a regression from leaving an actual listener running.
    fs::write(dir.join("eva.toml"), "[server\n").unwrap();
    for flag in ["--version", "-V"] {
        let out = Command::new(env!("CARGO_BIN_EXE_eva-d"))
            .env("EVA_HOME", &dir)
            .env("HOME", &dir)
            .env("USERPROFILE", &dir)
            .arg(flag)
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(out.stderr.is_empty());
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim(),
            format!("eva-d {}", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(dir.read_dir().unwrap().count(), 1);
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn daemon_stops_with_plain_error_and_does_not_start_on_unparseable_settings_file() {
    let dir = std::env::temp_dir().join(format!(
        "eva-d-bad-cfg-{}",
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir).expect("create temp EVA_HOME");
    let cfg_path = dir.join("eva.toml");
    fs::write(
        &cfg_path,
        "owner_name = \"Alex\"\n[server\nbind = \"127.0.0.1:0\"\n",
    )
    .expect("write broken eva.toml");

    let out = Command::new(env!("CARGO_BIN_EXE_eva-d"))
        .env("EVA_HOME", &dir)
        .output()
        .expect("spawn eva-d");

    assert!(
        !out.status.success(),
        "eva-d should exit with failure code on broken eva.toml"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(&cfg_path.display().to_string()),
        "stderr missing settings path: {stderr}"
    );
    assert!(
        stderr.contains("line 2"),
        "stderr missing line number: {stderr}"
    );
    assert!(
        stderr.contains("column "),
        "stderr missing column number: {stderr}"
    );
    assert!(
        !dir.join("eva.db").exists(),
        "eva-d must not initialize eva.db when settings file fails to parse"
    );

    let _ = fs::remove_dir_all(&dir);
}

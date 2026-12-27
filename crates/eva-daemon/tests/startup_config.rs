use std::fs;
use std::process::Command;

#[test]
fn daemon_help_and_invalid_arguments_never_start_the_service() {
    let dir = tempfile::tempdir().unwrap();
    // Fail fast if an information request ever reaches service startup.
    fs::write(dir.path().join("eva.toml"), "[server\n").unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_eva-d")).env_remove("EVA_STARTED_BY_EVA")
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
        let out = Command::new(env!("CARGO_BIN_EXE_eva-d")).env_remove("EVA_STARTED_BY_EVA")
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

    let out = Command::new(env!("CARGO_BIN_EXE_eva-d")).env_remove("EVA_STARTED_BY_EVA")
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

/// Stops the daemon when the test ends, also when it fails.
struct Running(std::process::Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn health(port: u16) -> Option<serde_json::Value> {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(std::time::Duration::from_secs(5))).ok()?;
    write!(stream, "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n").ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    serde_json::from_str(answer.split_once("\r\n\r\n")?.1).ok()
}

#[test]
fn daemon_starts_with_the_last_working_settings_and_leaves_the_broken_file_alone() {
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let settings = dir.path().join("eva.toml");
    let last_good = dir.path().join("eva.toml.last-good");
    let log = dir.path().join("log.txt");
    let working = format!(
        "[server]\nbind = \"127.0.0.1:{port}\"\n\n[routines]\nmorning_brief_enabled = false\nadc_health_monitor_enabled = false\n"
    );
    let start = || {
        let out = fs::File::create(&log).unwrap();
        Running(
            Command::new(env!("CARGO_BIN_EXE_eva-d")).env_remove("EVA_STARTED_BY_EVA")
                .current_dir(dir.path())
                .env("EVA_HOME", dir.path())
                .env("HOME", dir.path())
                .env("USERPROFILE", dir.path())
                .env("PATH", dir.path())
                .stdout(out.try_clone().unwrap())
                .stderr(out)
                .spawn()
                .unwrap(),
        )
    };
    let wait_for_health = || {
        for _ in 0..200 {
            if let Some(answer) = health(port) {
                return answer;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("eva-d did not answer: {}", fs::read_to_string(&log).unwrap_or_default());
    };

    fs::write(&settings, &working).unwrap();
    let running = start();
    assert_eq!(wait_for_health()["settings"]["state"], "ok");
    assert_eq!(fs::read_to_string(&last_good).unwrap(), working, "a good start keeps a copy");
    drop(running);

    let broken = "[server]\nbind = \"private words\n";
    fs::write(&settings, broken).unwrap();
    let running = start();
    let answer = wait_for_health();
    assert_eq!(answer["settings"]["state"], "last-good", "{answer}");
    assert!(!answer.to_string().contains("private words"), "{answer}");
    let text = fs::read_to_string(&log).unwrap();
    assert!(text.contains("line 2") && text.contains("last settings that worked"), "{text}");
    assert!(text.contains("eva doctor settings-file --fix") && !text.contains("private words"), "{text}");
    drop(running);
    assert_eq!(fs::read_to_string(&settings).unwrap(), broken);
    assert_eq!(fs::read_to_string(&last_good).unwrap(), working);

    let check = |path: &std::path::Path| {
        let out = Command::new(env!("CARGO_BIN_EXE_eva-d")).env_remove("EVA_STARTED_BY_EVA")
            .env("EVA_HOME", dir.path())
            .args([std::ffi::OsStr::new("check-settings"), path.as_os_str()])
            .output()
            .unwrap();
        (out.status.code(), serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap())
    };
    assert_eq!(check(&last_good).0, Some(0));
    let (code, answer) = check(&settings);
    assert_eq!(code, Some(1));
    assert!(answer["message"].as_str().unwrap().contains("line 2"), "{answer}");
}

/// Without the local socket too: an end in order also ends the commands that agents still run.
#[cfg(unix)]
#[test]
fn daemon_that_is_told_to_end_ends_in_order_without_its_local_socket() {
    let dir = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let settings = format!("[server]\nbind = \"127.0.0.1:{port}\"\nlocal_socket = false\n\n[routines]\nmorning_brief_enabled = false\nadc_health_monitor_enabled = false\n");
    fs::write(dir.path().join("eva.toml"), settings).unwrap();
    let mut running = Running(
        Command::new(env!("CARGO_BIN_EXE_eva-d")).env_remove("EVA_STARTED_BY_EVA")
            .current_dir(dir.path())
            .env("EVA_HOME", dir.path())
            .env("HOME", dir.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    assert!((0..200).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        health(port).is_some()
    }));
    assert!(Command::new("sh").args(["-c", "kill -s TERM $0", &running.0.id().to_string()]).status().unwrap().success());
    assert_eq!(running.0.wait().unwrap().code(), Some(0));
}

#[test]
fn daemon_shares_scratch_vault_with_cli_when_no_fixed_paths_is_set() {
    use eva_plugins::{FileVault, HostVault, Vault, VAULT_SERVICE};
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let data = dir.path().join("eva-data");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let token = "demo-token-scratch-vault-0001";
    let planted = "sk-proj-demo-0001";
    // Key saved by the CLI under EVA_NO_FIXED_PATHS=1 goes into <EVA_HOME>/run/test-vault.json.
    let cli_vault = HostVault::open_with(&data, true);
    cli_vault.put(VAULT_SERVICE, "lane:demo", planted).unwrap();
    // A key that the person let `/login` keep in the file, where there is no key store.
    FileVault::in_dir(&data).put(VAULT_SERVICE, "lane:filed", "sk-proj-demo-0003").unwrap();
    fs::write(
        data.join("eva.toml"),
        format!(
            "[server]\nbind = \"127.0.0.1:{port}\"\nlocal_socket = false\n\n\
             [routines]\nmorning_brief_enabled = false\nadc_health_monitor_enabled = false\n\n\
             [[lanes]]\nid = \"demo\"\nlabel = \"Demo\"\nkind = \"openai\"\nenabled = true\n\
             base_url = \"http://127.0.0.1:9/v1\"\nmodel = \"demo-a\"\napi_key_vault = \"lane:demo\"\n\n\
             [[lanes]]\nid = \"filed\"\nlabel = \"Filed\"\nkind = \"openai\"\nenabled = true\n\
             base_url = \"http://127.0.0.1:9/v1\"\nmodel = \"demo-c\"\napi_key_vault = \"lane:filed\"\n"
        ),
    )
    .unwrap();
    fs::write(data.join("secrets.env"), format!("EVA_API_BEARER_TOKEN={token}\n")).unwrap();
    let _running = Running(
        Command::new(env!("CARGO_BIN_EXE_eva-d"))
            .env_remove("EVA_STARTED_BY_EVA")
            .current_dir(&data)
            .env("EVA_HOME", &data)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("EVA_NO_FIXED_PATHS", "1")
            .env("EVA_API_BEARER_TOKEN", token)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    assert!((0..200).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        health(port).is_some()
    }), "eva-d did not start");

    let base = format!("http://127.0.0.1:{port}");
    // eva-d resolved the lane key that the CLI stored in the scratch file.
    let lanes: serde_json::Value = ureq::get(&format!("{base}/api/local/lanes"))
        .set("Authorization", &format!("Bearer {token}"))
        .call()
        .unwrap()
        .into_json()
        .unwrap();
    for kept in ["demo", "filed"] {
        let lane = lanes["lanes"].as_array().unwrap().iter().find(|l| l["id"] == kept).unwrap_or_else(|| panic!("no {kept} in {lanes}"));
        let detail = lane["detail"].as_str().unwrap_or("");
        assert!(!detail.contains("not set") && !detail.contains("vault"), "{lane}");
    }

    // A key saved through eva-d's provider_vault lands in the same scratch file for the CLI to read.
    let saved_key = "sk-proj-demo-0002";
    let added: serde_json::Value = ureq::post(&format!("{base}/api/local/model-router/provider"))
        .set("Authorization", &format!("Bearer {token}"))
        .set("Origin", &base)
        .set("Sec-Fetch-Site", "same-origin")
        .send_json(serde_json::json!({
            "label": "Studio",
            "provider": "openai_compat",
            "base_url": "https://api.example.com/v1",
            "model": "demo-b",
            "api_key": saved_key,
            "keyless": false,
            "reasoning_effort": "auto"
        }))
        .unwrap()
        .into_json()
        .unwrap();
    let id = added["id"].as_str().unwrap();
    assert_eq!(
        cli_vault.get(VAULT_SERVICE, &format!("lane:{id}")).unwrap().as_deref(),
        Some(saved_key),
    );
}

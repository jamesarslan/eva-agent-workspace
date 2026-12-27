#![cfg(feature = "full")]
#![forbid(unsafe_code)]

mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{accept_with_timeout, run_eva_cmd};
use serde_json::Value;

const CANARY_TOKEN: &str = "CANARY-TOKEN-DO-NOT-LEAK-7741";

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "eva-cli-truths-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create scratch dir");
        fs::create_dir_all(dir.join("home")).expect("create scratch home");
        fs::create_dir_all(dir.join("eva-home")).expect("create scratch eva-home");
        Self { path: dir }
    }

    fn home(&self) -> PathBuf {
        self.path.join("home")
    }

    fn default_data_dir(&self) -> PathBuf {
        self.home().join(".eva-runtime")
    }

    fn custom_eva_home(&self) -> PathBuf {
        self.path.join("eva-home")
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_daemon_config(data_dir: &Path, port: u16, token: &str) {
    fs::create_dir_all(data_dir).expect("create data dir");
    fs::write(
        data_dir.join("eva.toml"),
        format!("[server]\nbind = \"127.0.0.1:{port}\"\n"),
    )
    .expect("write eva.toml");
    fs::write(
        data_dir.join("secrets.env"),
        format!("EVA_API_BEARER_TOKEN={token}\n"),
    )
    .expect("write secrets.env");
}

fn unused_loopback_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    port
}

fn eva_command_with_home(args: &[&str], scratch: &ScratchDir, eva_home: Option<&Path>) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("USERPROFILE", scratch.home())
        .env("HOME", scratch.home())
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env_remove("EVA_ENDPOINT_KEY");
    match eva_home {
        Some(dir) => {
            cmd.env("EVA_HOME", dir);
        }
        None => {
            cmd.env_remove("EVA_HOME");
        }
    }
    cmd
}

fn assert_no_canary(out: &Output) {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stdout.contains(CANARY_TOKEN),
        "canary token leaked to stdout:\n{stdout}"
    );
    assert!(
        !stderr.contains(CANARY_TOKEN),
        "canary token leaked to stderr:\n{stderr}"
    );
}

#[cfg(unix)]
fn write_executable(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, body).expect("write script");
    let mut perms = fs::metadata(path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).expect("chmod +x");
}

fn write_fake_eva_d(bin_dir: &Path) {
    fs::create_dir_all(bin_dir).expect("create bin dir");
    #[cfg(unix)]
    {
        write_executable(&bin_dir.join("eva-d"), "#!/bin/sh\nexit 0\n");
    }
    #[cfg(windows)]
    {
        fs::write(bin_dir.join("eva-d.exe"), b"").expect("write fake eva-d.exe");
    }
}

struct FakeHealthDaemon {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl FakeHealthDaemon {
    fn start(version: &str, data_dir: &Path) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake daemon");
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let body = serde_json::json!({
            "service": "eva-d",
            "version": version,
            "started_at": "2026-12-04T00:00:00Z",
            "status": "ok",
            "data_dir": data_dir.display().to_string(),
        })
        .to_string();

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                let Some(mut stream) = accept_with_timeout(&listener, Duration::from_millis(100))
                else {
                    continue;
                };
                let mut req_buf = [0u8; 2048];
                let _ = stream.read(&mut req_buf);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        Self {
            port,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for FakeHealthDaemon {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn expected_start_hint(data_dir: &Path) -> String {
    if !cfg!(windows) {
        // The `eva` under test is not on the PATH, so it names itself with its whole path.
        return format!("Start her with `eva-d`, or run `{} setup` so that she starts with this computer.", env!("CARGO_BIN_EXE_eva"));
    }
    let exe = Path::new(env!("CARGO_BIN_EXE_eva"));
    let sibling = exe.with_file_name("eva-d.exe");
    let daemon = if sibling.is_file() {
        sibling.as_path()
    } else {
        Path::new("eva-d.exe")
    };
    let quote = |p: &Path| eva_machines::win_quote(&p.to_string_lossy()).unwrap();
    let prefix = format!("$env:EVA_HOME={}; ", quote(data_dir));
    format!(
        "Start her in a separate PowerShell window with `{prefix}& {}`, or run `{prefix}& {} setup` so that she starts with this computer.",
        quote(daemon), quote(exe)
    )
}

#[test]
fn not_answering_hint_without_unit_covers_home_and_path_variants() {
    let scratch = ScratchDir::new("hint-no-unit");
    let unused_port = unused_loopback_port();
    let default_dir = scratch.default_data_dir();
    let custom_dir = scratch.custom_eva_home();
    write_daemon_config(&default_dir, unused_port, CANARY_TOKEN);
    write_daemon_config(&custom_dir, unused_port, CANARY_TOKEN);

    let with_eva_d_bin = scratch.path.join("bin-with-eva-d");
    write_fake_eva_d(&with_eva_d_bin);
    let empty_bin = scratch.path.join("bin-empty");
    fs::create_dir_all(&empty_bin).unwrap();

    let hint = expected_start_hint(&default_dir);
    // 1. Default home + eva-d on PATH
    let mut cmd = eva_command_with_home(&["routines"], &scratch, None);
    cmd.env("PATH", &with_eva_d_bin);
    let out = run_eva_cmd(&mut cmd);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    assert_eq!(
        stderr,
        format!("Eva is not running at http://127.0.0.1:{unused_port}. {hint}")
    );

    // 2. Non-default EVA_HOME + eva-d on PATH
    let mut cmd = eva_command_with_home(&["routines"], &scratch, Some(&custom_dir));
    cmd.env("PATH", &with_eva_d_bin);
    let out = run_eva_cmd(&mut cmd);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if cfg!(windows) {
        assert!(
            stderr.ends_with(&expected_start_hint(&custom_dir)),
            "{stderr}"
        );
    } else {
        assert!(
            stderr.contains("EVA_HOME=") && stderr.contains(&custom_dir.display().to_string()),
            "expected EVA_HOME prefix in stderr:\n{stderr}"
        );
        assert!(
            stderr.contains("eva-d`"),
            "expected bare eva-d on PATH:\n{stderr}"
        );
        assert!(
            stderr.ends_with(&format!("or run `EVA_HOME={} {} setup` so that she starts with this computer.", custom_dir.display(), env!("CARGO_BIN_EXE_eva"))),
            "stderr:\n{stderr}"
        );
    }

    // 3. Non-default EVA_HOME + eva-d NOT on PATH
    let mut cmd = eva_command_with_home(&["routines"], &scratch, Some(&custom_dir));
    cmd.env("PATH", &empty_bin);
    let out = run_eva_cmd(&mut cmd);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if cfg!(windows) {
        assert!(
            stderr.ends_with(&expected_start_hint(&custom_dir)),
            "{stderr}"
        );
    } else {
        assert!(
            stderr.contains("EVA_HOME=") && stderr.contains(&custom_dir.display().to_string()),
            "expected EVA_HOME prefix in stderr:\n{stderr}"
        );
        assert!(
            stderr.ends_with(&format!("or run `EVA_HOME={} {} setup` so that she starts with this computer.", custom_dir.display(), env!("CARGO_BIN_EXE_eva"))),
            "stderr:\n{stderr}"
        );
    }
    // When eva-d exists as a sibling of the test eva binary, its full path must be printed.
    if let Some(sibling) = Path::new(env!("CARGO_BIN_EXE_eva"))
        .parent()
        .map(|p| p.join(if cfg!(windows) { "eva-d.exe" } else { "eva-d" }))
        .filter(|p| p.is_file())
    {
        assert!(
            stderr.contains(&if cfg!(windows) {
                eva_machines::win_quote(&sibling.to_string_lossy()).unwrap()
            } else {
                sibling.display().to_string()
            }),
            "expected full eva-d path {} when not on PATH:\n{stderr}",
            sibling.display()
        );
    }

    // 4. `eva open` uses the same hint helper.
    let mut open_cmd = eva_command_with_home(&["open"], &scratch, None);
    open_cmd.env("PATH", &with_eva_d_bin);
    let open_out = run_eva_cmd(&mut open_cmd);
    assert!(!open_out.status.success());
    let open_err = String::from_utf8_lossy(&open_out.stderr).trim().to_string();
    assert_eq!(
        open_err,
        format!("Eva is not running at http://127.0.0.1:{unused_port}/app/. {hint}")
    );
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn not_answering_hint_with_registered_unit_keeps_eva_service_start() {
    let scratch = ScratchDir::new("hint-with-unit");
    let unused_port = unused_loopback_port();
    let default_dir = scratch.default_data_dir();
    write_daemon_config(&default_dir, unused_port, CANARY_TOKEN);

    #[cfg(target_os = "linux")]
    {
        let unit_path = eva_setup::systemd_unit_path(&scratch.home());
        fs::create_dir_all(unit_path.parent().unwrap()).unwrap();
        let content =
            eva_setup::render_systemd_unit(Path::new("/usr/local/bin/eva-d"), &default_dir);
        fs::write(&unit_path, content).unwrap();
    }
    #[cfg(target_os = "macos")]
    {
        let plist_path = eva_setup::launchd_plist_path(&scratch.home());
        fs::create_dir_all(plist_path.parent().unwrap()).unwrap();
        let content =
            eva_setup::render_launchd_plist(Path::new("/usr/local/bin/eva-d"), &default_dir);
        fs::write(&plist_path, content).unwrap();
    }

    let mut cmd = eva_command_with_home(&["routines"], &scratch, None);
    let out = run_eva_cmd(&mut cmd);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    assert_eq!(
        stderr,
        format!(
            "Eva is not running at http://127.0.0.1:{unused_port}. Start her with `{} service start`.",
            env!("CARGO_BIN_EXE_eva")
        )
    );
}

#[test]
fn service_start_without_unit_explains_manual_start_and_setup() {
    let scratch = ScratchDir::new("service-start-no-unit");
    let unused_port = unused_loopback_port();
    let default_dir = scratch.default_data_dir();
    write_daemon_config(&default_dir, unused_port, CANARY_TOKEN);

    let with_eva_d_bin = scratch.path.join("bin-with-eva-d");
    write_fake_eva_d(&with_eva_d_bin);

    let mut cmd = eva_command_with_home(&["service", "start"], &scratch, None);
    cmd.env("PATH", &with_eva_d_bin);
    let out = run_eva_cmd(&mut cmd);
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let hint = expected_start_hint(&default_dir);
    let expected_msg = format!("This Eva was not set up to start with the computer. {hint}");
    assert_eq!(stderr, expected_msg);

    let mut json_cmd = eva_command_with_home(&["service", "start", "--json"], &scratch, None);
    json_cmd.env("PATH", &with_eva_d_bin);
    let json_out = run_eva_cmd(&mut json_cmd);
    assert!(!json_out.status.success());
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid error JSON");
    assert_eq!(doc["error"], expected_msg);
}

#[test]
fn service_status_compares_daemon_version_against_cli_plain_and_json() {
    let cli_ver = env!("CARGO_PKG_VERSION");

    // 1. Equal version -> no mismatch line, version_mismatch: false
    {
        let scratch = ScratchDir::new("status-ver-eq");
        let daemon = FakeHealthDaemon::start(cli_ver, &scratch.custom_eva_home());
        write_daemon_config(&scratch.custom_eva_home(), daemon.port, CANARY_TOKEN);

        let out = run_eva_cmd(&mut eva_command_with_home(
            &["service", "status"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(out.status.success());
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(&format!("Version:        {cli_ver} (eva {cli_ver})")),
            "stdout:\n{stdout}"
        );
        assert!(!stdout.contains("is older"), "stdout:\n{stdout}");
        assert!(!stdout.contains("is newer"), "stdout:\n{stdout}");
        assert!(!stdout.contains("restart the daemon"), "stdout:\n{stdout}");

        let json_out = run_eva_cmd(&mut eva_command_with_home(
            &["service", "status", "--json"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(json_out.status.success());
        let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid status JSON");
        assert_eq!(doc["version"], cli_ver);
        assert_eq!(doc["cli_version"], cli_ver);
        assert_eq!(doc["version_mismatch"], false);
    }

    // 2. Older daemon -> prints older line, version_mismatch: true
    {
        let scratch = ScratchDir::new("status-ver-old");
        let daemon = FakeHealthDaemon::start("0.1.0", &scratch.custom_eva_home());
        write_daemon_config(&scratch.custom_eva_home(), daemon.port, CANARY_TOKEN);

        let out = run_eva_cmd(&mut eva_command_with_home(
            &["service", "status"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(out.status.success());
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(&format!("Version:        0.1.0 (eva {cli_ver})")),
            "stdout:\n{stdout}"
        );
        assert!(
            stdout.contains("The daemon is older than this command; restart the daemon after an update to fix it."),
            "stdout:\n{stdout}"
        );

        let json_out = run_eva_cmd(&mut eva_command_with_home(
            &["service", "status", "--json"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(json_out.status.success());
        let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid status JSON");
        assert_eq!(doc["version"], "0.1.0");
        assert_eq!(doc["cli_version"], cli_ver);
        assert_eq!(doc["version_mismatch"], true);
    }

    // 3. Newer daemon -> prints newer line, version_mismatch: true
    {
        let scratch = ScratchDir::new("status-ver-new");
        let daemon = FakeHealthDaemon::start("99.0.0", &scratch.custom_eva_home());
        write_daemon_config(&scratch.custom_eva_home(), daemon.port, CANARY_TOKEN);

        let out = run_eva_cmd(&mut eva_command_with_home(
            &["service", "status"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(out.status.success());
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(&format!("Version:        99.0.0 (eva {cli_ver})")),
            "stdout:\n{stdout}"
        );
        assert!(
            stdout.contains("The daemon is newer than this command; restart the daemon after an update to fix it."),
            "stdout:\n{stdout}"
        );

        let json_out = run_eva_cmd(&mut eva_command_with_home(
            &["service", "status", "--json"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(json_out.status.success());
        let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid status JSON");
        assert_eq!(doc["version"], "99.0.0");
        assert_eq!(doc["cli_version"], cli_ver);
        assert_eq!(doc["version_mismatch"], true);
    }
}

#[test]
fn version_command_with_and_without_daemon_plain_and_json() {
    let cli_ver = env!("CARGO_PKG_VERSION");

    // 1. Without a running daemon
    {
        let scratch = ScratchDir::new("version-no-daemon");
        let unused_port = unused_loopback_port();
        write_daemon_config(&scratch.custom_eva_home(), unused_port, CANARY_TOKEN);

        let flag_out = run_eva_cmd(&mut eva_command_with_home(
            &["--version"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(flag_out.status.success());
        let flag_line = String::from_utf8_lossy(&flag_out.stdout).trim().to_string();
        assert_eq!(flag_line, format!("eva {cli_ver}"));

        let plain = run_eva_cmd(&mut eva_command_with_home(
            &["version"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(plain.status.success());
        assert_eq!(String::from_utf8_lossy(&plain.stdout).trim(), flag_line);

        let json_out = run_eva_cmd(&mut eva_command_with_home(
            &["version", "--json"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(json_out.status.success());
        let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid version JSON");
        assert_eq!(doc["name"], "eva");
        assert_eq!(doc["version"], cli_ver);
        assert_eq!(doc["home"], scratch.custom_eva_home().display().to_string());
        assert_eq!(doc["daemon_running"], false);
        assert!(doc.get("daemon_version").is_none());
    }

    // 2. With a stand-in daemon answering
    {
        let scratch = ScratchDir::new("version-with-daemon");
        let daemon = FakeHealthDaemon::start("0.9.9", &scratch.custom_eva_home());
        write_daemon_config(&scratch.custom_eva_home(), daemon.port, CANARY_TOKEN);

        let plain = run_eva_cmd(&mut eva_command_with_home(
            &["version"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(plain.status.success());
        let stdout = String::from_utf8_lossy(&plain.stdout);
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(
            lines,
            vec![
                format!("eva {cli_ver}"),
                "eva-d 0.9.9".to_string(),
                format!("Home: {}", scratch.custom_eva_home().display()),
            ]
        );

        let json_out = run_eva_cmd(&mut eva_command_with_home(
            &["version", "--json"],
            &scratch,
            Some(&scratch.custom_eva_home()),
        ));
        assert!(json_out.status.success());
        let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid version JSON");
        assert_eq!(doc["name"], "eva");
        assert_eq!(doc["version"], cli_ver);
        assert_eq!(doc["home"], scratch.custom_eva_home().display().to_string());
        assert_eq!(doc["daemon_running"], true);
        assert_eq!(doc["daemon_version"], "0.9.9");
    }
}

#[test]
fn setup_token_copy_with_and_without_clipboard_never_leaks_canary() {
    let scratch = ScratchDir::new("token-copy-canary");
    let data_dir = scratch.custom_eva_home();
    let token_path = data_dir.join("secrets.env");
    fs::write(&token_path, format!("EVA_API_BEARER_TOKEN={CANARY_TOKEN}\n")).unwrap();

    // 1. With a stand-in clipboard program on PATH
    let clip_bin = scratch.path.join("clip-bin");
    let captured = scratch.path.join("captured-clipboard.txt");
    let fake_clip = common::install_fake_clipboard(&clip_bin, &captured);
    let expected_tool = fake_clip.tool_name;

    let mut ok_cmd = eva_command_with_home(&["setup", "token", "--copy"], &scratch, Some(&data_dir));
    ok_cmd.env("PATH", &clip_bin);
    let ok_out = run_eva_cmd(&mut ok_cmd);
    assert!(
        ok_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
    assert_no_canary(&ok_out);
    assert_eq!(fs::read_to_string(&fake_clip.capture_path).unwrap().trim(), CANARY_TOKEN);
    let ok_stdout = String::from_utf8_lossy(&ok_out.stdout);
    assert!(ok_stdout.contains(expected_tool), "stdout:\n{ok_stdout}");

    // 2. Without any clipboard program on PATH (plain)
    let empty_bin = scratch.path.join("empty-bin");
    fs::create_dir_all(&empty_bin).unwrap();

    let mut miss_cmd =
        eva_command_with_home(&["setup", "token", "--copy"], &scratch, Some(&data_dir));
    miss_cmd.env("PATH", &empty_bin);
    let miss_out = run_eva_cmd(&mut miss_cmd);
    assert!(!miss_out.status.success());
    assert_no_canary(&miss_out);
    let miss_err = String::from_utf8_lossy(&miss_out.stderr);
    assert!(
        miss_err.contains("No clipboard tool found on this computer"),
        "stderr:\n{miss_err}"
    );
    assert!(
        miss_err.contains(&token_path.display().to_string()),
        "stderr must name secrets.env:\n{miss_err}"
    );
    assert!(
        miss_err.contains("was not printed"),
        "stderr:\n{miss_err}"
    );

    // 3. Without any clipboard program on PATH (--json)
    let mut miss_json_cmd = eva_command_with_home(
        &["setup", "token", "--copy", "--json"],
        &scratch,
        Some(&data_dir),
    );
    miss_json_cmd.env("PATH", &empty_bin);
    let miss_json_out = run_eva_cmd(&mut miss_json_cmd);
    assert!(!miss_json_out.status.success());
    assert_no_canary(&miss_json_out);
    let doc: Value = serde_json::from_slice(&miss_json_out.stdout).expect("valid error JSON");
    let err_msg = doc["error"].as_str().expect("error string");
    assert!(err_msg.contains("No clipboard tool found on this computer"));
    assert!(err_msg.contains(&token_path.display().to_string()));
}

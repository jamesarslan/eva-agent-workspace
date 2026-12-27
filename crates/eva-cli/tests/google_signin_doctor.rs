#![forbid(unsafe_code)]

#[cfg(unix)]
mod common;

#[cfg(unix)]
use common::run_eva_cmd;
#[cfg(unix)]
use serde_json::Value;
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::process::Command;

#[cfg(unix)]
fn write_fake_gcloud(dir: &Path, body: &str) {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join("gcloud");
    fs::write(&path, body).unwrap();
    let mut perms = fs::metadata(&path).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&path, perms).unwrap();
}

#[cfg(unix)]
#[test]
fn doctor_fails_when_first_model_needs_expired_google_sign_in_without_key() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let eva_home = dir.path().join("eva-home");
    let bin = dir.path().join("bin");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&eva_home).unwrap();
    write_fake_gcloud(
        &bin,
        "#!/bin/sh\necho \"ERROR: (gcloud.auth.application-default.print-access-token) There was a problem refreshing your current auth tokens: ('invalid_grant: Token has been expired or revoked.')\" >&2\nexit 1\n",
    );
    fs::write(
        eva_home.join("eva.toml"),
        r#"
[[lanes]]
id = "vertex-adc"
label = "Gemini 4 Neon"
kind = "vertex"
enabled = true
project_id = "demo-project"
location = "global"
model = "gemini-4-neon"
"#,
    )
    .unwrap();

    let path_env = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.env_remove("EVA_STARTED_BY_EVA")
        .args(["doctor", "google-signin", "--json"])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("EVA_HOME", &eva_home)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env("PATH", &path_env)
        .env_remove("GOOGLE_APPLICATION_CREDENTIALS")
        .env_remove("GOOGLE_CLOUD_PROJECT");
    let out = run_eva_cmd(&mut cmd);
    assert!(
        !out.status.success(),
        "doctor must fail when the first model cannot work; stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    let body: Value = serde_json::from_slice(&out.stdout).expect("doctor json");
    let row = body["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "google-signin")
        .expect("google-signin row");
    assert_eq!(row["status"], "fail", "row: {row}");
    assert!(
        row["detail"]
            .as_str()
            .unwrap_or("")
            .contains("Gemini 4 Neon, the model that answers first, cannot work."),
        "detail: {}",
        row["detail"]
    );
    assert_eq!(body["counts"]["fail"], 1);
}

#[cfg(unix)]
#[test]
fn doctor_stays_warn_when_api_key_stands_in_or_probe_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let eva_home = dir.path().join("eva-home");
    let bin = dir.path().join("bin");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&eva_home).unwrap();
    write_fake_gcloud(
        &bin,
        "#!/bin/sh\necho \"invalid_grant: Token has been expired or revoked.\" >&2\nexit 1\n",
    );
    fs::write(
        eva_home.join("eva.toml"),
        r#"
[[lanes]]
id = "vertex-adc"
label = "Gemini 4 Neon"
kind = "vertex"
enabled = true
project_id = "demo-project"
location = "global"
model = "gemini-4-neon"

[[lanes]]
id = "vertex-key"
label = "Gemini 4 Neon Key"
kind = "vertex"
enabled = true
location = "global"
model = "gemini-4-neon"
api_key_env = "DEMO_VERTEX_KEY"
"#,
    )
    .unwrap();

    let path_env = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.env_remove("EVA_STARTED_BY_EVA")
        .args(["doctor", "google-signin", "--json"])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("EVA_HOME", &eva_home)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env("PATH", &path_env)
        .env("DEMO_VERTEX_KEY", "demo-key-present")
        .env_remove("GOOGLE_APPLICATION_CREDENTIALS")
        .env_remove("GOOGLE_CLOUD_PROJECT");
    let out = run_eva_cmd(&mut cmd);
    assert!(out.status.success(), "stdout={}", String::from_utf8_lossy(&out.stdout));
    let body: Value = serde_json::from_slice(&out.stdout).expect("doctor json");
    let row = body["checks"].as_array().unwrap().iter().find(|r| r["id"] == "google-signin").unwrap();
    assert_eq!(row["status"], "warn", "row: {row}");
    assert_eq!(body["counts"]["fail"], 0);
}

#[cfg(unix)]
#[test]
fn eva_run_falls_back_to_same_model_api_key_and_respects_project_asked() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else { return false };
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        let _ = reader.read_line(&mut line);
        let mut saw_key = false;
        let mut content_len = 0usize;
        loop {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':') {
                let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
                if k == "content-length" {
                    content_len = v.parse().unwrap_or(0);
                }
                if k == "x-goog-api-key" && v == "demo-cli-key" {
                    saw_key = true;
                }
            }
        }
        if content_len > 0 {
            let mut body = vec![0u8; content_len];
            let _ = reader.read_exact(&mut body);
        }
        let chunk = serde_json::json!({
            "candidates": [{
                "content": { "role": "model", "parts": [{ "text": "CLI answered by key." }] },
                "finishReason": "STOP"
            }]
        });
        let body = format!("data: {chunk}\n\n");
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(resp.as_bytes());
        saw_key
    });

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let eva_home = dir.path().join("eva-home");
    let ws = dir.path().join("ws");
    let bin = dir.path().join("bin");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&eva_home).unwrap();
    fs::create_dir_all(&ws).unwrap();
    write_fake_gcloud(
        &bin,
        "#!/bin/sh\necho \"invalid_grant: Token has been expired or revoked.\" >&2\nexit 1\n",
    );
    fs::write(
        eva_home.join("eva.toml"),
        r#"
[[lanes]]
id = "vertex-adc"
label = "Gemini 4 Neon"
kind = "vertex"
enabled = true
project_id = "demo-project"
location = "global"
model = "gemini-4-neon"

[[lanes]]
id = "vertex-key"
label = "Gemini 4 Neon Key"
kind = "vertex"
enabled = true
location = "global"
model = "gemini-4-neon"
api_key_env = "DEMO_VERTEX_KEY"
"#,
    )
    .unwrap();
    let path_env = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.env_remove("EVA_STARTED_BY_EVA")
        .args(["run", "--workspace", ws.to_str().unwrap(), "--lane", "vertex-adc", "Say hello"])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("EVA_HOME", &eva_home)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env("PATH", &path_env)
        .env("DEMO_VERTEX_KEY", "demo-cli-key")
        .env("EVA_VERTEX_BASE_URL", &url)
        .env_remove("GOOGLE_APPLICATION_CREDENTIALS")
        .env_remove("GOOGLE_CLOUD_PROJECT")
        .env_remove("EVA_VERTEX_RELAY_KEY");
    let out = run_eva_cmd(&mut cmd);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "eva run should succeed via API key; stdout={stdout} stderr={stderr}");
    assert!(stdout.contains("CLI answered by key."), "stdout={stdout}");
    assert!(
        stderr.contains("The Google sign-in ran out, so your API key answers.")
            || stdout.contains("The Google sign-in ran out, so your API key answers."),
        "must show the one-line notice; stdout={stdout} stderr={stderr}"
    );
    assert!(server.join().unwrap(), "stand-in server should have received x-goog-api-key");

    // Passing --project explicitly keeps that project binding: must NOT fall back to API key.
    let mut asked = Command::new(env!("CARGO_BIN_EXE_eva"));
    asked
        .env_remove("EVA_STARTED_BY_EVA")
        .args([
            "run",
            "--workspace",
            ws.to_str().unwrap(),
            "--provider",
            "vertex",
            "--project",
            "demo-project",
            "--model",
            "gemini-4-neon",
            "Say hello",
        ])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("EVA_HOME", &eva_home)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env("PATH", &path_env)
        .env("DEMO_VERTEX_KEY", "demo-cli-key")
        .env("EVA_VERTEX_BASE_URL", &url)
        .env_remove("GOOGLE_APPLICATION_CREDENTIALS")
        .env_remove("GOOGLE_CLOUD_PROJECT")
        .env_remove("EVA_VERTEX_RELAY_KEY");
    let asked_out = run_eva_cmd(&mut asked);
    assert!(
        !asked_out.status.success(),
        "--project must stay binding and not switch to an API key; stdout={}",
        String::from_utf8_lossy(&asked_out.stdout)
    );
}

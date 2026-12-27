//! End-to-end CLI tests for Google Vertex AI `api_key_file` and `credentials_file`:
//! path with `~` and spaces, Windows path, wrong file, file gone later, key first,
//! dead sign-in with a key beside it, doctor offer, and zero secret content in logs/errors/`--json`.

mod common;

use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

fn eva(home: &Path, data: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.env("HOME", home)
        .env("USERPROFILE", home)
        .env("APPDATA", home.join("roaming"))
        .env("LOCALAPPDATA", home.join("local"))
        .env("EVA_HOME", data)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env_remove("EVA_STARTED_BY_EVA")
        .env_remove("GOOGLE_APPLICATION_CREDENTIALS")
        .env_remove("CLOUDSDK_CONFIG")
        .env_remove("CLOUDSDK_CORE_PROJECT")
        .env_remove("GOOGLE_CLOUD_PROJECT")
        .env_remove("GOOGLE_API_KEY")
        .env_remove("GEMINI_API_KEY");
    cmd
}

/// Start a made-up loopback Google Vertex AI server that accepts `expected_key` (in `x-goog-api-key`)
/// or `expected_bearer` (in `Authorization: Bearer ...`) and returns a minimal SSE reply.
fn start_fake_google(
    expected_key: Option<String>,
    expected_bearer: Option<String>,
    reply_text: &str,
    requests: usize,
) -> (String, Arc<Mutex<Vec<String>>>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake google");
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_bg = Arc::clone(&seen);
    let reply = reply_text.to_string();
    let handle = thread::spawn(move || {
        for _ in 0..requests {
            let mut stream = common::accept_with_timeout(&listener, common::DEFAULT_ACCEPT_TIMEOUT)
                .expect("no request to the simulated service");
            let req = common::read_http_request(&mut stream);
            seen_bg.lock().unwrap().push(req.clone());
            let low = req.to_ascii_lowercase();
            let key_ok = expected_key
                .as_ref()
                .is_some_and(|k| low.contains(&format!("x-goog-api-key: {}", k.to_ascii_lowercase())));
            let bearer_ok = expected_bearer
                .as_ref()
                .is_some_and(|t| low.contains(&format!("authorization: bearer {}", t.to_ascii_lowercase())));
            if key_ok || bearer_ok {
                let body = format!(
                    "data: {{\"candidates\":[{{\"content\":{{\"role\":\"model\",\"parts\":[{{\"text\":\"{reply}\"}}]}},\"finishReason\":\"STOP\"}}]}}\n\n"
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            } else {
                let body = r#"{"error":{"code":401,"message":"API key not valid."}}"#;
                let resp = format!(
                    "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });
    (base_url, seen, handle)
}

#[cfg(unix)]
fn write_script(path: &Path, content: &str) {
    let mut shell = Command::new("sh");
    shell
        .args(["-c", "cat >\"$1\" && chmod 755 \"$1\"", "sh"])
        .arg(path)
        .stdin(std::process::Stdio::piped());
    let mut child = shell.spawn().unwrap();
    child.stdin.take().unwrap().write_all(content.as_bytes()).unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn lanes_add_key_file_with_tilde_spaces_warns_if_open_never_leaks_and_fails_when_gone_later() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("eva-data");
    let project = tmp.path().join("demo-repo");
    let key_dir = home.join("my keys");
    fs::create_dir_all(&key_dir).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&project).unwrap();

    let secret = "made-up-vertex-api-key-tilde-spaces-998877";
    let key_file = key_dir.join("vertex key.txt");
    fs::write(&key_file, format!("{secret}\n")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&key_file, fs::Permissions::from_mode(0o644)).unwrap();
    }

    // 2 requests: 1 for `eva lanes add` live check + 1 for `eva run` while file exists.
    let (base_url, seen, srv) = start_fake_google(Some(secret.into()), None, "hello-from-key-file", 2);

    // 1. Add with `~` and spaces in path, requesting `--json`.
    let add = eva(&home, &data)
        .args(["--json", "lanes", "add", "gemini", "--service", "vertex", "--key-file", "~/my keys/vertex key.txt"])
        .env("EVA_VERTEX_BASE_URL", &base_url)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&add.stdout);
    let stderr = String::from_utf8_lossy(&add.stderr);
    assert!(add.status.success(), "add failed:\nstdout={stdout}\nstderr={stderr}");
    assert!(!stdout.contains(secret) && !stderr.contains(secret), "secret leaked in add output");
    #[cfg(unix)]
    assert!(stdout.contains("0644"), "expected open-mode warning in JSON: {stdout}");

    // `eva.toml` keeps only the path, never the key.
    let toml_text = fs::read_to_string(data.join("eva.toml")).unwrap();
    assert!(toml_text.contains("api_key_file = \"~/my keys/vertex key.txt\""), "{toml_text}");
    assert!(!toml_text.contains(secret), "secret copied to eva.toml:\n{toml_text}");

    // `eva lanes list --json` never contains the key.
    let list = eva(&home, &data)
        .args(["--json", "lanes", "list"])
        .output()
        .unwrap();
    let list_out = String::from_utf8_lossy(&list.stdout);
    assert!(list.status.success() && list_out.contains("key_file") && !list_out.contains(secret), "{list_out}");

    // 2. `eva run` works with the key file.
    let run_ok = eva(&home, &data)
        .args(["run", "--model", "gemini-4-neon", "--workspace", project.to_str().unwrap(), "say hi"])
        .env("EVA_VERTEX_BASE_URL", &base_url)
        .output()
        .unwrap();
    let run_out = String::from_utf8_lossy(&run_ok.stdout);
    let run_err = String::from_utf8_lossy(&run_ok.stderr);
    assert!(run_ok.status.success() && run_out.contains("hello-from-key-file"), "run failed:\nout={run_out}\nerr={run_err}");
    assert!(!run_out.contains(secret) && !run_err.contains(secret));

    srv.join().unwrap();
    assert_eq!(seen.lock().unwrap().len(), 2);

    // 3. File gone later -> `eva run` fails cleanly without leaking the secret.
    fs::remove_file(&key_file).unwrap();
    let run_gone = eva(&home, &data)
        .args(["run", "--model", "gemini-4-neon", "--workspace", project.to_str().unwrap(), "say hi"])
        .env("EVA_VERTEX_BASE_URL", &base_url)
        .output()
        .unwrap();
    let gone_out = String::from_utf8_lossy(&run_gone.stdout);
    let gone_err = String::from_utf8_lossy(&run_gone.stderr);
    assert!(!run_gone.status.success(), "expected failure after key file removed");
    assert!(gone_err.contains("not found") && !gone_err.contains(secret) && !gone_out.contains(secret), "err={gone_err}");
}

#[test]
fn wrong_file_and_windows_path_rejected_without_leaking_content() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("eva-data");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data).unwrap();

    let leaked_candidate = "super-secret-multi-line-key-445566";
    let multi = tmp.path().join("multi.txt");
    fs::write(&multi, format!("{leaked_candidate}\nsecond-secret-line\n")).unwrap();

    let res = eva(&home, &data)
        .args(["--json", "lanes", "add", "bad", "--service", "vertex", "--key-file", multi.to_str().unwrap(), "--no-check"])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&res.stdout);
    let err = String::from_utf8_lossy(&res.stderr);
    assert!(!res.status.success());
    assert!(!out.contains(leaked_candidate) && !err.contains(leaked_candidate), "out={out}\nerr={err}");

    // Wrong JSON type for --credentials-file.
    let bad_json = tmp.path().join("bad-sa.json");
    fs::write(&bad_json, format!(r#"{{"type":"authorized_user","refresh_token":"{leaked_candidate}"}}"#)).unwrap();
    let res = eva(&home, &data)
        .args(["--json", "lanes", "add", "bad-sa", "--service", "vertex", "--credentials-file", bad_json.to_str().unwrap(), "--no-check"])
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&res.stdout);
    let err = String::from_utf8_lossy(&res.stderr);
    assert!(!res.status.success() && out.contains("service_account") && !out.contains(leaked_candidate) && !err.contains(leaked_candidate));

    // Windows path string handled cleanly (reports missing file on non-Windows without panicking).
    let res = eva(&home, &data)
        .args(["lanes", "add", "win", "--service", "vertex", "--key-file", r"C:\Users\user\my keys\vertex.key", "--no-check"])
        .output()
        .unwrap();
    assert!(!res.status.success());
    assert!(String::from_utf8_lossy(&res.stderr).contains("not found"));
}

#[cfg(unix)]
#[test]
fn key_goes_first_even_beside_dead_google_sign_in() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("eva-data");
    let project = tmp.path().join("demo-repo");
    let bin_dir = tmp.path().join("bin");
    let adc_dir = home.join(".config").join("gcloud");
    for d in [&home, &data, &project, &bin_dir, &adc_dir] {
        fs::create_dir_all(d).unwrap();
    }

    // Plant a dead ADC sign-in file AND a fake `gcloud` that always fails with invalid_grant.
    fs::write(adc_dir.join("application_default_credentials.json"), r#"{"type":"authorized_user"}"#).unwrap();
    write_script(&bin_dir.join("gcloud"), "#!/bin/sh\necho 'invalid_grant: Token has been expired or revoked.' >&2\nexit 1\n");

    // Put the dead ADC lane FIRST in eva.toml and the key-file lane SECOND.
    let secret = "made-up-winning-key-beside-dead-adc-31415";
    let key_file = tmp.path().join("outside-home-key.txt");
    fs::write(&key_file, format!("{secret}\n")).unwrap();
    fs::write(
        data.join("eva.toml"),
        format!(
            "[[lanes]]\nid = \"dead-adc\"\nkind = \"vertex\"\nproject_id = \"demo-proj\"\nmodel = \"gemini-4-neon\"\n\n\
             [[lanes]]\nid = \"live-key\"\nkind = \"vertex\"\nmodel = \"gemini-4-neon\"\napi_key_file = {}\n",
            toml::Value::String(key_file.to_string_lossy().to_string())
        ),
    )
    .unwrap();

    let (base_url, _seen, srv) = start_fake_google(Some(secret.into()), None, "key-beat-dead-signin", 1);
    let path_env = std::env::join_paths(std::iter::once(bin_dir.clone()).chain(std::env::split_paths(&common::system_path()))).unwrap();
    let run = eva(&home, &data)
        .args(["run", "--model", "gemini-4-neon", "--workspace", project.to_str().unwrap(), "hello"])
        .env("PATH", &path_env)
        .env("EVA_VERTEX_BASE_URL", &base_url)
        .output()
        .unwrap();
    srv.join().unwrap();
    let out = String::from_utf8_lossy(&run.stdout);
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success() && out.contains("key-beat-dead-signin"), "dead sign-in won!\nout={out}\nerr={err}");
    assert!(!out.contains(secret) && !err.contains(secret));
}

#[cfg(unix)]
#[test]
fn service_account_credentials_file_and_doctor_offer_work_end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("eva-data");
    let project = tmp.path().join("demo-repo");
    let bin_dir = tmp.path().join("bin");
    for d in [&home, &data, &project, &bin_dir] {
        fs::create_dir_all(d).unwrap();
    }

    let sa_secret = "sample-account-value-for-cli-setup-must-never-appear";
    let sa_file = tmp.path().join("outside service account.json");
    fs::write(
        &sa_file,
        format!(r#"{{"type":"service_account","project_id":"demo-sa-proj","private_key":"{sa_secret}"}}"#),
    )
    .unwrap();

    // 1. Missing gcloud with --credentials-file says so and names API key as the other way.
    let no_gcloud = eva(&home, &data)
        .args(["lanes", "add", "sa", "--service", "vertex", "--credentials-file", sa_file.to_str().unwrap()])
        .env("PATH", &bin_dir)
        .output()
        .unwrap();
    let no_gcloud_err = String::from_utf8_lossy(&no_gcloud.stderr);
    assert!(!no_gcloud.status.success() && no_gcloud_err.contains("API key") && !no_gcloud_err.contains(sa_secret), "{no_gcloud_err}");

    // 2. Fake gcloud that checks GOOGLE_APPLICATION_CREDENTIALS and returns a made-up token;
    // when GOOGLE_APPLICATION_CREDENTIALS is NOT set it reports invalid_grant (expired sign-in).
    let bearer = "made-up-sa-bearer-token-27182";
    write_script(
        &bin_dir.join("gcloud"),
        &format!(
            "#!/bin/sh\nif [ -n \"$GOOGLE_APPLICATION_CREDENTIALS\" ] && [ -f \"$GOOGLE_APPLICATION_CREDENTIALS\" ]; then\n  echo '{bearer}'\n  exit 0\nfi\necho 'invalid_grant: expired' >&2\nexit 1\n"
        ),
    );
    let path_env = std::env::join_paths(std::iter::once(bin_dir.clone()).chain(std::env::split_paths(&common::system_path()))).unwrap();

    let add_sa = eva(&home, &data)
        .args(["--json", "lanes", "add", "sa", "--service", "vertex", "--credentials-file", sa_file.to_str().unwrap()])
        .env("PATH", &path_env)
        .output()
        .unwrap();
    let add_out = String::from_utf8_lossy(&add_sa.stdout);
    let add_err = String::from_utf8_lossy(&add_sa.stderr);
    assert!(add_sa.status.success(), "add sa failed:\nout={add_out}\nerr={add_err}");
    assert!(!add_out.contains(sa_secret) && !add_out.contains(bearer));
    let toml_text = fs::read_to_string(data.join("eva.toml")).unwrap();
    assert!(toml_text.contains("credentials_file =") && toml_text.contains("demo-sa-proj") && !toml_text.contains(sa_secret));

    // 3. `eva run` uses the service account file and sends the Bearer token to made-up Google.
    let (base_url, _seen, srv) = start_fake_google(None, Some(bearer.into()), "hello-from-sa", 1);
    let run_sa = eva(&home, &data)
        .args(["run", "--model", "gemini-4-neon", "--workspace", project.to_str().unwrap(), "hi"])
        .env("PATH", &path_env)
        .env("EVA_VERTEX_BASE_URL", &base_url)
        .output()
        .unwrap();
    srv.join().unwrap();
    let run_out = String::from_utf8_lossy(&run_sa.stdout);
    let run_err = String::from_utf8_lossy(&run_sa.stderr);
    assert!(run_sa.status.success() && run_out.contains("hello-from-sa"), "out={run_out}\nerr={run_err}");
    assert!(!run_out.contains(sa_secret) && !run_err.contains(sa_secret) && !run_out.contains(bearer));

    // 4. `eva doctor --json` with expired gcloud + GOOGLE_APPLICATION_CREDENTIALS reports the offer cleanly.
    let doc_data = tmp.path().join("doc-data");
    fs::create_dir_all(&doc_data).unwrap();
    fs::write(
        doc_data.join("eva.toml"),
        "[[lanes]]\nid = \"adc\"\nkind = \"vertex\"\nproject_id = \"demo-proj\"\nmodel = \"gemini-4-neon\"\n",
    )
    .unwrap();
    // Fake gcloud that always says invalid_grant to simulate expired ADC during doctor check.
    let expired_bin = tmp.path().join("expired-bin");
    fs::create_dir_all(&expired_bin).unwrap();
    write_script(&expired_bin.join("gcloud"), "#!/bin/sh\necho 'invalid_grant: expired' >&2\nexit 1\n");
    let expired_path = format!("{}:{}", expired_bin.display(), std::env::var("PATH").unwrap_or_default());
    let doc = eva(&home, &data)
        .args(["--json", "doctor", "google-signin"])
        .env("HOME", &home)
        .env("USERPROFILE", &home)
        .env("EVA_HOME", &doc_data)
        .env("PATH", &expired_path)
        .env("GOOGLE_APPLICATION_CREDENTIALS", &sa_file)
        .output()
        .unwrap();
    let doc_out = String::from_utf8_lossy(&doc.stdout);
    assert!(doc_out.contains("GOOGLE_APPLICATION_CREDENTIALS") && doc_out.contains("--credentials-file"), "{doc_out}");
    assert!(!doc_out.contains(sa_secret));
}

#[cfg(unix)]
#[test]
fn saved_service_account_chat_and_explicit_project_stay_strictly_isolated() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let data = tmp.path().join("eva-data");
    let project = tmp.path().join("demo-repo");
    let bin_dir = tmp.path().join("bin");
    for d in [&home, &data, &project, &bin_dir] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(data.join("judge.json"), r#"{"use":"off"}"#).unwrap();

    let sa_secret = "example-only-account-secret-999";
    let sa_file = home.join("isolated-sa.json");
    fs::write(
        &sa_file,
        format!(r#"{{"type":"service_account","project_id":"demo-sa-proj","private_key":"{sa_secret}"}}"#),
    )
    .unwrap();
    let key_secret = "made-up-file-fallback-key-445566";
    let key_file = home.join("fallback-key.txt");
    fs::write(&key_file, format!("{key_secret}\n")).unwrap();

    let bearer = "made-up-isolated-sa-bearer-778899";
    let gcloud_marker = tmp.path().join("gcloud-called.txt");
    write_script(
        &bin_dir.join("gcloud"),
        &format!(
            "#!/bin/sh\necho \"gac=$GOOGLE_APPLICATION_CREDENTIALS\" >> '{}'\nif [ -n \"$GOOGLE_APPLICATION_CREDENTIALS\" ] && [ -f \"$GOOGLE_APPLICATION_CREDENTIALS\" ]; then\n  echo '{bearer}'\n  exit 0\nfi\necho 'invalid_grant: Token has been expired or revoked.' >&2\nexit 1\n",
            gcloud_marker.display()
        ),
    );
    let path_env = std::env::join_paths(std::iter::once(bin_dir.clone()).chain(std::env::split_paths(&common::system_path()))).unwrap();

    let sa_lane_toml = "\
[[lanes]]
id = \"sa\"
kind = \"vertex\"
enabled = true
project_id = \"demo-sa-proj\"
model = \"gemini-4-neon\"
credentials_file = \"~/isolated-sa.json\"
";
    let key_lane_toml = "\
[[lanes]]
id = \"key-file\"
kind = \"vertex\"
enabled = true
model = \"gemini-4-neon\"
api_key_file = \"~/fallback-key.txt\"
";
    let adc_lane_toml = "\
[[lanes]]
id = \"adc\"
kind = \"vertex\"
enabled = true
project_id = \"demo-adc-proj\"
model = \"gemini-4-neon\"
";
    fs::write(data.join("eva.toml"), format!("{sa_lane_toml}\n{key_lane_toml}\n{adc_lane_toml}")).unwrap();

    // 1. Start a saved chat on explicit --lane sa.
    let (base_url, _seen, srv) = start_fake_google(None, Some(bearer.into()), "sa-turn-1", 1);
    let turn1 = eva(&home, &data)
        .args(["run", "--lane", "sa", "--workspace", project.to_str().unwrap(), "Turn one"])
        .env("PATH", &path_env)
        .env("EVA_VERTEX_BASE_URL", &base_url)
        .output()
        .unwrap();
    srv.join().unwrap();
    let out1 = String::from_utf8_lossy(&turn1.stdout);
    let err1 = String::from_utf8_lossy(&turn1.stderr);
    assert!(turn1.status.success() && out1.contains("sa-turn-1"), "out={out1}\nerr={err1}");
    assert!(!out1.contains("demo-sa-proj") && !err1.contains("demo-sa-proj") && !out1.contains(sa_secret));

    let session_texts: Vec<String> = fs::read_dir(data.join("work-native"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "jsonl"))
        .map(|p| fs::read_to_string(p).unwrap())
        .collect();
    assert_eq!(session_texts.len(), 1);
    assert!(session_texts[0].contains("\"sign_in\":\"service_account\"") && session_texts[0].contains("\"lane\":\"sa\""), "{}", session_texts[0]);
    for forbidden in ["isolated-sa.json", "demo-sa-proj", sa_secret, bearer] {
        assert!(!session_texts[0].contains(forbidden), "session leaked {forbidden}: {}", session_texts[0]);
    }

    // 2. Credentials file deleted -> --continue refuses (exit 3) without running gcloud or falling back to key-file/adc.
    let _ = fs::remove_file(&gcloud_marker);
    fs::remove_file(&sa_file).unwrap();
    let gone_file = eva(&home, &data)
        .args(["run", "--continue", "--workspace", project.to_str().unwrap(), "Turn two"])
        .env("PATH", &path_env)
        .env("EVA_VERTEX_BASE_URL", &base_url)
        .output()
        .unwrap();
    let gone_err = String::from_utf8_lossy(&gone_file.stderr);
    assert_eq!(gone_file.status.code(), Some(3), "stderr={gone_err}");
    assert!(!gcloud_marker.exists(), "gcloud must not run when SA file is missing");
    assert!(!gone_err.contains("isolated-sa.json") && !gone_err.contains("demo-sa-proj"), "{gone_err}");

    // 3. SA lane changed type (to API key or personal sign-in) or removed -> --continue refuses without fallback.
    fs::write(
        &sa_file,
        format!(r#"{{"type":"service_account","project_id":"demo-sa-proj","private_key":"{sa_secret}"}}"#),
    )
    .unwrap();
    let retyped_to_key = "[[lanes]]\nid = \"sa\"\nkind = \"vertex\"\nenabled = true\nmodel = \"gemini-4-neon\"\napi_key_file = \"~/fallback-key.txt\"\n";
    let retyped_to_adc = "[[lanes]]\nid = \"sa\"\nkind = \"vertex\"\nenabled = true\nproject_id = \"demo-adc-proj\"\nmodel = \"gemini-4-neon\"\n";
    let removed = format!("{key_lane_toml}\n{adc_lane_toml}");
    for cfg in [retyped_to_key, retyped_to_adc, removed.as_str()] {
        let _ = fs::remove_file(&gcloud_marker);
        fs::write(data.join("eva.toml"), cfg).unwrap();
        let res = eva(&home, &data)
            .args(["run", "--continue", "--workspace", project.to_str().unwrap(), "Turn two"])
            .env("PATH", &path_env)
            .env("EVA_VERTEX_BASE_URL", &base_url)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&res.stderr);
        assert!(!res.status.success(), "must refuse changed/removed SA lane:\n{cfg}");
        assert!(stderr.contains("sa") && stderr.contains("--lane"), "stderr={stderr}");
        assert!(!gcloud_marker.exists(), "gcloud must not run for changed/removed SA lane");
    }

    // 4. Explicit --provider vertex --project <id> never selects SA or API-key lane.
    fs::write(data.join("eva.toml"), format!("{sa_lane_toml}\n{key_lane_toml}\n{adc_lane_toml}")).unwrap();
    let _ = fs::remove_file(&gcloud_marker);
    let proj_run = eva(&home, &data)
        .args([
            "run", "--workspace", project.to_str().unwrap(),
            "--provider", "vertex", "--project", "demo-explicit-proj", "--model", "gemini-4-neon",
            "Explicit project",
        ])
        .env("PATH", &path_env)
        .env("EVA_VERTEX_BASE_URL", &base_url)
        .output()
        .unwrap();
    assert!(!proj_run.status.success(), "--provider vertex --project must not use SA or API key");
    let marker_log = fs::read_to_string(&gcloud_marker).unwrap_or_default();
    assert!(marker_log.contains("gac=\n"), "expected bare personal gcloud call, got: {marker_log}");

    // 5. Explicit personal sign-in lane (--lane adc) with expired sign-in rescues via matching api_key_file with clear notice.
    let (fb_url, _fb_seen, fb_srv) = start_fake_google(Some(key_secret.into()), None, "rescued-by-key-file", 1);
    let rescued = eva(&home, &data)
        .args(["run", "--lane", "adc", "--workspace", project.to_str().unwrap(), "Rescue me"])
        .env("PATH", &path_env)
        .env("EVA_VERTEX_BASE_URL", &fb_url)
        .output()
        .unwrap();
    fb_srv.join().unwrap();
    let r_out = String::from_utf8_lossy(&rescued.stdout);
    let r_err = String::from_utf8_lossy(&rescued.stderr);
    assert!(rescued.status.success() && r_out.contains("rescued-by-key-file"), "out={r_out}\nerr={r_err}");
    assert!(
        r_out.contains("The Google sign-in ran out, so your API key answers.")
            || r_err.contains("The Google sign-in ran out, so your API key answers."),
        "missing rescue notice:\nout={r_out}\nerr={r_err}"
    );
    assert!(!r_out.contains(key_secret) && !r_err.contains(key_secret) && !r_out.contains("fallback-key.txt") && !r_err.contains("fallback-key.txt"));
}

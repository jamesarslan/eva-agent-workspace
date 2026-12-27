mod common;

use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

use common::{accept_with_timeout, run_eva_cmd, DEFAULT_ACCEPT_TIMEOUT};
use serde_json::Value;

static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct Scratch {
    root: PathBuf,
    eva_home: PathBuf,
    home: PathBuf,
}

impl Scratch {
    fn new(label: &str) -> Self {
        let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "eva-lanes-cli-{label}-{}-{seq}",
            std::process::id()
        ));
        let eva_home = root.join("eva-home");
        let home = root.join("home");
        fs::create_dir_all(&eva_home).expect("create eva_home");
        fs::create_dir_all(&home).expect("create home");
        Self {
            root,
            eva_home,
            home,
        }
    }

    fn config_path(&self) -> PathBuf {
        self.eva_home.join("eva.toml")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn eva_cmd(scratch: &Scratch, args: &[&str], extra_env: &[(&str, &str)]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("EVA_HOME", &scratch.eva_home)
        .env("HOME", &scratch.home)
        .env("USERPROFILE", &scratch.home)
        .env("XDG_CONFIG_HOME", scratch.home.join(".config"))
        .env("XDG_DATA_HOME", scratch.home.join(".local/share"))
        .env("NO_COLOR", "1")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env_remove("EVA_VERTEX_BASE_URL")
        .stdin(Stdio::null());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd
}

fn run_eva(scratch: &Scratch, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
    let mut cmd = eva_cmd(scratch, args, extra_env);
    run_eva_cmd(&mut cmd)
}

fn spawn_standin_server<F>(max_requests: usize, handler: F) -> (String, thread::JoinHandle<()>)
where
    F: Fn(&str) -> (u16, String) + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let base_url = format!("http://127.0.0.1:{}/v1", addr.port());

    let handle = thread::spawn(move || {
        for _ in 0..max_requests {
            let Some(mut stream) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
                break;
            };
            let req = common::read_http_request(&mut stream);
            if req.is_empty() {
                continue;
            }
            let (status, body) = handler(&req);
            let reason = match status {
                200 => "OK",
                400 => "Bad Request",
                401 => "Unauthorized",
                403 => "Forbidden",
                404 => "Not Found",
                _ => "Error",
            };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    (base_url, handle)
}

fn assert_no_tmp_files(dir: &Path) {
    for entry in fs::read_dir(dir).expect("read dir") {
        let entry = entry.expect("dir entry");
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(
            !name.contains(".tmp."),
            "leftover temporary file in {}: {name}",
            dir.display()
        );
    }
}

#[test]
fn list_plain_and_json_show_key_sources_and_never_leak_secret() {
    let scratch = Scratch::new("list");
    let planted = "sk-planted-list-secret-99887766";
    let config = format!(
        "\
[[lanes]]
id = \"local-a\"
kind = \"openai\"
enabled = true
base_url = \"http://127.0.0.1:11434/v1\"
model = \"qwen-demo\"

[[lanes]]
id = \"cloud-env\"
kind = \"openai\"
enabled = true
base_url = \"https://api.example.com/v1\"
model = \"gpt-demo\"
api_key_env = \"DEMO_CLOUD_KEY\"

[[lanes]]
id = \"cloud-vault\"
kind = \"openai\"
enabled = false
base_url = \"https://vault.example.com/v1\"
model = \"vault-demo\"
vault_key = \"lane:cloud-vault\"

[[lanes]]
id = \"vertex-main\"
kind = \"vertex\"
enabled = true
project_id = \"demo-project\"
model = \"gemini-demo\"

[[lanes]]
id = \"legacy-inline\"
kind = \"openai\"
enabled = true
base_url = \"https://legacy.example.com/v1\"
model = \"legacy-demo\"
api_key = \"{planted}\"
"
    );
    fs::write(scratch.config_path(), config).expect("write config");

    // `eva lanes` (bare) and `eva lanes list` should behave identically.
    for args in [&["lanes"][..], &["lanes", "list"][..]] {
        let out = run_eva(&scratch, args, &[]);
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stdout.contains("1. local-a"), "stdout:\n{stdout}");
        assert!(stdout.contains("key: none"), "stdout:\n{stdout}");
        assert!(stdout.contains("2. cloud-env"), "stdout:\n{stdout}");
        assert!(
            stdout.contains("the key variable DEMO_CLOUD_KEY is not set"),
            "expected missing env var not-ready reason in stdout:\n{stdout}"
        );
        assert!(stdout.contains("key: env DEMO_CLOUD_KEY"), "stdout:\n{stdout}");
        assert!(stdout.contains("3. cloud-vault"), "stdout:\n{stdout}");
        assert!(stdout.contains("[off]"), "stdout:\n{stdout}");
        assert!(stdout.contains("key: vault lane:cloud-vault"), "stdout:\n{stdout}");
        assert!(stdout.contains("4. vertex-main"), "stdout:\n{stdout}");
        assert!(!stdout.contains("demo-project"), "plain list must hide vertex project:\n{stdout}");
        assert!(stdout.contains("global"), "stdout:\n{stdout}");
        assert!(stdout.contains("key: Google Cloud sign-in"), "stdout:\n{stdout}");
        assert!(stdout.contains("5. legacy-inline"), "stdout:\n{stdout}");
        assert!(!stdout.contains(planted), "secret leaked to stdout!");
        assert!(!stderr.contains(planted), "secret leaked to stderr!");
    }

    // `--json` output.
    let json_out = run_eva(&scratch, &["lanes", "list", "--json"], &[]);
    assert!(json_out.status.success());
    let stdout = String::from_utf8_lossy(&json_out.stdout);
    let stderr = String::from_utf8_lossy(&json_out.stderr);
    assert!(!stdout.contains(planted), "secret leaked to json stdout!");
    assert!(!stderr.contains(planted), "secret leaked to json stderr!");

    let parsed: Value = serde_json::from_str(&stdout).expect("valid json");
    let lanes = parsed["lanes"].as_array().expect("lanes array");
    assert_eq!(lanes.len(), 5);
    assert_eq!(lanes[0]["name"], "local-a");
    assert_eq!(lanes[0]["key_source"]["kind"], "none");
    assert_eq!(lanes[1]["name"], "cloud-env");
    assert_eq!(lanes[1]["key_source"]["kind"], "env");
    assert_eq!(lanes[1]["key_source"]["var"], "DEMO_CLOUD_KEY");
    assert_eq!(lanes[2]["name"], "cloud-vault");
    assert_eq!(lanes[2]["enabled"], false);
    assert_eq!(lanes[2]["key_source"]["kind"], "vault");
    assert_eq!(lanes[2]["key_source"]["key"], "lane:cloud-vault");
    assert_eq!(lanes[3]["name"], "vertex-main");
    assert_eq!(lanes[3]["target"], "demo-project");
    assert_eq!(lanes[4]["name"], "legacy-inline");
    assert_eq!(lanes[4]["key_source"]["kind"], "inline");
}

#[test]
fn add_checks_four_outcomes_and_never_leaks_planted_key() {
    let planted = "sk-planted-add-secret-424242";

    // 1. Works (with --key-env).
    {
        let scratch = Scratch::new("add-works");
        let expected_auth = format!("Authorization: Bearer {planted}");
        let (base_url, handle) = spawn_standin_server(1, move |req| {
            assert!(
                req.contains(&expected_auth),
                "expected Bearer header in stand-in request"
            );
            (
                200,
                r#"{"data":[{"id":"demo-model"},{"id":"other-model"}]}"#.to_string(),
            )
        });

        let out = run_eva(
            &scratch,
            &[
                "lanes",
                "add",
                "demo",
                "--url",
                &base_url,
                "--model",
                "demo-model",
                "--key-env",
                "DEMO_API_KEY",
            ],
            &[("DEMO_API_KEY", planted)],
        );
        handle.join().expect("server thread");

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "stderr:\n{stderr}\nstdout:\n{stdout}");
        assert!(stdout.contains("Check passed"), "stdout:\n{stdout}");
        #[cfg(feature = "full")]
        assert!(
            stdout.contains("reads its settings when it starts"),
            "missing daemon restart hint:\n{stdout}"
        );
        #[cfg(feature = "full")]
        assert!(
            stdout.contains("eva service restart"),
            "missing restart command:\n{stdout}"
        );

        let saved = fs::read_to_string(scratch.config_path()).expect("read eva.toml");
        assert!(saved.contains("id = \"demo\""), "saved:\n{saved}");
        assert!(saved.contains("api_key_env = \"DEMO_API_KEY\""), "saved:\n{saved}");
        assert!(!saved.contains(planted), "planted key written to eva.toml!");
        assert!(!stdout.contains(planted), "planted key printed to stdout!");
        assert!(!stderr.contains(planted), "planted key printed to stderr!");
        assert_no_tmp_files(&scratch.eva_home);
    }

    // 2. Key refused (401) — server even echoes the key in the body; must NOT save or leak.
    {
        let scratch = Scratch::new("add-refused");
        let body_with_echo = format!(r#"{{"error":"invalid key {planted}"}}"#);
        let (base_url, handle) = spawn_standin_server(1, move |_| (401, body_with_echo.clone()));

        let out = run_eva(
            &scratch,
            &[
                "lanes",
                "add",
                "demo",
                "--url",
                &base_url,
                "--model",
                "demo-model",
                "--key-env",
                "DEMO_API_KEY",
            ],
            &[("DEMO_API_KEY", planted)],
        );
        handle.join().expect("server thread");

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "expected failure on 401");
        assert!(
            stderr.contains("key was refused"),
            "expected key refused message, stderr:\n{stderr}"
        );
        assert!(
            !scratch.config_path().exists(),
            "nothing should be saved when check fails"
        );
        assert!(!stdout.contains(planted), "planted key leaked to stdout!");
        assert!(!stderr.contains(planted), "planted key leaked to stderr!");
    }

    // 3. Model not offered — lists offered models; nothing saved.
    {
        let scratch = Scratch::new("add-wrong-model");
        let (base_url, handle) = spawn_standin_server(1, |_| {
            (
                200,
                r#"{"data":[{"id":"alpha-1"},{"id":"beta-2"}]}"#.to_string(),
            )
        });

        let out = run_eva(
            &scratch,
            &[
                "lanes",
                "add",
                "demo",
                "--url",
                &base_url,
                "--model",
                "missing-model",
            ],
            &[],
        );
        handle.join().expect("server thread");

        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "expected failure when model not offered");
        assert!(
            stderr.contains("not offered")
                && stderr.contains("alpha-1")
                && stderr.contains("beta-2"),
            "expected offered models in stderr:\n{stderr}"
        );
        assert!(
            !scratch.config_path().exists(),
            "nothing should be saved when model is not offered"
        );
    }

    // 4. Address did not answer — bind and drop a port so connection is refused immediately.
    {
        let scratch = Scratch::new("add-no-answer");
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let dead_url = format!("http://127.0.0.1:{port}/v1");

        let out = run_eva(
            &scratch,
            &[
                "lanes",
                "add",
                "demo",
                "--url",
                &dead_url,
                "--model",
                "demo-model",
            ],
            &[],
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "expected failure on dead address");
        assert!(
            stderr.contains("did not answer"),
            "expected no-answer message, stderr:\n{stderr}"
        );
        assert!(
            !scratch.config_path().exists(),
            "nothing should be saved when address does not answer"
        );

        // With --save-anyway, it saves despite check failure.
        let save_out = run_eva(
            &scratch,
            &[
                "lanes",
                "add",
                "demo",
                "--url",
                &dead_url,
                "--model",
                "demo-model",
                "--save-anyway",
            ],
            &[],
        );
        let save_stdout = String::from_utf8_lossy(&save_out.stdout);
        assert!(
            save_out.status.success(),
            "expected --save-anyway to succeed, stderr: {}",
            String::from_utf8_lossy(&save_out.stderr)
        );
        assert!(save_stdout.contains("did not answer"), "stdout:\n{save_stdout}");
        assert!(save_stdout.contains("Added lane 'demo'"), "stdout:\n{save_stdout}");
        #[cfg(feature = "full")]
        assert!(
            save_stdout.contains("reads its settings when it starts"),
            "stdout:\n{save_stdout}"
        );
        assert!(scratch.config_path().is_file(), "lane should be saved");
    }
}

#[test]
fn add_supports_no_check_and_known_service_fallback() {
    let scratch = Scratch::new("add-options");

    // --service openrouter --no-check saves the known repository address without network access.
    let svc_out = run_eva(
        &scratch,
        &[
            "lanes",
            "add",
            "or-main",
            "--service",
            "openrouter",
            "--model",
            "demo/model",
            "--key-env",
            "OPENROUTER_API_KEY",
            "--no-check",
        ],
        &[],
    );
    assert!(
        svc_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&svc_out.stderr)
    );
    let saved = fs::read_to_string(scratch.config_path()).expect("read config");
    assert!(
        saved.contains("base_url = \"https://openrouter.ai/api/v1\""),
        "saved:\n{saved}"
    );

    // Fallback to POST /chat/completions with max_tokens: 1 when /models returns 404.
    let (base_url, handle) = spawn_standin_server(2, |req| {
        if req.starts_with("GET /v1/models ") {
            (404, r#"{"error":"not found"}"#.to_string())
        } else if req.starts_with("POST /v1/chat/completions ") {
            assert!(
                req.contains("\"max_tokens\":1"),
                "expected max_tokens:1 in fallback request:\n{req}"
            );
            (
                200,
                r#"{"choices":[{"message":{"content":"ok"}}]}"#.to_string(),
            )
        } else {
            (400, r#"{"error":"unexpected"}"#.to_string())
        }
    });
    let fb_out = run_eva(
        &scratch,
        &[
            "lanes",
            "add",
            "fallback-lane",
            "--url",
            &base_url,
            "--model",
            "demo-chat",
        ],
        &[],
    );
    handle.join().expect("server thread");
    assert!(
        fb_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&fb_out.stderr)
    );
}

#[test]
fn remove_on_off_move_keep_comments_and_unrelated_sections_byte_for_byte() {
    let scratch = Scratch::new("preserve");
    let prefix = "\
# Keep this header comment byte for byte.
chat_engine = \"harness\"

[server]
# Keep this server comment too.
bind = \"127.0.0.1:18790\"
";
    let lanes_part = "\n\
[[lanes]]
id = \"alpha\"
kind = \"openai\"
enabled = true
base_url = \"https://alpha.example.com/v1\"
model = \"m-alpha\"

[[lanes]]
id = \"beta\"
kind = \"openai\"
enabled = true
base_url = \"https://beta.example.com/v1\"
model = \"m-beta\"

[[lanes]]
id = \"gamma\"
kind = \"openai\"
enabled = false
base_url = \"https://gamma.example.com/v1\"
model = \"m-gamma\"
";
    let suffix = "\n\
[unrelated]
# Footer comment must also stay byte for byte.
flag = true
note = \"untouched\"
";
    let initial = format!("{prefix}{lanes_part}{suffix}");
    fs::write(scratch.config_path(), &initial).expect("write initial");

    let assert_preserved = |label: &str| {
        let current = fs::read_to_string(scratch.config_path()).expect("read config");
        assert!(
            current.starts_with(prefix),
            "[{label}] prefix changed!\nexpected:\n{prefix}\ngot:\n{current}"
        );
        assert!(
            current.contains(suffix.trim_start_matches('\n')),
            "[{label}] unrelated suffix changed!\nexpected:\n{suffix}\ngot:\n{current}"
        );
        assert_no_tmp_files(&scratch.eva_home);
    };

    // off
    let off = run_eva(&scratch, &["lanes", "off", "alpha"], &[]);
    assert!(off.status.success(), "stderr: {}", String::from_utf8_lossy(&off.stderr));
    #[cfg(feature = "full")]
    assert!(String::from_utf8_lossy(&off.stdout).contains("reads its settings when it starts"));
    assert_preserved("off");

    // on
    let on = run_eva(&scratch, &["lanes", "on", "gamma"], &[]);
    assert!(on.status.success(), "stderr: {}", String::from_utf8_lossy(&on.stderr));
    #[cfg(feature = "full")]
    assert!(String::from_utf8_lossy(&on.stdout).contains("reads its settings when it starts"));
    assert_preserved("on");

    // move --first
    let mv1 = run_eva(&scratch, &["lanes", "move", "gamma", "--first"], &[]);
    assert!(mv1.status.success(), "stderr: {}", String::from_utf8_lossy(&mv1.stderr));
    #[cfg(feature = "full")]
    assert!(String::from_utf8_lossy(&mv1.stdout).contains("reads its settings when it starts"));
    assert_preserved("move --first");

    // move --after
    let mv2 = run_eva(&scratch, &["lanes", "move", "gamma", "--after", "alpha"], &[]);
    assert!(mv2.status.success(), "stderr: {}", String::from_utf8_lossy(&mv2.stderr));
    #[cfg(feature = "full")]
    assert!(String::from_utf8_lossy(&mv2.stdout).contains("reads its settings when it starts"));
    assert_preserved("move --after");

    // Check order & enabled states via --json
    let list = run_eva(&scratch, &["lanes", "list", "--json"], &[]);
    assert!(list.status.success());
    let parsed: Value = serde_json::from_slice(&list.stdout).expect("json");
    let lanes = parsed["lanes"].as_array().unwrap();
    let names: Vec<&str> = lanes.iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["alpha", "gamma", "beta"]);
    assert_eq!(lanes[0]["enabled"], false);
    assert_eq!(lanes[1]["enabled"], true);
    assert_eq!(lanes[2]["enabled"], true);

    // remove --yes
    let rm = run_eva(&scratch, &["lanes", "remove", "beta", "--yes"], &[]);
    assert!(rm.status.success(), "stderr: {}", String::from_utf8_lossy(&rm.stderr));
    #[cfg(feature = "full")]
    #[cfg(feature = "full")]
    assert!(String::from_utf8_lossy(&rm.stdout).contains("reads its settings when it starts"));
    assert_preserved("remove");

    let list2 = run_eva(&scratch, &["lanes", "list", "--json"], &[]);
    let parsed2: Value = serde_json::from_slice(&list2.stdout).expect("json");
    let names2: Vec<&str> = parsed2["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["name"].as_str().unwrap())
        .collect();
    assert_eq!(names2, vec!["alpha", "gamma"]);
}

#[test]
fn remove_without_yes_and_no_terminal_fails_with_one_sentence() {
    let scratch = Scratch::new("remove-no-tty");
    fs::write(
        scratch.config_path(),
        "\
[[lanes]]
id = \"alpha\"
kind = \"openai\"
enabled = true
base_url = \"https://alpha.example.com/v1\"
model = \"m-alpha\"
",
    )
    .expect("write config");

    let out = run_eva(&scratch, &["lanes", "remove", "alpha"], &[]);
    assert_eq!(
        out.status.code(),
        Some(2),
        "expected exit code 2 without terminal and --yes"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    let non_empty_lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    // Note: confirm_yes_no writes the prompt to stderr, then returns NoTerminal on EOF;
    // let's ensure the error message is a single clear sentence mentioning --yes.
    assert!(
        stderr.contains("--yes") && stderr.contains("no terminal"),
        "expected no-terminal --yes guidance in stderr:\n{stderr}"
    );
    assert!(
        non_empty_lines.len() <= 2,
        "expected concise single-sentence failure, got:\n{stderr}"
    );

    // Verify the lane was NOT removed.
    let after = fs::read_to_string(scratch.config_path()).expect("read config");
    assert!(after.contains("id = \"alpha\""), "lane should still exist");
}

#[cfg(feature = "full")]
#[test]
fn broken_settings_file_reports_one_plain_sentence_across_three_commands() {
    let scratch = Scratch::new("broken-settings");
    let config_path = scratch.config_path();
    // Broken table header on line 2.
    fs::write(&config_path, "[server]\n[broken\n").expect("write broken eva.toml");
    let expected_prefix = format!(
        "Settings file {} could not be read at line 2, column ",
        config_path.display()
    );

    let commands: [&[&str]; 3] = [
        &["lanes", "list"],
        &["settings", "show"],
        &["open", "--print"],
    ];

    let mut first_msg: Option<String> = None;
    for args in commands {
        let out = run_eva(&scratch, args, &[]);
        assert!(
            !out.status.success(),
            "expected failure for `eva {}`, stdout: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stdout)
        );
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        assert!(
            !stderr.contains('\n'),
            "expected single-line sentence for `eva {}`, got:\n{stderr}",
            args.join(" ")
        );
        assert!(
            stderr.starts_with(&expected_prefix),
            "expected daemon-style sentence for `eva {}`, got:\n{stderr}",
            args.join(" ")
        );
        assert!(
            stderr.ends_with('.'),
            "expected sentence ending in period for `eva {}`, got:\n{stderr}",
            args.join(" ")
        );
        match &first_msg {
            None => first_msg = Some(stderr),
            Some(prev) => assert_eq!(
                prev, &stderr,
                "expected identical sentence across commands for `eva {}`",
                args.join(" ")
            ),
        }
    }
}

fn spawn_vertex_standin<F>(
    max_requests: usize,
    handler: F,
) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>, thread::JoinHandle<()>)
where
    F: Fn(&str) -> (u16, &'static str, String) + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let base_url = format!("http://127.0.0.1:{}", addr.port());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_bg = std::sync::Arc::clone(&seen);

    let handle = thread::spawn(move || {
        for _ in 0..max_requests {
            let Some(mut stream) = accept_with_timeout(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
                break;
            };
            let req = common::read_http_request(&mut stream);
            if req.is_empty() {
                continue;
            }
            seen_bg.lock().unwrap().push(req.clone());
            let (status, content_type, body) = handler(&req);
            let reason = match status {
                200 => "OK",
                400 => "Bad Request",
                404 => "Not Found",
                429 => "Too Many Requests",
                _ => "Error",
            };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });

    (base_url, seen, handle)
}

#[test]
fn vertex_add_with_env_and_vault_checks_outcomes_and_list_hides_project() {
    let key = "demo-google-key-1";
    let sse_ok = "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"ok\"}]},\"finishReason\":\"STOP\"}]}\n\n";

    // 1. Without a key flag: one sentence, exit 2, nothing saved.
    {
        let scratch = Scratch::new("vertex-no-key");
        let out = run_eva(
            &scratch,
            &["lanes", "add", "g-none", "--service", "vertex", "--model", "gemini-4-neon"],
            &[],
        );
        assert_eq!(out.status.code(), Some(2));
        let said = String::from_utf8_lossy(&out.stderr);
        assert!(said.starts_with("Google Vertex AI needs a key or service account here. Add --key-file PATH, --credentials-file PATH, --key-from-vault, or --key-env VAR."), "{said}");
        // Only the whole Eva brings the documentation.
        #[cfg(feature = "full")]
        assert!(said.contains("docs/models-and-lanes.md"), "{said}");
        #[cfg(not(feature = "full"))]
        assert!(!said.contains("docs/"), "{said}");
        assert!(!scratch.config_path().exists(), "nothing should be saved");
        // Only Vertex has a model to begin with. Its key brings the other Gemini 4 models.
        let out = run_eva(&scratch, &["lanes", "add", "other", "--service", "openai", "--key-env", "DEMO_KEY", "--no-check"], &[("DEMO_KEY", "demo")]);
        assert_eq!(out.status.code(), Some(2));
        assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "Name the model of this service with --model.");
        let out = run_eva(&scratch, &["lanes", "add", "gemini", "--service", "vertex", "--key-env", "DEMO_VERTEX_KEY", "--no-check"], &[("DEMO_VERTEX_KEY", key)]);
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("This key has gemini-4-neon, gemini-4-carbon, gemini-4-hydrogen in eva: choose one with /model."), "{said}");
        assert!(!said.contains(key) && std::fs::read_to_string(scratch.config_path()).unwrap().contains("model = \"gemini-4-neon\""));
    }

    // 2. --key-env unset: existing message, no request made, nothing saved.
    {
        let scratch = Scratch::new("vertex-env-unset");
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let base_url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        listener.set_nonblocking(true).expect("nonblocking");

        let mut cmd = eva_cmd(
            &scratch,
            &[
                "lanes",
                "add",
                "g-unset",
                "--service",
                "vertex",
                "--model",
                "gemini-4-neon",
                "--key-env",
                "DEMO_VERTEX_KEY",
            ],
            &[("EVA_VERTEX_BASE_URL", &base_url)],
        );
        cmd.env_remove("DEMO_VERTEX_KEY");
        let out = run_eva_cmd(&mut cmd);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(
            stderr.contains("environment variable 'DEMO_VERTEX_KEY' is not set in this shell"),
            "stderr:\n{stderr}"
        );
        assert!(listener.accept().is_err(), "no request should be sent when env var is unset");
        assert!(!scratch.config_path().exists());
    }

    // 3. --key-env check passed -> writes vertex lane without base_url or project_id.
    {
        let scratch = Scratch::new("vertex-env-ok");
        let (base_url, seen, handle) = spawn_vertex_standin(1, move |_| {
            (200, "text/event-stream", sse_ok.to_string())
        });
        let out = run_eva(
            &scratch,
            &[
                "lanes",
                "add",
                "g-env",
                "--service",
                "vertex",
                "--model",
                "gemini-4-neon",
                "--key-env",
                "DEMO_VERTEX_KEY",
            ],
            &[
                ("EVA_VERTEX_BASE_URL", &base_url),
                ("DEMO_VERTEX_KEY", key),
            ],
        );
        handle.join().expect("server thread");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "stderr:\n{stderr}\nstdout:\n{stdout}");
        assert!(
            stdout.contains("Check passed: Google took the key for model 'gemini-4-neon'."),
            "stdout:\n{stdout}"
        );
        assert!(
            stdout.contains("Added lane 'g-env' (Google Vertex AI, model 'gemini-4-neon', key: env DEMO_VERTEX_KEY)"),
            "stdout:\n{stdout}"
        );
        assert!(!stdout.contains(key) && !stderr.contains(key));

        let saved = fs::read_to_string(scratch.config_path()).expect("read eva.toml");
        assert!(saved.contains("kind = \"vertex\""), "saved:\n{saved}");
        assert!(saved.contains("model = \"gemini-4-neon\""), "saved:\n{saved}");
        assert!(saved.contains("api_key_env = \"DEMO_VERTEX_KEY\""), "saved:\n{saved}");
        assert!(!saved.contains("base_url"), "saved:\n{saved}");
        assert!(!saved.contains("project_id"), "saved:\n{saved}");
        assert!(!saved.contains(key), "saved leaked key");

        let reqs = seen.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(reqs[0].starts_with("POST /v1/publishers/google/models/gemini-4-neon:streamGenerateContent?alt=sse "), "{}", reqs[0]);
        assert!(reqs[0].to_ascii_lowercase().contains(&format!("x-goog-api-key: {key}")), "{}", reqs[0]);
    }

    // 4. --key-from-vault (isolated test vault) check passed -> stores secret in vault, writes api_key_vault.
    {
        let scratch = Scratch::new("vertex-vault-ok");
        let (base_url, seen, handle) = spawn_vertex_standin(1, move |_| {
            (200, "text/event-stream", sse_ok.to_string())
        });
        let mut cmd = eva_cmd(
            &scratch,
            &[
                "lanes",
                "add",
                "g-vault",
                "--service",
                "vertex",
                "--model",
                "gemini-4-neon",
                "--key-from-vault",
            ],
            &[("EVA_VERTEX_BASE_URL", &base_url)],
        );
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("spawn eva");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("{key}\n").as_bytes())
            .expect("write key");
        let out = child.wait_with_output().expect("wait eva");
        handle.join().expect("server thread");

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "stderr:\n{stderr}\nstdout:\n{stdout}");
        assert!(
            stdout.contains("Check passed: Google took the key for model 'gemini-4-neon'."),
            "stdout:\n{stdout}"
        );
        assert!(
            stdout.contains("Added lane 'g-vault' (Google Vertex AI, model 'gemini-4-neon', key: vault lane:g-vault)"),
            "stdout:\n{stdout}"
        );
        assert!(!stdout.contains(key) && !stderr.contains(key));

        let saved = fs::read_to_string(scratch.config_path()).expect("read eva.toml");
        assert!(saved.contains("kind = \"vertex\""), "saved:\n{saved}");
        assert!(saved.contains("api_key_vault = \"lane:g-vault\""), "saved:\n{saved}");
        assert!(!saved.contains("base_url") && !saved.contains("project_id") && !saved.contains(key));
        assert_eq!(seen.lock().unwrap().len(), 1);

        let list = run_eva(&scratch, &["lanes", "list"], &[]);
        let list_out = String::from_utf8_lossy(&list.stdout);
        assert!(list.status.success());
        assert!(list_out.contains("vault lane:g-vault (present)"), "list:\n{list_out}");
        assert!(!list_out.contains(key));
    }

    // 5. Key refused (HTTP 400 API_KEY_INVALID) -> Check failed: <GOOGLE_KEY_REFUSED>, nothing saved.
    {
        let scratch = Scratch::new("vertex-refused");
        let (base_url, _, handle) = spawn_vertex_standin(1, |_| {
            (
                400,
                "application/json",
                r#"{"error":{"code":400,"message":"API key not valid.","details":[{"reason":"API_KEY_INVALID"}]}}"#.to_string(),
            )
        });
        let out = run_eva(
            &scratch,
            &[
                "lanes",
                "add",
                "g-bad",
                "--service",
                "vertex",
                "--model",
                "gemini-4-neon",
                "--key-env",
                "DEMO_VERTEX_KEY",
            ],
            &[("EVA_VERTEX_BASE_URL", &base_url), ("DEMO_VERTEX_KEY", key)],
        );
        handle.join().expect("server thread");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(
            stderr.contains(&format!("Check failed: {}", eva_router::GOOGLE_KEY_REFUSED)),
            "stderr:\n{stderr}"
        );
        assert!(!scratch.config_path().exists());
    }

    // 6. Model not found (HTTP 404) -> model not offered, nothing saved.
    {
        let scratch = Scratch::new("vertex-404");
        let (base_url, _, handle) = spawn_vertex_standin(1, |_| {
            (404, "application/json", r#"{"error":{"code":404,"message":"Publisher Model gemini-missing was not found or your project does not have access to it."}}"#.to_string())
        });
        let out = run_eva(
            &scratch,
            &[
                "lanes",
                "add",
                "g-404",
                "--service",
                "vertex",
                "--model",
                "gemini-missing",
                "--key-env",
                "DEMO_VERTEX_KEY",
            ],
            &[("EVA_VERTEX_BASE_URL", &base_url), ("DEMO_VERTEX_KEY", key)],
        );
        handle.join().expect("server thread");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(
            stderr.contains("Check failed: model 'gemini-missing' is not offered by this service."),
            "stderr:\n{stderr}"
        );
        assert!(!scratch.config_path().exists());
    }

    // 7. Rate limited (HTTP 429) -> key works, saved.
    {
        let scratch = Scratch::new("vertex-429");
        let (base_url, _, handle) = spawn_vertex_standin(1, |_| {
            (429, "application/json", r#"{"error":{"code":429,"message":"quota"}}"#.to_string())
        });
        let out = run_eva(
            &scratch,
            &[
                "lanes",
                "add",
                "g-429",
                "--service",
                "vertex",
                "--model",
                "gemini-4-neon",
                "--key-env",
                "DEMO_VERTEX_KEY",
            ],
            &[("EVA_VERTEX_BASE_URL", &base_url), ("DEMO_VERTEX_KEY", key)],
        );
        handle.join().expect("server thread");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        assert!(stdout.contains("limits requests"), "stdout:\n{stdout}");
        assert!(scratch.config_path().is_file());
    }

    // 8. `eva lanes list` hides project in plain text, shows location and "Google Cloud sign-in",
    //    and `eva lanes list --check` checks keyed vertex lanes (including secrets.env) while leaving
    //    keyless vertex lanes unchecked.
    {
        let scratch = Scratch::new("vertex-list-check");
        fs::write(
            scratch.config_path(),
            "\
[[lanes]]
id = \"g-global\"
kind = \"vertex\"
enabled = true
model = \"gemini-4-neon\"
api_key_env = \"DEMO_VERTEX_KEY\"

[[lanes]]
id = \"g-eu\"
kind = \"vertex\"
enabled = true
project_id = \"demo-project\"
location = \"europe-west4\"
model = \"gemini-4-neon\"
api_key_env = \"DEMO_VERTEX_KEY\"

[[lanes]]
id = \"g-adc\"
kind = \"vertex\"
enabled = true
project_id = \"demo-hidden-project\"
model = \"gemini-demo\"
",
        )
        .expect("write config");
        fs::write(
            scratch.eva_home.join("secrets.env"),
            format!("DEMO_VERTEX_KEY={key}\n"),
        )
        .expect("write secrets.env");

        let (base_url, seen, handle) = spawn_vertex_standin(2, move |_| {
            (200, "text/event-stream", sse_ok.to_string())
        });
        let mut cmd = eva_cmd(
            &scratch,
            &["lanes", "list", "--check"],
            &[("EVA_VERTEX_BASE_URL", &base_url)],
        );
        cmd.env_remove("DEMO_VERTEX_KEY");
        let out = run_eva_cmd(&mut cmd);
        handle.join().expect("server thread");

        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "stderr:\n{stderr}\nstdout:\n{stdout}");
        assert!(!stdout.contains("demo-project"), "plain list leaked project:\n{stdout}");
        assert!(!stdout.contains("demo-hidden-project"), "plain list leaked project:\n{stdout}");
        assert!(stdout.contains("1. g-global") && stdout.contains("global"), "stdout:\n{stdout}");
        assert!(stdout.contains("2. g-eu") && stdout.contains("europe-west4"), "stdout:\n{stdout}");
        assert!(
            stdout.contains("3. g-adc") && stdout.contains("key: Google Cloud sign-in"),
            "stdout:\n{stdout}"
        );
        assert_eq!(
            stdout.matches("Check passed: Google took the key for model 'gemini-4-neon'.").count(),
            2,
            "only the two keyed vertex lanes should be checked:\n{stdout}"
        );

        let reqs = seen.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        assert!(
            reqs[1].starts_with("POST /v1/projects/demo-project/locations/europe-west4/publishers/google/models/gemini-4-neon:streamGenerateContent?alt=sse "),
            "{}",
            reqs[1]
        );
    }
}

#[cfg(feature = "full")]
#[test]
fn service_status_checks_running_daemon_before_claiming_api_key_missing() {
    use std::sync::{
        atomic::AtomicBool,
        Arc,
    };

    fn run_case(label: &str, order_response: Option<(u16, String)>) -> Value {
        let scratch = Scratch::new(label);
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let data_dir_str = scratch.eva_home.display().to_string();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !stop_srv.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let req = common::read_http_request(&mut stream);
                        let first_line = req.lines().next().unwrap_or("");
                        let (status, body) = if first_line.starts_with("GET /api/health ") {
                            (
                                200u16,
                                serde_json::json!({
                                    "status": "ok",
                                    "version": env!("CARGO_PKG_VERSION"),
                                    "data_dir": data_dir_str,
                                })
                                .to_string(),
                            )
                        } else if first_line.starts_with("GET /api/models/order ") {
                            order_response
                                .clone()
                                .unwrap_or((404, r#"{"error":"not found"}"#.to_string()))
                        } else {
                            (404, r#"{"error":"not found"}"#.to_string())
                        };
                        let resp = format!(
                            "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        fs::write(
            scratch.config_path(),
            format!(
                "[server]\nbind = \"127.0.0.1:{port}\"\n\n[[lanes]]\nid = \"g-key\"\nlabel = \"Gemini Key\"\nkind = \"vertex\"\nenabled = true\nmodel = \"gemini-4-neon\"\napi_key_env = \"DEMO_DAEMON_ONLY_KEY\"\n"
            ),
        )
        .unwrap();
        fs::write(
            scratch.eva_home.join("secrets.env"),
            "EVA_API_BEARER_TOKEN=demo-status-token\n",
        )
        .unwrap();

        let mut cmd = eva_cmd(&scratch, &["service", "status", "--json"], &[]);
        cmd.env_remove("DEMO_DAEMON_ONLY_KEY");
        let out = run_eva_cmd(&mut cmd);
        stop.store(true, Ordering::Relaxed);
        handle.join().unwrap();

        assert!(
            out.status.success(),
            "stderr: {}\nstdout: {}",
            String::from_utf8_lossy(&out.stderr),
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice(&out.stdout).expect("valid status json")
    }

    // 1. Background service has the Gemini key and answers -> ok, not missing.
    let doc_ok = run_case(
        "status-daemon-has-key",
        Some((
            200,
            serde_json::json!({
                "lanes": [{ "id": "g-key", "ready": true, "not_ready_reason": null }]
            })
            .to_string(),
        )),
    );
    assert_eq!(doc_ok["running"], true, "{doc_ok}");
    assert_eq!(doc_ok["lanes"][0]["status"], "ok", "{doc_ok}");
    assert!(doc_ok["lanes"][0]["note"].is_null(), "{doc_ok}");

    // 2. Background service itself is missing the key -> warn.
    let doc_missing = run_case(
        "status-daemon-missing-key",
        Some((
            200,
            serde_json::json!({
                "lanes": [{ "id": "g-key", "ready": false, "not_ready_reason": "the key variable DEMO_DAEMON_ONLY_KEY is not set" }]
            })
            .to_string(),
        )),
    );
    assert_eq!(doc_missing["lanes"][0]["status"], "warn", "{doc_missing}");
    assert!(
        doc_missing["lanes"][0]["note"]
            .as_str()
            .unwrap_or("")
            .contains("API key missing"),
        "{doc_missing}"
    );

    // 3. Running daemon does not answer /api/models/order -> clarify 'in this terminal'.
    let doc_fallback = run_case("status-daemon-no-order", None);
    assert_eq!(doc_fallback["lanes"][0]["status"], "warn", "{doc_fallback}");
    assert!(
        doc_fallback["lanes"][0]["note"]
            .as_str()
            .unwrap_or("")
            .contains("in this terminal"),
        "{doc_fallback}"
    );
}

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
    cmd.args(args)
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("EVA_HOME", &scratch.eva_home)
        .env("HOME", &scratch.home)
        .env("USERPROFILE", &scratch.home)
        .env("XDG_CONFIG_HOME", scratch.home.join(".config"))
        .env("XDG_DATA_HOME", scratch.home.join(".local/share"))
        .env("NO_COLOR", "1")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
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
        assert!(stdout.contains("demo-project"), "stdout:\n{stdout}");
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
        assert!(
            stdout.contains("reads its settings when it starts"),
            "missing daemon restart hint:\n{stdout}"
        );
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
bind = \"127.0.0.1\"
port = 18790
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
    assert!(String::from_utf8_lossy(&off.stdout).contains("reads its settings when it starts"));
    assert_preserved("off");

    // on
    let on = run_eva(&scratch, &["lanes", "on", "gamma"], &[]);
    assert!(on.status.success(), "stderr: {}", String::from_utf8_lossy(&on.stderr));
    assert!(String::from_utf8_lossy(&on.stdout).contains("reads its settings when it starts"));
    assert_preserved("on");

    // move --first
    let mv1 = run_eva(&scratch, &["lanes", "move", "gamma", "--first"], &[]);
    assert!(mv1.status.success(), "stderr: {}", String::from_utf8_lossy(&mv1.stderr));
    assert!(String::from_utf8_lossy(&mv1.stdout).contains("reads its settings when it starts"));
    assert_preserved("move --first");

    // move --after
    let mv2 = run_eva(&scratch, &["lanes", "move", "gamma", "--after", "alpha"], &[]);
    assert!(mv2.status.success(), "stderr: {}", String::from_utf8_lossy(&mv2.stderr));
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

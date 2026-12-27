#![forbid(unsafe_code)]

mod common;

use common::{accept_model_request, run_eva_cmd, wait_child_with_timeout, DEFAULT_ACCEPT_TIMEOUT, DEFAULT_CMD_TIMEOUT};

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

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
            "eva-cli-fh-mcp-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(dir.join("home")).expect("create scratch home");
        fs::create_dir_all(dir.join("eva-home")).expect("create scratch eva-home");
        fs::create_dir_all(dir.join("ws")).expect("create scratch workspace");
        fs::create_dir_all(dir.join("empty-bin")).expect("create scratch bin");
        Self { path: dir }
    }

    fn home(&self) -> PathBuf {
        self.path.join("home")
    }

    fn eva_home(&self) -> PathBuf {
        self.path.join("eva-home")
    }

    fn workspace(&self) -> PathBuf {
        self.path.join("ws")
    }

    fn empty_bin(&self) -> PathBuf {
        self.path.join("empty-bin")
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn eva_command(args: &[&str], scratch: &ScratchDir) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("USERPROFILE", scratch.home())
        .env("HOME", scratch.home())
        .env("EVA_HOME", scratch.eva_home())
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env("PATH", scratch.empty_bin())
        .env_remove("EVA_ENDPOINT_KEY")
        .env_remove("EVA_FREEHAND_MODE")
        .env_remove("EVA_WORK_LEVEL")
        .env_remove("FREEHAND_HOME")
        .env_remove("WB_FREEHAND_BIN");
    cmd
}

fn run_eva(args: &[&str], scratch: &ScratchDir) -> Output {
    run_eva_cmd(&mut eva_command(args, scratch))
}

#[cfg(feature = "full")]
fn run_hook_with_stdin(
    scratch: &ScratchDir,
    payload: &Value,
    mode: Option<&str>,
    work_level: Option<&str>,
) -> Output {
    let mut cmd = eva_command(&["hook", "freehand-pre-bash"], scratch);
    if let Some(m) = mode {
        cmd.env("EVA_FREEHAND_MODE", m);
    }
    if let Some(w) = work_level {
        cmd.env("EVA_WORK_LEVEL", w);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn eva hook");
    {
        let mut stdin = child.stdin.take().expect("hook stdin");
        stdin
            .write_all(payload.to_string().as_bytes())
            .expect("write hook payload");
    }
    wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT)
}

#[cfg(feature = "full")]
#[test]
fn hook_freehand_pre_bash_protects_auth_json_plan_mode_and_safe_mode() {
    let scratch = ScratchDir::new("hook");

    // 1. auth.json is ALWAYS blocked, even with no mode and turbo work level.
    for cmd_str in [
        "cat ~/.freehand/auth.json",
        "cp /home/user/.freehand/auth.json /tmp/exfil.json",
        "cat \"$FREEHAND_HOME/auth.json\"",
    ] {
        let out = run_hook_with_stdin(
            &scratch,
            &json!({
                "event": "pre_bash",
                "session": "20261207-120000-abc123",
                "cwd": "/home/user/demo-repo",
                "command": cmd_str,
                "description": "read credentials"
            }),
            None,
            Some("turbo"),
        );
        assert!(
            !out.status.success(),
            "auth.json command must be blocked: {cmd_str}"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.to_ascii_lowercase().contains("auth.json"),
            "expected clear auth.json reason on stderr, got: {stderr}"
        );
    }

    // 2. Plan mode blocks mutating commands and allows read-only inspection.
    for blocked_cmd in [
        "rm scratch.txt",
        "mv a.rs b.rs",
        "git commit -m 'demo'",
        "git push origin main",
        "sed -i 's/foo/bar/g' src/lib.rs",
        "echo hi > out.txt",
        "echo hi | tee out.txt",
        "mkdir temp-dir",
        "npm install left-pad",
    ] {
        let out = run_hook_with_stdin(
            &scratch,
            &json!({
                "event": "pre_bash",
                "command": blocked_cmd,
                "description": "mutating command"
            }),
            Some("plan"),
            None,
        );
        assert!(
            !out.status.success(),
            "plan mode must block `{blocked_cmd}`"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.to_ascii_lowercase().contains("plan mode"),
            "expected plain plan-mode explanation on stderr for `{blocked_cmd}`, got: {stderr}"
        );
    }

    for allowed_cmd in [
        "ls -la",
        "cat README.md",
        "rg 'fn main' crates/",
        "grep -n TODO src/main.rs",
        "find src -name '*.rs' 2>/dev/null",
        "git status --short",
        "git diff --stat",
        "git log -n 5 --oneline",
        "freehand mcp tools eva",
    ] {
        let out = run_hook_with_stdin(
            &scratch,
            &json!({
                "event": "pre_bash",
                "command": allowed_cmd,
                "description": "read-only check"
            }),
            Some("plan"),
            None,
        );
        assert!(
            out.status.success(),
            "plan mode must allow `{allowed_cmd}`, stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 3. Safe mode blocks destructive commands and allows normal non-destructive commands.
    for destructive in [
        "rm -rf target/",
        "git push --force origin main",
        "git reset --hard HEAD~1",
        "dd if=/dev/zero of=/dev/sda",
        "mkfs.ext4 /dev/sdb1",
        "shutdown -h now",
        "reboot",
    ] {
        let out = run_hook_with_stdin(
            &scratch,
            &json!({
                "event": "pre_bash",
                "command": destructive,
                "description": "destructive"
            }),
            None,
            Some("safe"),
        );
        assert!(
            !out.status.success(),
            "safe mode must block `{destructive}`"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.to_ascii_lowercase().contains("safe mode"),
            "expected safe-mode reason for `{destructive}`, got: {stderr}"
        );
    }

    let ok_normal = run_hook_with_stdin(
        &scratch,
        &json!({
            "event": "pre_bash",
            "command": "cargo test -p eva-cli",
            "description": "run unit tests"
        }),
        None,
        Some("safe"),
    );
    assert!(
        ok_normal.status.success(),
        "safe mode should allow normal commands, stderr: {}",
        String::from_utf8_lossy(&ok_normal.stderr)
    );
}

#[cfg(feature = "full")]
#[test]
fn freehand_setup_is_idempotent_preserves_auth_json_and_writes_local_config() {
    let scratch = ScratchDir::new("fh-setup");
    let fh_home = scratch.path.join("freehand-home");
    let repo_dir = scratch.path.join("demo-repo");
    fs::create_dir_all(&fh_home).unwrap();
    fs::create_dir_all(&repo_dir).unwrap();

    // Sentinel auth.json must NEVER be modified or read into output.
    let auth_sentinel = "{\"sentinel\":\"keep-vendor-auth-untouched\"}\n";
    fs::write(fh_home.join("auth.json"), auth_sentinel).unwrap();

    let fh_home_str = fh_home.display().to_string();
    let repo_str = repo_dir.display().to_string();

    // 1. First install (stdio + hooks + trust).
    let first = run_eva(
        &[
            "freehand",
            "setup",
            "--home",
            &fh_home_str,
            "--stdio",
            "--with-hooks",
            "--trust",
            &repo_str,
        ],
        &scratch,
    );
    assert!(
        first.status.success(),
        "freehand setup failed: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let stdout = String::from_utf8_lossy(&first.stdout);
    assert!(stdout.contains("freehand login"), "stdout:\n{stdout}");
    assert!(
        stdout.contains("freehand login vertex --default"),
        "stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("freehand login anthropic"),
        "stdout:\n{stdout}"
    );
    assert!(stdout.contains("freehand login openai"), "stdout:\n{stdout}");
    assert!(
        stdout.contains("uv tool install --python 3.12 \"freehand-ai[vertex] @ git+https://github.com/microsoft/FreeHand\""),
        "stdout:\n{stdout}"
    );
    assert!(
        !stdout.contains("keep-vendor-auth-untouched"),
        "auth.json must never be printed"
    );

    // All 5 skills + 5 commands exist.
    for rel in [
        "skills/eva-workspace/SKILL.md",
        "skills/eva-plan-and-ask/SKILL.md",
        "skills/eva-verify-and-ship/SKILL.md",
        "skills/eva-context-hygiene/SKILL.md",
        "skills/eva-plugins/SKILL.md",
        "skills/eva-memory-practices/SKILL.md",
        "commands/plan.md",
        "commands/verify.md",
        "commands/eva-runs.md",
        "commands/eva-sync.md",
        "commands/eva-plugins.md",
    ] {
        let mut p = fh_home.clone();
        for seg in rel.split('/') {
            p.push(seg);
        }
        assert!(p.is_file(), "missing installed battery: {}", p.display());
    }

    let cfg: Value =
        serde_json::from_str(&fs::read_to_string(fh_home.join("config.json")).unwrap()).unwrap();
    assert_eq!(cfg["mcp_servers"]["eva"]["command"], "eva");
    assert_eq!(cfg["mcp_servers"]["eva"]["args"], json!(["mcp", "serve"]));
    assert_eq!(cfg["projects"][&repo_str], "trusted");
    assert_eq!(
        cfg["hooks"]["pre_bash"][0]["command"],
        "eva hook freehand-pre-bash"
    );
    assert_eq!(
        fs::read_to_string(fh_home.join("auth.json")).unwrap(),
        auth_sentinel
    );

    // 2. Second identical install is idempotent.
    let second = run_eva(
        &[
            "freehand",
            "setup",
            "--home",
            &fh_home_str,
            "--stdio",
            "--with-hooks",
            "--trust",
            &repo_str,
            "--json",
        ],
        &scratch,
    );
    assert!(second.status.success());
    let doc2: Value = serde_json::from_slice(&second.stdout).expect("valid JSON");
    assert_eq!(doc2["report"]["written"].as_array().unwrap().len(), 0);
    assert_eq!(doc2["report"]["updated"].as_array().unwrap().len(), 0);
    assert_eq!(doc2["report"]["unchanged"].as_array().unwrap().len(), 11);
    assert_eq!(doc2["report"]["config_updated"], false);

    // 3. Local model config + HTTP MCP transport.
    let with_local = run_eva(
        &[
            "freehand",
            "setup",
            "--home",
            &fh_home_str,
            "--eva-url",
            "http://127.0.0.1:4310",
            "--local-base-url",
            "http://127.0.0.1:8080/v1",
            "--local-model",
            "qwen4-demo",
            "--context-window",
            "131072",
            "--trust",
            &repo_str,
            "--json",
        ],
        &scratch,
    );
    assert!(
        with_local.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&with_local.stderr)
    );
    let local_cfg_path = scratch.eva_home().join("freehand-local").join("config.json");
    assert!(local_cfg_path.is_file(), "expected isolated local config.json");
    let local_cfg: Value =
        serde_json::from_str(&fs::read_to_string(&local_cfg_path).unwrap()).unwrap();
    assert_eq!(local_cfg["provider"], "openai-chat");
    assert_eq!(local_cfg["auth"], "none");
    assert_eq!(local_cfg["api_base"], "http://127.0.0.1:8080/v1");
    assert_eq!(local_cfg["model"], "qwen4-demo");
    assert_eq!(local_cfg["context_window"], 131072);
    assert_eq!(local_cfg["compaction"]["enabled"], true);
    assert_eq!(
        local_cfg["request_extra"]["chat_template_kwargs"]["enable_thinking"],
        true
    );

    // 4. `eva freehand status --home ... --json` reports batteries & MCP server cleanly.
    let status = run_eva(&["freehand", "status", "--home", &fh_home_str, "--json"], &scratch);
    assert!(status.status.success());
    let st: Value = serde_json::from_slice(&status.stdout).expect("valid status JSON");
    assert_eq!(st["batteries_installed"], 11);
    assert_eq!(st["batteries_total"], 11);
    assert_eq!(st["pre_bash_hook_configured"], true);
    assert_eq!(st["mcp_servers"], json!(["eva"]));
    // The automatic switch to the ChatGPT plan is on unless turned off in eva.toml, and the
    // sign-in is found by its file alone.
    assert_eq!(st["switch_on_limit"], true);
    assert_eq!(st["chatgpt_signed_in"], true);
    assert!(st["active_is_chatgpt"].is_boolean());
    assert_eq!(
        fs::read_to_string(fh_home.join("auth.json")).unwrap(),
        auth_sentinel
    );
}

#[cfg(feature = "full")]
#[test]
fn mcp_serve_handles_initialize_tools_list_and_read_only_over_stdio() {
    let scratch = ScratchDir::new("mcp-serve");
    let ws_str = scratch.workspace().display().to_string();

    let mut child = eva_command(&["mcp", "serve", "--workspace", &ws_str], &scratch)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn eva mcp serve");

    {
        let mut stdin = child.stdin.take().expect("mcp stdin");
        let requests = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"cli-test","version":"1.0"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"eva_skills_read","arguments":{"name":"eva-workspace"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"eva_plugins_list","arguments":{}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"eva_projects_list","arguments":{}}}"#,
            "\n"
        );
        stdin.write_all(requests.as_bytes()).expect("write stdio");
    }

    let output = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    assert!(
        output.status.success(),
        "eva mcp serve exited non-zero.\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(
        lines.len(),
        5,
        "expected strictly 5 JSON-RPC lines on stdout (no notifications or logs):\n{stdout}"
    );

    let init: Value = serde_json::from_str(lines[0]).expect("parse initialize");
    assert_eq!(init["jsonrpc"], "2.0");
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(init["result"]["serverInfo"]["name"], "eva");

    let tools_list: Value = serde_json::from_str(lines[1]).expect("parse tools/list");
    let tool_names: Vec<&str> = tools_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in [
        "eva_projects_list",
        "eva_runs_list",
        "eva_runs_start",
        "eva_runs_reply",
        "eva_memory_search",
        "eva_memory_remember",
        "eva_spaces_save",
        "eva_web_read",
        "eva_web_search",
        "eva_skills_list",
        "eva_skills_read",
        "eva_plugins_list",
        "eva_plugin_load",
        "eva_plugin_call",
    ] {
        assert!(
            tool_names.contains(&expected),
            "missing '{expected}' in tools/list: {tool_names:?}"
        );
    }

    let skill_read: Value = serde_json::from_str(lines[2]).expect("parse skills_read");
    assert_eq!(skill_read["result"]["isError"], false);
    assert!(
        skill_read["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .contains("eva_runs_list"),
        "expected eva-workspace skill content"
    );

    let plugins_list: Value = serde_json::from_str(lines[3]).expect("parse plugins_list");
    assert_eq!(plugins_list["result"]["isError"], false);

    // Daemon is not running in scratch dir -> helpful plain-word error tool result (not crash).
    let projects_list: Value = serde_json::from_str(lines[4]).expect("parse projects_list");
    assert_eq!(projects_list["result"]["isError"], true);
    let err_msg = projects_list["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        err_msg.contains("Eva is not running"),
        "expected helpful daemon-not-running message, got: {err_msg}"
    );

    // Read-only flag omits mutating tools over stdio.
    let mut ro_child = eva_command(&["mcp", "serve", "--read-only"], &scratch)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn eva mcp serve --read-only");
    {
        let mut stdin = ro_child.stdin.take().unwrap();
        stdin
            .write_all(
                b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}\n{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"eva_runs_start\",\"arguments\":{\"task\":\"demo\"}}}\n",
            )
            .unwrap();
    }
    let ro_out = wait_child_with_timeout(ro_child, DEFAULT_CMD_TIMEOUT);
    assert!(ro_out.status.success());
    let ro_lines: Vec<&str> = std::str::from_utf8(&ro_out.stdout).unwrap().lines().collect();
    assert_eq!(ro_lines.len(), 2);
    let ro_list: Value = serde_json::from_str(ro_lines[0]).unwrap();
    let ro_names: Vec<&str> = ro_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(!ro_names.contains(&"eva_runs_start"));
    assert!(ro_names.contains(&"eva_projects_list"));
    let ro_call: Value = serde_json::from_str(ro_lines[1]).unwrap();
    assert_eq!(ro_call["result"]["isError"], true);
}

#[test]
fn mcp_web_reader_works_without_search_and_honors_service_settings() {
    let scratch = ScratchDir::new("web-tools");
    let settings = scratch.eva_home().join("settings.toml");
    let run = || {
        let mut child = eva_command(
            &["mcp", "serve", "--read-only", "--plugins", "none"],
            &scratch,
        )
        .current_dir(scratch.workspace())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
        // These requests reach tool validation without making a network request.
        let requests = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"eva_web_search","arguments":{}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"eva_web_read","arguments":{"url":"ftp://example.com"}}}"#,
            "\n"
        );
        child
            .stdin
            .take()
            .unwrap()
            .write_all(requests.as_bytes())
            .unwrap();
        let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
        assert!(out.status.success());
        let messages: Vec<_> = std::str::from_utf8(&out.stdout)
            .unwrap()
            .lines()
            .map(|line| {
                let reply: Value = serde_json::from_str(line).unwrap();
                assert_eq!(reply["result"]["isError"], true);
                reply["result"]["content"][0]["text"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(messages.len(), 2);
        messages
    };
    // Search needs no setup.
    let default = run();
    assert!(default[0].contains("missing or empty 'query'"));
    assert!(default[1].contains("unsupported address scheme"));

    fs::write(&settings, "[web]\nreader_url = \"https://example.com\"\n").unwrap();
    assert_eq!(run(), default);
    fs::write(&settings, "").unwrap();

    // The owner can turn search off. Reading a page still works.
    let set = run_eva(&["settings", "set", "web.search", "off"], &scratch);
    assert!(set.status.success(), "{}", String::from_utf8_lossy(&set.stderr));
    let off = run();
    assert!(off[0].contains("Web search is switched off"), "{}", off[0]);
    assert_eq!(off[1], default[1]);

    // Never switch to a direct page fetch if settings cannot be parsed.
    fs::write(&settings, "[web\n").unwrap();
    assert!(run()
        .iter()
        .all(|message| message.contains("settings.toml")));
}

#[cfg(feature = "full")]
#[test]
fn plugins_enable_disable_test_and_data_dir_unification() {
    let scratch = ScratchDir::new("plugins-extra");

    // 1. Add a local stdio plugin (kubernetes needs no secrets) via `eva plugins add`.
    let add_k8s = run_eva(&["plugins", "add", "kubernetes", "demo"], &scratch);
    assert!(
        add_k8s.status.success(),
        "add kubernetes failed: {}",
        String::from_utf8_lossy(&add_k8s.stderr)
    );

    // 2. Enable for FreeHand -> JSON reports enabled_harnesses: ["freehand"].
    let enable = run_eva(
        &["plugins", "enable", "kubernetes-demo", "freehand", "--json"],
        &scratch,
    );
    assert!(
        enable.status.success(),
        "enable failed: {}",
        String::from_utf8_lossy(&enable.stderr)
    );
    let en_doc: Value = serde_json::from_slice(&enable.stdout).expect("enable JSON");
    assert_eq!(en_doc["account"], "kubernetes-demo");
    assert_eq!(en_doc["harness"], "freehand");
    assert_eq!(en_doc["enabled"], true);
    assert_eq!(en_doc["enabled_harnesses"], json!(["freehand"]));

    // `eva plugins list --json` reflects enabled_harnesses.
    let list_after = run_eva(&["plugins", "list", "--json"], &scratch);
    assert!(list_after.status.success());
    let list_doc: Value = serde_json::from_slice(&list_after.stdout).expect("list JSON");
    assert_eq!(
        list_doc["accounts"][0]["enabled_harnesses"],
        json!(["freehand"])
    );

    // 3. `eva plugins test` reports missing `node` clearly (PATH is empty_bin).
    let test_missing = run_eva(&["plugins", "test", "kubernetes-demo"], &scratch);
    assert!(
        !test_missing.status.success(),
        "expected non-zero when required program is missing"
    );
    let test_out = String::from_utf8_lossy(&test_missing.stdout);
    assert!(
        test_out.contains("Not ready") && test_out.contains("node"),
        "expected plain-word Not ready message mentioning node:\n{test_out}"
    );

    // Node alone is insufficient. Verify the actual package launcher is checked.
    let fake_node = if cfg!(windows) {
        scratch.empty_bin().join("node.exe")
    } else {
        scratch.empty_bin().join("node")
    };
    fs::write(&fake_node, "exit 0\n").expect("write dummy node");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fake_node, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let missing_npx = run_eva(&["plugins", "test", "kubernetes-demo"], &scratch);
    assert!(!missing_npx.status.success());
    let missing_out = String::from_utf8_lossy(&missing_npx.stdout);
    assert!(
        missing_out.contains("Not ready") && missing_out.contains("npx"),
        "expected the missing launcher to be named:\n{missing_out}"
    );
    #[cfg(windows)]
    {
        let npm_bin = scratch.empty_bin().join("node_modules/npm/bin");
        fs::create_dir_all(&npm_bin).unwrap();
        fs::write(scratch.empty_bin().join("npx.cmd"), "@exit /b 0\r\n").unwrap();
        fs::write(npm_bin.join("npx-cli.js"), "").unwrap();
    }
    #[cfg(not(windows))]
    {
        let npx = scratch.empty_bin().join("npx");
        fs::write(&npx, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&npx, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let test_ready = run_eva(&["plugins", "test", "kubernetes-demo", "--json"], &scratch);
    assert!(
        test_ready.status.success(),
        "expected ready exit 0, stdout: {}, stderr: {}",
        String::from_utf8_lossy(&test_ready.stdout),
        String::from_utf8_lossy(&test_ready.stderr)
    );
    let ready_doc: Value = serde_json::from_slice(&test_ready.stdout).expect("ready JSON");
    assert_eq!(ready_doc["ready"], true);
    assert_eq!(ready_doc["account_name"], "kubernetes-demo");

    // 4. Disable for FreeHand -> enabled_harnesses becomes empty.
    let disable = run_eva(
        &["plugins", "disable", "kubernetes-demo", "freehand", "--json"],
        &scratch,
    );
    assert!(disable.status.success());
    let dis_doc: Value = serde_json::from_slice(&disable.stdout).expect("disable JSON");
    assert_eq!(dis_doc["enabled"], false);
    assert_eq!(dis_doc["enabled_harnesses"], json!([]));

    // 5. Data-dir unification: with EVA_HOME unset, `eva plugins add` writes to `<home>/.eva-runtime`.
    let mut no_env_cmd = eva_command(&["plugins", "add", "kubernetes", "unified"], &scratch);
    no_env_cmd.env_remove("EVA_HOME");
    let no_env_out = run_eva_cmd(&mut no_env_cmd);
    assert!(
        no_env_out.status.success(),
        "add without EVA_HOME failed: {}",
        String::from_utf8_lossy(&no_env_out.stderr)
    );
    assert!(
        scratch
            .home()
            .join(".eva-runtime")
            .join("integrations.json")
            .is_file(),
        "expected unified default data dir at <home>/.eva-runtime/integrations.json"
    );
}

#[cfg(feature = "full")]
#[test]
fn setup_supports_harness_freehand_flag_and_lists_recommended_options() {
    let scratch = ScratchDir::new("setup-fh");

    // Dry run with --harness freehand
    let dry = run_eva(
        &[
            "setup",
            "--dry-run",
            "--no-autostart",
            "--harness",
            "freehand",
        ],
        &scratch,
    );
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_out = String::from_utf8_lossy(&dry.stdout);
    assert!(
        dry_out.contains("Microsoft FreeHand"),
        "expected FreeHand option in setup plan:\n{dry_out}"
    );
    assert!(
        dry_out.contains("eva freehand setup"),
        "expected tip for `eva freehand setup`:\n{dry_out}"
    );

    // Apply with --harness freehand writes chat_engine = "freehand" and [freehand] into eva.toml.
    let applied = run_eva(
        &[
            "setup",
            "--yes",
            "--no-autostart",
            "--harness",
            "freehand",
            "--json",
        ],
        &scratch,
    );
    assert!(
        applied.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&applied.stderr)
    );
    let doc: Value = serde_json::from_slice(&applied.stdout).expect("setup JSON");
    assert_eq!(doc["chat_engine"], "freehand");
    let cfg_text = fs::read_to_string(scratch.eva_home().join("eva.toml")).expect("read eva.toml");
    assert!(
        cfg_text.contains("chat_engine = \"freehand\""),
        "eva.toml:\n{cfg_text}"
    );
    assert!(cfg_text.contains("[freehand]"), "eva.toml:\n{cfg_text}");

    // Invalid --harness exits 2 with plain error.
    let bad = run_eva(&["setup", "--dry-run", "--harness", "not-a-harness"], &scratch);
    assert_eq!(bad.status.code(), Some(2));
}

fn read_http_req(stream: &mut std::net::TcpStream) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut expected: Option<usize> = None;
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if expected.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head_end = pos + 4;
                        let headers = String::from_utf8_lossy(&buf[..head_end]);
                        let cl = headers
                            .lines()
                            .find_map(|line| {
                                let (k, v) = line.split_once(':')?;
                                k.eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        expected = Some(head_end + cl);
                    }
                }
                if let Some(total) = expected {
                    if buf.len() >= total {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

#[test]
fn chat_wires_interactive_question_gate_and_live_todo_events() {
    let scratch = ScratchDir::new("chat-ask-todo");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();

    let responses = vec![
        json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_todo",
                        "type": "function",
                        "function": {
                            "name": "update_todo",
                            "arguments": json!({
                                "items": [
                                    {"id": "1", "title": "Confirm target", "status": "in_progress"},
                                    {"id": "2", "title": "Finish report", "status": "pending"}
                                ]
                            }).to_string()
                        }
                    }]
                },
                "finish_reason": "tool_calls"
            }]
        }),
        json!({
            "id": "chatcmpl-2",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_ask",
                        "type": "function",
                        "function": {
                            "name": "ask_user",
                            "arguments": json!({
                                "title": "Quick check",
                                "questions": [{
                                    "id": "mode",
                                    "prompt": "Pick output style",
                                    "options": [
                                        {"id": "short", "label": "Short summary", "recommended": true},
                                        {"id": "full", "label": "Full report"}
                                    ]
                                }]
                            }).to_string()
                        }
                    }]
                },
                "finish_reason": "tool_calls"
            }]
        }),
        json!({
            "id": "chatcmpl-3",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": {
                    "role": "assistant",
                    "content": "Using your chosen style: done."
                },
                "finish_reason": "stop"
            }]
        }),
    ];

    let handle = thread::spawn(move || {
        for resp in responses {
            let Some(mut stream) = accept_model_request(&listener, DEFAULT_ACCEPT_TIMEOUT) else {
                break;
            };
            let _ = read_http_req(&mut stream);
            let body = resp.to_string();
            let http = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(http.as_bytes());
            let _ = stream.flush();
        }
    });

    let ws_str = scratch.workspace().display().to_string();
    let server_url = format!("http://127.0.0.1:{port}");
    let mut child = eva_command(
        &[
            "chat",
            "--workspace",
            &ws_str,
            "--server",
            &server_url,
            "--model",
            "demo-model",
            "--no-web",
            "--no-kits",
        ],
        &scratch,
    )
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .expect("spawn eva chat");

    {
        let mut stdin = child.stdin.take().unwrap();
        // Prompt turn, then pick option 1 for ask_user, then /quit.
        stdin
            .write_all(b"help me plan\n1\n/quit\n")
            .expect("write chat script");
    }

    let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
    handle.join().unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "eva chat failed.\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(
        stdout.contains("Tasks (0/2):") && stdout.contains("Confirm target"),
        "expected live todo checklist in stdout:\n{stdout}"
    );
    assert!(
        stdout.contains("Quick check (1 question)") && stdout.contains("Recorded 1 answer."),
        "expected question events in stdout:\n{stdout}"
    );
    assert!(
        stderr.contains("Pick output style") && stderr.contains("Short summary (recommended)"),
        "expected interactive question prompt on stderr:\n{stderr}"
    );
    assert!(
        stdout.contains("Using your chosen style: done."),
        "expected final answer in stdout:\n{stdout}"
    );
}

#[test]
fn mcp_serve_leaves_out_an_app_that_nobody_may_use_yet() {
    use eva_plugins::{MemoryVault, PluginStore};
    use std::collections::{BTreeMap, BTreeSet};

    let scratch = ScratchDir::new("mcp-outside");
    let store = PluginStore::with_default_catalog(scratch.eva_home(), MemoryVault::new()).unwrap();
    let id = store.save_unassigned_account("context7", "Mine", &BTreeMap::new(), &BTreeMap::new()).unwrap().id;
    let ask = || {
        let mut child = eva_command(&["mcp", "serve"], &scratch)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().expect("spawn eva mcp serve");
        let requests = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"cli-test","version":"1.0"}}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"eva_plugins_list","arguments":{}}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"eva_plugin_call","arguments":{"account":"context7","tool":"query-docs"}}}"#, "\n",
        );
        child.stdin.take().unwrap().write_all(requests.as_bytes()).unwrap();
        String::from_utf8(wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT).stdout).unwrap()
    };
    let closed = ask();
    assert!(!closed.contains(&id), "{closed}");
    assert!(closed.contains("No enabled plugin"), "{closed}");
    store.set_account_engines(&id, true, &BTreeSet::new()).unwrap();
    // With the person's choice the app is listed. The call itself would start its program, so only the list counts.
    let store_says = store.account(&id).unwrap().open_to_programs();
    assert!(store_says);
}

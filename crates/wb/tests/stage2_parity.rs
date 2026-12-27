use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "wb-stage2-{label}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn git_in(repo: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-C", &repo.to_string_lossy()])
        .args(args)
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_git_repo(label: &str) -> (PathBuf, PathBuf) {
    let root = temp_dir(label);
    let repo = root.join("demo-repo");
    fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-b", "main"]);
    git_in(&repo, &["config", "user.name", "Test User"]);
    git_in(&repo, &["config", "user.email", "user@example.com"]);
    fs::write(repo.join("app.txt"), "GOOD\n").unwrap();
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-m", "initial commit"]);
    (root, repo)
}

fn run_wb(home: &Path, args: &[&str], extra_env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_wb"));
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("USERPROFILE", home)
        .env("EVA_HOME", home)
        .env_remove("WB_CRITIC")
        .env_remove("WB_REVIEWERS")
        .env_remove("WB_NEGATIVE_TEST")
        .env_remove("WB_REPLAY_SCRIPT")
        .env_remove("WB_REPLAY_CAPTURE");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.output().expect("spawn wb")
}

fn write_script(dir: &Path, name: &str, body: Value) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, serde_json::to_string_pretty(&body).unwrap()).unwrap();
    p
}

#[test]
fn policy_file_enforces_size_limits_forbidden_commands_and_protected_paths() {
    let (root, repo) = init_git_repo("policy-e2e");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // Create default <repo>/.workbench-cli/policy.toml
    fs::create_dir_all(repo.join(".workbench-cli")).unwrap();
    fs::write(
        repo.join(".workbench-cli/policy.toml"),
        r#"
forbidden_commands = ["rm -rf /", "git push --force"]
max_changed_files = 1
max_changed_lines = 4
protected_paths = ["gates/**"]
"#,
    )
    .unwrap();

    // 1. Preflight blocks forbidden verify_cmd
    let ok_script = write_script(
        &root,
        "ok.json",
        json!({
            "build": [{ "content": "ok", "write_files": { "a.txt": "hi\n" } }]
        }),
    );
    let out_vc = run_wb(
        &home,
        &[
            "run",
            "Forbidden verify cmd",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--verify-cmd",
            "git push --force origin main",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &ok_script.to_string_lossy())],
    );
    assert!(!out_vc.status.success(), "expected forbidden verify_cmd to fail preflight");
    let vc_body = String::from_utf8_lossy(&out_vc.stdout);
    assert!(
        vc_body.contains("git push --force"),
        "expected plain-word rule in error: {vc_body}"
    );

    // 2. Blocks in dark mode when max_changed_files is exceeded
    let two_files_script = write_script(
        &root,
        "two_files.json",
        json!({
            "build": [{
                "content": "touched two files",
                "write_files": { "f1.txt": "a\n", "f2.txt": "b\n" }
            }]
        }),
    );
    let out_files = run_wb(
        &home,
        &[
            "run",
            "Too many files",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &two_files_script.to_string_lossy())],
    );
    assert_eq!(out_files.status.code(), Some(1));
    let vf: Value = serde_json::from_slice(&out_files.stdout).expect("json");
    assert_eq!(vf["status"], "blocked");
    assert_eq!(vf["guard_findings"][0]["kind"], "max_changed_files");

    // 3. Blocks in dark mode when max_changed_lines is exceeded
    let many_lines_script = write_script(
        &root,
        "many_lines.json",
        json!({
            "build": [{
                "content": "too many lines",
                "write_files": { "big.txt": "1\n2\n3\n4\n5\n6\n" }
            }]
        }),
    );
    let out_lines = run_wb(
        &home,
        &[
            "run",
            "Too many lines",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &many_lines_script.to_string_lossy())],
    );
    assert_eq!(out_lines.status.code(), Some(1));
    let vl: Value = serde_json::from_slice(&out_lines.stdout).expect("json");
    assert_eq!(vl["status"], "blocked");
    assert_eq!(vl["guard_findings"][0]["kind"], "max_changed_lines");

    // 4. Blocks forbidden command observed during build
    let bad_cmd_script = write_script(
        &root,
        "bad_cmd.json",
        json!({
            "build": [{
                "content": "ran forbidden command",
                "commands": ["rm -rf /tmp/scratch"],
                "write_files": { "ok.txt": "hi\n" }
            }]
        }),
    );
    let out_cmd = run_wb(
        &home,
        &[
            "run",
            "Forbidden cmd",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &bad_cmd_script.to_string_lossy())],
    );
    assert_eq!(out_cmd.status.code(), Some(1));
    let vcmd: Value = serde_json::from_slice(&out_cmd.stdout).expect("json");
    assert_eq!(vcmd["status"], "blocked");
    assert_eq!(vcmd["guard_findings"][0]["kind"], "forbidden_command");

    // 5. Override --policy-file merges protected_paths with CLI --protect
    let override_policy = root.join("override-policy.toml");
    fs::write(
        &override_policy,
        "protected_paths = [\"config/**\"]\n",
    )
    .unwrap();
    let touch_config_script = write_script(
        &root,
        "touch_config.json",
        json!({
            "build": [{
                "content": "edited config",
                "write_files": { "config/app.toml": "k = 1\n" }
            }]
        }),
    );
    let out_ov = run_wb(
        &home,
        &[
            "run",
            "Override policy protected path",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--protect",
            "docs/**",
            "--policy-file",
            &override_policy.to_string_lossy(),
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &touch_config_script.to_string_lossy())],
    );
    assert_eq!(out_ov.status.code(), Some(1));
    let vov: Value = serde_json::from_slice(&out_ov.stdout).expect("json");
    assert_eq!(vov["status"], "blocked");
    assert_eq!(vov["guard_findings"][0]["kind"], "protected_path");
    assert_eq!(vov["guard_findings"][0]["path"], "config/app.toml");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn auto_detect_runs_executable_gates_run_sh_and_returns_not_run_for_empty_repo() {
    // 1. Repo with executable gates/run.sh (Unix executable bit + #!/bin/sh)
    #[cfg(unix)]
    {
        let (root1, repo1) = init_git_repo("detect-gates");
        let home1 = root1.join("home");
        fs::create_dir_all(&home1).unwrap();
        fs::create_dir_all(repo1.join("gates")).unwrap();
        let gate = repo1.join("gates/run.sh");
        fs::write(&gate, "#!/bin/sh\necho GATES_OK\nexit 0\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&gate, fs::Permissions::from_mode(0o755)).unwrap();
        }
        git_in(&repo1, &["add", "-A"]);
        git_in(&repo1, &["commit", "-m", "add gates"]);

        let script1 = write_script(
            &root1,
            "edit.json",
            json!({
                "build": [{ "content": "updated app", "write_files": { "note.txt": "ok\n" } }]
            }),
        );
        let out1 = run_wb(
            &home1,
            &[
                "run",
                "Auto detect gates",
                "--repo",
                &repo1.to_string_lossy(),
                "--workflow",
                "sdlc",
                "--mode",
                "dark",
                "--profile",
                "replay",
                "--min-free-ram-gb",
                "0.05",
                "--json",
            ],
            &[("WB_REPLAY_SCRIPT", &script1.to_string_lossy())],
        );
        assert!(out1.status.success());
        let v1: Value = serde_json::from_slice(&out1.stdout).expect("json");
        assert_eq!(v1["status"], "completed");
        assert_eq!(v1["check_outcome"], "pass");
        assert!(v1["check_evidence"].as_str().unwrap_or("").contains("GATES_OK"));
        let _ = fs::remove_dir_all(&root1);
    }

    // 2. Empty repo (only app.txt) returns not_run
    let (root2, repo2) = init_git_repo("detect-empty");
    let home2 = root2.join("home");
    fs::create_dir_all(&home2).unwrap();
    let script2 = write_script(
        &root2,
        "edit.json",
        json!({
            "build": [{ "content": "updated app", "write_files": { "note.txt": "ok\n" } }]
        }),
    );
    let out2 = run_wb(
        &home2,
        &[
            "run",
            "Auto detect empty",
            "--repo",
            &repo2.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &script2.to_string_lossy())],
    );
    assert!(out2.status.success());
    let v2: Value = serde_json::from_slice(&out2.stdout).expect("json");
    assert_eq!(v2["check_outcome"], "not_run");
    let _ = fs::remove_dir_all(&root2);
}

#[test]
fn text_only_builder_applies_clean_blocks_rejects_unsafe_and_skips_when_tools_edited() {
    let (root, repo) = init_git_repo("text-apply-e2e");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // 1. Clean text-only file: block applied when builder made zero tool edits
    let clean_script = write_script(
        &root,
        "text_clean.json",
        json!({
            "build": [{
                "content": "Applied via text block:\n```file:src/hello.txt\nhello from text-only\n```\n"
            }]
        }),
    );
    let out_clean = run_wb(
        &home,
        &[
            "run",
            "Text-only clean apply",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &clean_script.to_string_lossy())],
    );
    assert!(out_clean.status.success());
    let vc: Value = serde_json::from_slice(&out_clean.stdout).expect("json");
    assert_eq!(vc["status"], "completed", "{vc}");
    let branch = vc["branch"].as_str().expect("branch");
    let file_body = git_in(&repo, &["show", &format!("{branch}:src/hello.txt")]);
    assert_eq!(file_body, "hello from text-only");

    // 2. Rejects ../escape traversal
    let escape_script = write_script(
        &root,
        "text_escape.json",
        json!({
            "build": [{
                "content": "```file:../escape.txt\nbad\n```\n"
            }]
        }),
    );
    let out_esc = run_wb(
        &home,
        &[
            "run",
            "Text-only escape",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &escape_script.to_string_lossy())],
    );
    assert_eq!(out_esc.status.code(), Some(1));
    let ve: Value = serde_json::from_slice(&out_esc.stdout).expect("json");
    assert_eq!(ve["status"], "blocked");
    assert_eq!(ve["guard_findings"][0]["kind"], "path_traversal");

    // 3. Rejects secret in file: block before writing
    let fake_secret = format!("{}_{}", "ghp", "abcdef1234567890abcdef123456");
    let secret_script = write_script(
        &root,
        "text_secret.json",
        json!({
            "build": [{
                "content": format!("```file:secret.txt\nkey={fake_secret}\n```\n")
            }]
        }),
    );
    let out_sec = run_wb(
        &home,
        &[
            "run",
            "Text-only secret",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &secret_script.to_string_lossy())],
    );
    assert_eq!(out_sec.status.code(), Some(1));
    let vs: Value = serde_json::from_slice(&out_sec.stdout).expect("json");
    assert_eq!(vs["status"], "blocked");
    assert_eq!(vs["guard_findings"][0]["kind"], "secret_leak");

    // 4. Does NOT apply file: blocks when tool edits already modified files
    let tool_plus_text_script = write_script(
        &root,
        "tool_plus_text.json",
        json!({
            "build": [{
                "content": "```file:ignored.txt\nshould not be written\n```\n",
                "write_files": { "tool.txt": "from tool\n" }
            }]
        }),
    );
    let out_both = run_wb(
        &home,
        &[
            "run",
            "Tool edits suppress text fallback",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_REPLAY_SCRIPT", &tool_plus_text_script.to_string_lossy())],
    );
    assert!(out_both.status.success());
    let vb: Value = serde_json::from_slice(&out_both.stdout).expect("json");
    assert_eq!(vb["status"], "completed", "{vb}");
    let branch2 = vb["branch"].as_str().expect("branch");
    let tree_files = git_in(&repo, &["ls-tree", "-r", "--name-only", branch2]);
    assert!(tree_files.lines().any(|l| l == "tool.txt"), "{tree_files}");
    assert!(
        !tree_files.lines().any(|l| l == "ignored.txt"),
        "text-only fallback must not run when tool edits already modified files: {tree_files}"
    );

    let _ = fs::remove_dir_all(&root);
}

struct MockOpenAiServer {
    port: u16,
    requests: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockOpenAiServer {
    fn start(model_id: &str, response_content: &str) -> Self {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        use std::time::Duration;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let requests = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let req_clone = Arc::clone(&requests);
        let stop_clone = Arc::clone(&stop);
        let model_owned = model_id.to_string();
        let content_owned = response_content.to_string();

        let handle = std::thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = Vec::new();
                        let mut tmp = [0u8; 4096];
                        let mut header_end = None;
                        let mut content_len = 0usize;
                        while let Ok(n) = stream.read(&mut tmp) {
                            if n == 0 {
                                break;
                            }
                            buf.extend_from_slice(&tmp[..n]);
                            if header_end.is_none() {
                                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                    header_end = Some(pos + 4);
                                    let hdr_str = String::from_utf8_lossy(&buf[..pos]);
                                    for line in hdr_str.lines() {
                                        if let Some((k, v)) = line.split_once(':') {
                                            if k.trim().eq_ignore_ascii_case("content-length") {
                                                content_len = v.trim().parse().unwrap_or(0);
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(hend) = header_end {
                                if buf.len() >= hend + content_len {
                                    break;
                                }
                            }
                        }
                        let raw_req = String::from_utf8_lossy(&buf).to_string();
                        let req_line = raw_req.lines().next().unwrap_or("").to_string();
                        let body = header_end
                            .map(|h| String::from_utf8_lossy(&buf[h..]).to_string())
                            .unwrap_or_default();
                        req_clone.lock().unwrap().push((req_line.clone(), body));

                        let json_body = if req_line.contains("/v1/models") {
                            json!({
                                "object": "list",
                                "data": [{ "id": model_owned }]
                            })
                            .to_string()
                        } else {
                            json!({
                                "id": "chatcmpl-mock",
                                "model": model_owned,
                                "choices": [{
                                    "index": 0,
                                    "message": { "role": "assistant", "content": content_owned },
                                    "finish_reason": "stop"
                                }],
                                "usage": {
                                    "prompt_tokens": 12,
                                    "completion_tokens": 8,
                                    "total_tokens": 20
                                }
                            })
                            .to_string()
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            json_body.len(),
                            json_body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            port,
            requests,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for MockOpenAiServer {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[test]
fn batch_after_links_enforce_dependency_order_and_reject_cycles() {
    let (root, repo) = init_git_repo("batch-after");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // 1. Task B depends on Task A (even though B appears first in the JSON array)
    let order_file = write_script(
        &root,
        "batch_order.json",
        json!([
            { "id": "task-b", "after": ["task-a"], "task": "Task B dependent" },
            { "id": "task-a", "task": "Task A prerequisite" },
            { "id": "task-c", "task": "Task C independent" }
        ]),
    );
    let capture_path = root.join("batch_capture.jsonl");
    let out = run_wb(
        &home,
        &[
            "batch",
            &order_file.to_string_lossy(),
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--replay",
            "--workers",
            "2",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_REPLAY_CAPTURE", &capture_path.to_string_lossy())],
    );
    assert!(
        out.status.success(),
        "batch order failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).expect("batch json");
    assert_eq!(v["completed"].as_array().map(|a| a.len()), Some(3), "{v}");
    assert_eq!(v["errors"].as_array().map(|a| a.len()), Some(0), "{v}");

    let cap_raw = fs::read_to_string(&capture_path).expect("capture file");
    let events: Vec<Value> = cap_raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).expect("capture json"))
        .collect();
    let task_a_build_idx = events
        .iter()
        .position(|e| {
            e["role"] == "build"
                && e["prompt"]
                    .as_str()
                    .unwrap_or("")
                    .contains("Task A prerequisite")
        })
        .expect("task-a build event");
    let task_b_spec_idx = events
        .iter()
        .position(|e| {
            e["role"] == "spec"
                && e["prompt"]
                    .as_str()
                    .unwrap_or("")
                    .contains("Task B dependent")
        })
        .expect("task-b spec event");
    assert!(
        task_a_build_idx < task_b_spec_idx,
        "expected task-a build ({task_a_build_idx}) to finish before task-b spec ({task_b_spec_idx})"
    );

    // 2. Dependent task is skipped when prerequisite fails
    let fail_file = write_script(
        &root,
        "batch_fail.json",
        json!([
            { "id": "prereq", "task": "Prereq fails", "profile": "local-auto" },
            { "id": "dependent", "after": ["prereq"], "task": "Dependent skipped", "profile": "replay" }
        ]),
    );
    let cap_fail = root.join("batch_fail_capture.jsonl");
    let out_fail = run_wb(
        &home,
        &[
            "batch",
            &fail_file.to_string_lossy(),
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--workers",
            "2",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[
            ("WB_LOCAL_PORTS", "none"),
            ("WB_REPLAY_CAPTURE", &cap_fail.to_string_lossy()),
        ],
    );
    assert!(!out_fail.status.success(), "expected batch with failed prereq to exit non-zero");
    let vf: Value = serde_json::from_slice(&out_fail.stdout).expect("batch fail json");
    let errs: Vec<&str> = vf["errors"]
        .as_array()
        .expect("errors array")
        .iter()
        .filter_map(|e| e.as_str())
        .collect();
    assert!(
        errs.iter().any(|e| e.contains("Skipped batch task `dependent`") && e.contains("prereq")),
        "expected dependent skip error, got: {errs:?}"
    );
    assert!(
        !cap_fail.exists(),
        "dependent task must never invoke replay when prerequisite failed"
    );

    // 3. Cycle is rejected with a clear error
    let cycle_file = write_script(
        &root,
        "batch_cycle.json",
        json!([
            { "id": "a", "after": ["b"], "task": "Task A" },
            { "id": "b", "after": ["a"], "task": "Task B" }
        ]),
    );
    let out_cycle = run_wb(
        &home,
        &[
            "batch",
            &cycle_file.to_string_lossy(),
            "--repo",
            &repo.to_string_lossy(),
            "--replay",
            "--json",
        ],
        &[],
    );
    assert!(!out_cycle.status.success(), "expected cycle to be rejected");
    let cycle_body = String::from_utf8_lossy(&out_cycle.stdout);
    assert!(
        cycle_body.to_lowercase().contains("cycle"),
        "expected cycle error message, got: {cycle_body}"
    );

    // 4. Unknown dependency is rejected with a clear error
    let unknown_file = write_script(
        &root,
        "batch_unknown.json",
        json!([
            { "id": "a", "after": ["does-not-exist"], "task": "Task A" }
        ]),
    );
    let out_unknown = run_wb(
        &home,
        &[
            "batch",
            &unknown_file.to_string_lossy(),
            "--repo",
            &repo.to_string_lossy(),
            "--replay",
            "--json",
        ],
        &[],
    );
    assert!(!out_unknown.status.success(), "expected unknown dependency to be rejected");
    let unknown_body = String::from_utf8_lossy(&out_unknown.stdout);
    assert!(
        unknown_body.contains("unknown task") && unknown_body.contains("does-not-exist"),
        "expected unknown task error message, got: {unknown_body}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn prove_runs_multiple_harnesses_and_reports_comparison() {
    let root = temp_dir("prove-multi");
    let home = root.join("home");
    let out_dir = root.join("proof-out");
    fs::create_dir_all(&home).unwrap();

    let srv = MockOpenAiServer::start("mock-local-prove", "Analyzed and attempted fix.");
    let ports_env = srv.port.to_string();

    let out = run_wb(
        &home,
        &[
            "prove",
            "--configs",
            "replay",
            "local-auto",
            "--min-free-ram-gb",
            "0.05",
            "--timeout",
            "30",
            "--out-dir",
            &out_dir.to_string_lossy(),
        ],
        &[("WB_LOCAL_PORTS", &ports_env)],
    );
    assert!(
        out.status.success(),
        "wb prove failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("replay"), "stdout missing replay: {stdout}");
    assert!(stdout.contains("local-auto"), "stdout missing local-auto: {stdout}");
    assert!(
        stdout.contains("Saved Pure Rust multi-harness proof"),
        "stdout missing proof path summary: {stdout}"
    );

    let proof_json_path = out_dir.join("rust-multi-harness-proof.json");
    assert!(proof_json_path.is_file(), "expected proof json at {}", proof_json_path.display());
    let proof: Value = serde_json::from_str(&fs::read_to_string(&proof_json_path).unwrap()).expect("proof json");
    let cells = proof["cells"].as_array().expect("cells array");
    assert_eq!(cells.len(), 6, "expected 3 cases x 2 harnesses = 6 cells, got: {proof}");

    let replay_cells: Vec<&Value> = cells.iter().filter(|c| c["config_id"] == "replay").collect();
    let local_cells: Vec<&Value> = cells.iter().filter(|c| c["config_id"] == "local-auto").collect();
    assert_eq!(replay_cells.len(), 3, "expected 3 replay cells");
    assert_eq!(local_cells.len(), 3, "expected 3 local-auto cells");
    assert!(
        local_cells.iter().all(|c| c["model_used"] == "mock-local-prove"),
        "expected local-auto cells to report discovered model: {local_cells:?}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn run_preview_shows_rules_policy_checks_and_lessons_without_executing() {
    let (root, repo) = init_git_repo("run-preview");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // Populate rules, custom arch, project policy, and a Rust manifest for auto-detected verify_cmd
    fs::write(repo.join("AGENTS.md"), "# Repo rules\nFollow strict checks.\n").unwrap();
    fs::write(repo.join("CUSTOM_ARCH.md"), "# Architecture\nThin binaries.\n").unwrap();
    fs::write(repo.join("Cargo.toml"), "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n").unwrap();
    fs::create_dir_all(repo.join(".workbench-cli")).unwrap();
    fs::write(
        repo.join(".workbench-cli/policy.toml"),
        "protected_paths = [\"gates/**\"]\nforbidden_commands = [\"rm -rf /\"]\nmax_changed_files = 5\nmax_changed_lines = 200\n",
    )
    .unwrap();

    // Seed a matching lesson in <home>/.workbench-cli/lessons.jsonl
    let canon_repo = fs::canonicalize(&repo).unwrap_or_else(|_| repo.clone());
    let mut repo_key = canon_repo.to_string_lossy().replace('\\', "/");
    if let Some(stripped) = repo_key.strip_prefix("//?/") {
        repo_key = stripped.to_string();
    }
    while repo_key.len() > 1 && repo_key.ends_with('/') {
        repo_key.pop();
    }
    let wb_home_dir = home.join(".workbench-cli");
    fs::create_dir_all(&wb_home_dir).unwrap();
    let lesson_line = json!({
        "id": "les-preview01",
        "timestamp": "2026-12-04T00:00:00Z",
        "repo_key": repo_key,
        "run_id": "run-prev",
        "category": "repair",
        "summary": "Keep gates green",
        "lesson": "Run cargo test before finishing"
    })
    .to_string();
    fs::write(wb_home_dir.join("lessons.jsonl"), format!("{lesson_line}\n")).unwrap();

    let cap = root.join("preview_capture.jsonl");
    let out_json = run_wb(
        &home,
        &[
            "run",
            "Preview context only",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "replay",
            "--plan-profile",
            "local-auto",
            "--review-profile",
            "local-api",
            "--arch",
            "CUSTOM_ARCH.md",
            "--min-free-ram-gb",
            "0.05",
            "--preview",
            "--json",
        ],
        &[("WB_REPLAY_CAPTURE", &cap.to_string_lossy())],
    );
    assert!(
        out_json.status.success(),
        "preview --json failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out_json.stdout),
        String::from_utf8_lossy(&out_json.stderr)
    );
    let v: Value = serde_json::from_slice(&out_json.stdout).expect("preview json");
    assert_eq!(v["profile"], "replay");
    assert_eq!(v["plan_profile"], "local-auto");
    assert_eq!(v["review_profile"], "local-api");
    let rules: Vec<&str> = v["rules_files"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x.as_str())
        .collect();
    assert!(rules.contains(&"CUSTOM_ARCH.md"), "missing --arch file: {rules:?}");
    assert!(rules.contains(&"AGENTS.md"), "missing AGENTS.md: {rules:?}");
    assert!(
        v["project_policy"]["source"]
            .as_str()
            .unwrap_or("")
            .ends_with("policy.toml"),
        "missing policy source: {v}"
    );
    assert_eq!(v["project_policy"]["protected_paths"][0], "gates/**");
    assert_eq!(v["verify_cmd"], "cargo test --workspace");
    assert_eq!(v["verify_cmd_source"], "auto-detected");
    assert_eq!(v["lessons"][0]["summary"], "Keep gates green");
    assert_eq!(v["ram_guard"]["ok"], true);

    // Plain human-readable --preview with explicit --verify-cmd
    let out_plain = run_wb(
        &home,
        &[
            "run",
            "Preview plain",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "replay",
            "--arch",
            "CUSTOM_ARCH.md",
            "--verify-cmd",
            "echo explicit-check",
            "--min-free-ram-gb",
            "0.05",
            "--preview",
        ],
        &[("WB_REPLAY_CAPTURE", &cap.to_string_lossy())],
    );
    assert!(out_plain.status.success());
    let plain = String::from_utf8_lossy(&out_plain.stdout);
    assert!(plain.contains("CUSTOM_ARCH.md"), "{plain}");
    assert!(plain.contains("gates/**"), "{plain}");
    assert!(plain.contains("echo explicit-check (explicit)"), "{plain}");
    assert!(plain.contains("Keep gates green"), "{plain}");
    assert!(plain.contains("RAM guard"), "{plain}");

    // Zero side effects: no worktree created, no worker invoked
    assert!(
        !repo.join(".workbench-cli").join("worktrees").exists(),
        "preview must not create worktrees"
    );
    assert!(!cap.exists(), "preview must not invoke any worker");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn per_role_profiles_route_spec_build_and_review_to_assigned_harnesses() {
    let (root, repo) = init_git_repo("per-role-profiles");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // Plan/Critic server (`--plan-profile local-auto`)
    let plan_srv = MockOpenAiServer::start(
        "mock-plan-model",
        r#"{"verdict":"pass","risk":"low","findings":[],"summary":"Plan approved by planner."}"#,
    );
    // Review server (`--review-profile local-api --local-url ...`)
    let review_srv = MockOpenAiServer::start(
        "mock-review-model",
        r#"{"verdict":"approve","severity":"none","findings":[],"summary":"Approved by dedicated reviewer."}"#,
    );
    // Build harness (`--profile replay`)
    let build_script = write_script(
        &root,
        "build_only.json",
        json!({
            "build": [{
                "content": "Applied feature change.",
                "write_files": { "feature.txt": "role routed\n" }
            }]
        }),
    );
    let cap = root.join("role_capture.jsonl");
    let plan_ports = plan_srv.port.to_string();
    let review_url = format!("http://127.0.0.1:{}/v1", review_srv.port);

    let out = run_wb(
        &home,
        &[
            "run",
            "Route spec build and review separately",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--mode",
            "dark",
            "--profile",
            "replay",
            "--plan-profile",
            "local-auto",
            "--review-profile",
            "local-api",
            "--local-url",
            &review_url,
            "--critic",
            "--reviewers",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[
            ("WB_LOCAL_PORTS", &plan_ports),
            ("WB_REPLAY_SCRIPT", &build_script.to_string_lossy()),
            ("WB_REPLAY_CAPTURE", &cap.to_string_lossy()),
        ],
    );
    assert!(
        out.status.success(),
        "per-role run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).expect("run json");
    assert_eq!(v["status"], "completed", "{v}");

    // 1. SPEC + CRITIC went to plan_srv (local-auto)
    let plan_completions: usize = plan_srv
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(line, _)| line.contains("/v1/chat/completions"))
        .count();
    assert_eq!(
        plan_completions, 2,
        "expected 2 completions (SPEC + CRITIC) on plan server, got {plan_completions}"
    );
    assert_eq!(v["critic_report"]["model"], "mock-plan-model");

    // 2. BUILD (and ONLY BUILD) went to replay
    let cap_raw = fs::read_to_string(&cap).expect("replay capture");
    let replay_events: Vec<Value> = cap_raw
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replay_events.len(), 1, "expected only BUILD on replay: {replay_events:?}");
    assert_eq!(replay_events[0]["role"], "build");
    assert_eq!(replay_events[0]["profile"], "replay");

    // 3. All 3 independent reviewers went to review_srv (local-api)
    let review_completions: usize = review_srv
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(line, _)| line.contains("/v1/chat/completions"))
        .count();
    assert_eq!(
        review_completions, 3,
        "expected 3 reviewer completions on review server, got {review_completions}"
    );
    let rev_reports = v["reviewer_reports"].as_array().expect("reviewer_reports");
    assert_eq!(rev_reports.len(), 3);
    assert!(
        rev_reports.iter().all(|r| r["model"] == "mock-review-model"),
        "expected all reviewers to use mock-review-model: {rev_reports:?}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn local_auto_discovers_running_server_on_non_default_port() {
    let (root, repo) = init_git_repo("local-auto");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // Start mock OpenAI-compatible server on an ephemeral (non-default) loopback port
    let srv = MockOpenAiServer::start(
        "ephemeral-local-model",
        "## Plan\n1. Update app.txt\n2. Verify",
    );
    // Include a closed port ahead of the ephemeral port to verify multi-port fallback discovery
    let candidate_ports = format!("1,{}", srv.port);

    let out = run_wb(
        &home,
        &[
            "run",
            "Discover local server automatically",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "explain-loop",
            "--profile",
            "local-auto",
            "--policy",
            "strict-client-local-only",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_LOCAL_PORTS", &candidate_ports)],
    );
    assert!(
        out.status.success(),
        "local-auto run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(v["status"], "awaiting_approval", "{v}");
    assert_eq!(v["profile"], "local-auto");

    let reqs = srv.requests.lock().unwrap();
    assert!(
        reqs.iter().any(|(line, _)| line.contains("/v1/models")),
        "expected /v1/models discovery probe: {reqs:?}"
    );
    assert!(
        reqs.iter().any(|(line, body)| {
            line.contains("/v1/chat/completions") && body.contains("ephemeral-local-model")
        }),
        "expected /v1/chat/completions using discovered model: {reqs:?}"
    );

    // When no local server is running, fail with a clear plain error
    let out_none = run_wb(
        &home,
        &[
            "run",
            "No local server running",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "explain-loop",
            "--profile",
            "local-auto",
            "--min-free-ram-gb",
            "0.05",
            "--json",
        ],
        &[("WB_LOCAL_PORTS", "none")],
    );
    assert!(!out_none.status.success(), "expected failure when no local server is running");
    let none_body = String::from_utf8_lossy(&out_none.stdout);
    assert!(
        none_body.contains("No running local OpenAI-compatible model server found"),
        "expected plain error message, got: {none_body}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn batch_paused_plan_never_unlocks_a_dependent() {
    let (root, repo) = init_git_repo("batch-paused");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let capture = root.join("replay.jsonl");
    let steps = write_script(&root, "steps.json", json!([
        {"id":"prepare","task":"Prepare a plan"},
        {"id":"ship","task":"Never execute this dependent","after":["prepare"]}
    ]));
    let out = run_wb(&home, &[
        "batch", &steps.to_string_lossy(), "--repo", &repo.to_string_lossy(),
        "--safety", "safe", "--replay", "--workers", "2", "--min-free-ram-gb", "0.05", "--json",
    ], &[("WB_REPLAY_CAPTURE", &capture.to_string_lossy())]);
    assert!(!out.status.success());
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(result["all_succeeded"], false);
    assert_eq!(result["completed"].as_array().unwrap().len(), 1);
    assert_eq!(result["completed"][0]["status"], "awaiting_approval");
    assert!(result["errors"][0].as_str().unwrap().contains("ship"));
    assert!(!fs::read_to_string(capture).unwrap().contains("Never execute this dependent"));

    let single = write_script(&root, "single.json", json!([{"id":"plan","task":"Review first"}]));
    let strict = run_wb(&home, &[
        "batch", &single.to_string_lossy(), "--repo", &repo.to_string_lossy(), "--safety", "safe",
        "--replay", "--min-free-ram-gb", "0.05", "--require-success", "--json",
    ], &[]);
    assert!(!strict.status.success());
    let result: Value = serde_json::from_slice(&strict.stdout).unwrap();
    assert_eq!(result["completed"][0]["status"], "awaiting_approval");
    assert_eq!(result["errors"], json!([]));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn prove_denied_memory_never_invokes_harness_or_publishes_results() {
    let root = temp_dir("proof-denied");
    let capture = root.join("replay.jsonl");
    let out = run_wb(&root, &[
        "prove", "--configs", "replay", "--min-free-ram-gb", "999999",
        "--out-dir", &root.to_string_lossy(),
    ], &[("WB_REPLAY_CAPTURE", &capture.to_string_lossy())]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("RAM guard blocked launch"));
    assert!(!capture.exists());
    assert!(!root.join("rust-multi-harness-proof.json").exists());
    let _ = fs::remove_dir_all(root);
}

#[test]
fn strict_proof_keeps_failed_comparison_and_returns_failure() {
    let root = temp_dir("proof-strict");
    let out = run_wb(&root, &[
        "prove", "--configs", "replay", "--min-free-ram-gb", "0.05",
        "--require-solved", "--out-dir", &root.to_string_lossy(),
    ], &[]);
    assert!(!out.status.success());
    let report: Value = serde_json::from_slice(
        &fs::read(root.join("rust-multi-harness-proof.json")).unwrap()
    ).unwrap();
    assert_eq!(report["all_solved"], false);
    assert_eq!(report["cells"].as_array().unwrap().len(), 3);
    let _ = fs::remove_dir_all(root);
}

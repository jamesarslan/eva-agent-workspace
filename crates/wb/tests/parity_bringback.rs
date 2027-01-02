use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{json, Value};

#[cfg(windows)]
const VERIFY_PASS: &str = "cmd /C exit 0";
#[cfg(not(windows))]
const VERIFY_PASS: &str = "true";

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "wb-bringback-{label}-{}-{}",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn init_git_repo(label: &str) -> (PathBuf, PathBuf) {
    let root = temp_dir(label);
    let repo = root.join("demo-repo");
    fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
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
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.name", "Test User"]);
    git(&["config", "user.email", "user@example.com"]);
    fs::write(repo.join("app.txt"), "base-v1\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-m", "initial commit"]);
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
        .env_remove("WB_REPLAY_CAPTURE")
        .env_remove("WB_LAUNCH_BIN");
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.output().expect("spawn wb")
}

#[test]
fn curated_skills_list_show_and_inject_into_run_and_preview() {
    let (root, repo) = init_git_repo("skills");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // 1. `wb skills list --json` returns all 5 curated skills
    let list_out = run_wb(&home, &["skills", "list", "--json"], &[]);
    assert!(
        list_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&list_out.stderr)
    );
    let list_json: Value = serde_json::from_slice(&list_out.stdout).expect("valid json");
    let ids: Vec<&str> = list_json
        .as_array()
        .expect("array")
        .iter()
        .filter_map(|v| v["id"].as_str())
        .collect();
    assert_eq!(
        ids,
        vec![
            "bug-fix",
            "add-tests",
            "security-audit",
            "refactor-safe",
            "docs-sync"
        ]
    );

    // 2. `wb skills show bug-fix` prints guidance; unknown skill fails
    let show_out = run_wb(&home, &["skills", "show", "bug-fix"], &[]);
    assert!(show_out.status.success());
    let show_txt = String::from_utf8_lossy(&show_out.stdout);
    assert!(show_txt.contains("bug-fix"));
    assert!(show_txt.contains("Reproduce"));

    let bad_show = run_wb(&home, &["skills", "show", "no-such-skill"], &[]);
    assert!(!bad_show.status.success());

    // 3. `wb run --preview --skill ...` displays selected skills in JSON and plain text
    let prev_json_out = run_wb(
        &home,
        &[
            "run",
            "Fix parser edge case",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "replay",
            "--skill",
            "bug-fix",
            "--skill",
            "security-audit",
            "--preview",
            "--json",
        ],
        &[],
    );
    assert!(
        prev_json_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&prev_json_out.stderr)
    );
    let prev_json: Value = serde_json::from_slice(&prev_json_out.stdout).expect("preview json");
    let prev_skill_ids: Vec<&str> = prev_json["skills"]
        .as_array()
        .expect("skills array")
        .iter()
        .filter_map(|v| v["id"].as_str())
        .collect();
    assert_eq!(prev_skill_ids, vec!["bug-fix", "security-audit"]);

    let prev_txt_out = run_wb(
        &home,
        &[
            "run",
            "Fix parser edge case",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "replay",
            "--skill",
            "bug-fix",
            "--preview",
        ],
        &[],
    );
    assert!(prev_txt_out.status.success());
    let prev_txt = String::from_utf8_lossy(&prev_txt_out.stdout);
    assert!(prev_txt.contains("Skills"));
    assert!(prev_txt.contains("bug-fix"));

    // 4. Unknown skill fails fast in `wb run --preview`
    let bad_prev = run_wb(
        &home,
        &[
            "run",
            "Bad skill test",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "replay",
            "--skill",
            "nonexistent-skill",
            "--preview",
        ],
        &[],
    );
    assert!(!bad_prev.status.success());

    // 5. Real replay run injects selected skill guidance into SPEC and BUILD prompts
    let capture_path = root.join("replay_capture.jsonl");
    let script_path = root.join("script.json");
    fs::write(
        &script_path,
        serde_json::to_string_pretty(&json!({
            "spec": [{"content": "Plan: reproduce and fix."}],
            "build": [{"content": "Applied minimal fix.", "write_files": {"app.txt": "fixed\n"}}]
        }))
        .unwrap(),
    )
    .unwrap();
    let run_out = run_wb(
        &home,
        &[
            "run",
            "Fix parser edge case",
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
            VERIFY_PASS,
            "--skill",
            "bug-fix",
            "--json",
        ],
        &[
            ("WB_REPLAY_SCRIPT", &script_path.to_string_lossy()),
            ("WB_REPLAY_CAPTURE", &capture_path.to_string_lossy()),
        ],
    );
    assert!(
        run_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&run_out.stderr)
    );
    let captured = fs::read_to_string(&capture_path).expect("capture file");
    assert!(
        captured.contains("Curated Run Skills") && captured.contains("Skill: bug-fix"),
        "expected skill guidance in captured prompts, got:\n{captured}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn folder_trust_blocks_untrusted_launch_and_persists_trust_and_revoke() {
    let (root, repo) = init_git_repo("trust");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // 1. Untrusted folder blocks `wb launch` with clear plain-word error naming the folder
    let blocked = run_wb(
        &home,
        &[
            "launch",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "claude-cli",
            "--dry-run",
        ],
        &[],
    );
    assert!(!blocked.status.success());
    let err_txt = String::from_utf8_lossy(&blocked.stderr);
    assert!(
        err_txt.contains("not trusted") && err_txt.contains("demo-repo"),
        "expected untrusted folder error naming repo, got: {err_txt}"
    );

    // 2. Trust list starts empty
    let list0 = run_wb(&home, &["trust", "list", "--json"], &[]);
    assert!(list0.status.success());
    let arr0: Value = serde_json::from_slice(&list0.stdout).unwrap();
    assert_eq!(arr0.as_array().unwrap().len(), 0);

    // 3. `wb trust add` persists to `<USERPROFILE>/.workbench-cli/trusted-folders.json`
    let add_out = run_wb(
        &home,
        &[
            "trust",
            "add",
            &repo.to_string_lossy(),
            "--note",
            "local demo",
            "--json",
        ],
        &[],
    );
    assert!(
        add_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&add_out.stderr)
    );
    let trust_file = home.join(".workbench-cli").join("trusted-folders.json");
    assert!(trust_file.is_file(), "trusted-folders.json must be created");

    let list1 = run_wb(&home, &["trust", "list", "--json"], &[]);
    assert!(list1.status.success());
    let arr1: Value = serde_json::from_slice(&list1.stdout).unwrap();
    assert_eq!(arr1.as_array().unwrap().len(), 1);
    assert_eq!(arr1[0]["note"], "local demo");

    // 4. Launch dry-run now succeeds without `--trust`
    let ok_launch = run_wb(
        &home,
        &[
            "launch",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "claude-cli",
            "--dry-run",
            "--json",
        ],
        &[],
    );
    assert!(
        ok_launch.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&ok_launch.stderr)
    );
    let ok_val: Value = serde_json::from_slice(&ok_launch.stdout).unwrap();
    assert_eq!(ok_val["plan"]["trusted"], true);
    assert_eq!(ok_val["plan"]["trust_recorded"], false);

    // 5. `wb trust remove` revokes trust and blocks launch again
    let rem_out = run_wb(
        &home,
        &["trust", "remove", &repo.to_string_lossy(), "--json"],
        &[],
    );
    assert!(rem_out.status.success());
    let rem_val: Value = serde_json::from_slice(&rem_out.stdout).unwrap();
    assert_eq!(rem_val["removed"], true);

    let blocked_again = run_wb(
        &home,
        &[
            "launch",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "claude-cli",
            "--dry-run",
        ],
        &[],
    );
    assert!(!blocked_again.status.success());

    // 6. `wb launch --trust` records trust and persists it
    let trust_launch = run_wb(
        &home,
        &[
            "launch",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "claude-cli",
            "--trust",
            "--dry-run",
            "--json",
        ],
        &[],
    );
    assert!(trust_launch.status.success());
    let tl_val: Value = serde_json::from_slice(&trust_launch.stdout).unwrap();
    assert_eq!(tl_val["plan"]["trusted"], true);
    assert_eq!(tl_val["plan"]["trust_recorded"], true);

    let list2 = run_wb(&home, &["trust", "list", "--json"], &[]);
    let arr2: Value = serde_json::from_slice(&list2.stdout).unwrap();
    assert_eq!(arr2.as_array().unwrap().len(), 1);

    let _ = fs::remove_dir_all(&root);
}

fn create_fake_worker(dir: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let p = dir.join("fake-agent.cmd");
        let body = "@echo off\r\n\
echo ARGS=%*\r\n\
echo WB_PLUGINS=%WB_PLUGINS%\r\n\
echo WB_LAUNCH_MODEL=%WB_LAUNCH_MODEL%\r\n\
echo WB_PLUGIN_HANDOFF_FILE=%WB_PLUGIN_HANDOFF_FILE%\r\n\
exit /b 0\r\n";
        fs::write(&p, body).unwrap();
        p
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join("fake-agent.sh");
        let body = "#!/bin/sh\n\
echo \"ARGS=$*\"\n\
echo \"WB_PLUGINS=$WB_PLUGINS\"\n\
echo \"WB_LAUNCH_MODEL=$WB_LAUNCH_MODEL\"\n\
echo \"WB_PLUGIN_HANDOFF_FILE=$WB_PLUGIN_HANDOFF_FILE\"\n\
exit 0\n";
        fs::write(&p, body).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }
}

#[test]
fn launch_coding_agent_passes_chosen_model_and_plugin_handoff_safely() {
    let (root, repo) = init_git_repo("launch-agent");
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let fake_worker = create_fake_worker(&root);

    // Synthetic secret token to prove raw secrets never leak into argv, handoff JSON, or logs
    let synthetic_secret = format!("{}1234567890abcdef1234567890", "sk-ant-");

    // 1. Dry-run verifies planned argv, model, and plugin handoff without spawning
    let dry_out = run_wb(
        &home,
        &[
            "launch",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "claude-cli",
            "--model",
            "claude-sonnet-4-5",
            "--plugin",
            "linear",
            "--plugin",
            "github",
            "--trust",
            "--dry-run",
            "--json",
        ],
        &[
            ("WB_LAUNCH_BIN", &fake_worker.to_string_lossy()),
            ("WB_PLUGIN_LINEAR_TOKEN", &synthetic_secret),
        ],
    );
    assert!(
        dry_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&dry_out.stderr)
    );
    let dry_raw = String::from_utf8_lossy(&dry_out.stdout);
    assert!(
        !dry_raw.contains(&synthetic_secret),
        "raw secret must never appear in dry-run output"
    );
    let dry_val: Value = serde_json::from_str(&dry_raw).expect("valid dry-run json");
    assert_eq!(dry_val["launched"], false);
    assert_eq!(dry_val["plan"]["model"], "claude-sonnet-4-5");
    assert_eq!(dry_val["plan"]["plugin_handoff"]["env"]["WB_PLUGINS"], "linear,github");
    let dry_args: Vec<&str> = dry_val["plan"]["args"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(dry_args.windows(2).any(|w| w == ["--model", "claude-sonnet-4-5"]));
    assert!(dry_args.iter().any(|a| *a == "--mcp-config"));

    // 2. Real execution spawns stand-in worker, writes plugin handoff JSON, and never leaks secret
    let real_out = run_wb(
        &home,
        &[
            "launch",
            "--repo",
            &repo.to_string_lossy(),
            "--profile",
            "claude-cli",
            "--model",
            "claude-sonnet-4-5",
            "--plugin",
            "linear",
            "--plugin",
            "github",
            "--json",
        ],
        &[
            ("WB_LAUNCH_BIN", &fake_worker.to_string_lossy()),
            ("WB_PLUGIN_LINEAR_TOKEN", &synthetic_secret),
        ],
    );
    assert!(
        real_out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&real_out.stderr)
    );
    let real_raw = String::from_utf8_lossy(&real_out.stdout);
    assert!(
        !real_raw.contains(&synthetic_secret),
        "raw secret must never appear in launch output"
    );
    let real_val: Value = serde_json::from_str(&real_raw).expect("valid launch json");
    assert_eq!(real_val["launched"], true);
    assert_eq!(real_val["exit_code"], 0);

    let worker_stdout = real_val["stdout"].as_str().unwrap_or("");
    assert!(
        worker_stdout.contains("--model claude-sonnet-4-5"),
        "expected model in worker argv: {worker_stdout}"
    );
    assert!(
        worker_stdout.contains("--mcp-config"),
        "expected --mcp-config in worker argv: {worker_stdout}"
    );
    assert!(
        worker_stdout.contains("WB_PLUGINS=linear,github"),
        "expected WB_PLUGINS env: {worker_stdout}"
    );
    assert!(
        worker_stdout.contains("WB_LAUNCH_MODEL=claude-sonnet-4-5"),
        "expected WB_LAUNCH_MODEL env: {worker_stdout}"
    );

    let handoff_file = real_val["plan"]["plugin_handoff"]["handoff_file"]
        .as_str()
        .expect("handoff_file path");
    let handoff_raw = fs::read_to_string(handoff_file).expect("handoff file written");
    assert!(
        !handoff_raw.contains(&synthetic_secret),
        "raw secret must never be written into plugin handoff JSON"
    );
    let handoff_doc: Value = serde_json::from_str(&handoff_raw).expect("valid handoff json");
    assert_eq!(handoff_doc["mcpServers"]["linear"]["secretConfigured"], true);
    assert_eq!(handoff_doc["mcpServers"]["github"]["secretConfigured"], false);
    assert_eq!(
        handoff_doc["mcpServers"]["linear"]["envRef"],
        "WB_PLUGIN_LINEAR_TOKEN"
    );

    let _ = fs::remove_dir_all(&root);
}

/// A stand-in for `omp` that knows OMP's own flags and refuses any other, as the real one does.
#[cfg(unix)]
fn create_strict_omp(root: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = root.join("omp");
    fs::write(
        &path,
        r#"#!/bin/sh
while [ $# -gt 0 ]; do
  case "$1" in
    --model|--preset) shift 2 ;;
    --plugin-dir)
      cat "$2/.claude-plugin/plugin.json" "$2/.mcp.json" || exit 3
      shift 2 ;;
    *) echo "Error: unknown flag: $1" >&2; exit 2 ;;
  esac
done
"#,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

#[cfg(unix)]
#[test]
fn launch_omp_with_a_plugin_uses_a_flag_omp_has_and_evas_own_server() {
    let (root, repo) = init_git_repo("launch-omp-plugin");
    let home = root.join("home");
    let data = root.join("eva-data");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&data).unwrap();
    let omp = create_strict_omp(&root);
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(&omp, bin.join("eva")).unwrap();
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
    let launch = |plugin: &str| {
        run_wb(
            &home,
            &[
                "launch", "--repo", &repo.to_string_lossy(), "--profile", "omp", "--model", "demo/small",
                "--plugin", plugin, "--trust", "--json",
            ],
            &[
                ("WB_LAUNCH_BIN", &omp.to_string_lossy()),
                ("EVA_HOME", &data.to_string_lossy()),
                ("PATH", &path),
            ],
        )
    };
    let store = eva_plugins::PluginStore::with_default_catalog(&data, eva_plugins::MemoryVault::new()).unwrap();
    let account = store
        .save_unassigned_account("kubernetes", "Demo", &Default::default(), &Default::default())
        .unwrap();

    let refused = launch("kubernetes");
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stdout).contains("No 'kubernetes' account is shared with OMP."));

    store.set_allowed_tools(&account.id, &["list_pods"]).unwrap();
    store.set_omp_chat_tools(&account.id, &["list_pods".into()]).unwrap();
    let out = launch("kubernetes");
    let result: Value = serde_json::from_slice(&out.stdout).expect("launch json");
    assert_eq!(result["exit_code"], 0, "{result}");
    let seen = result["stdout"].as_str().unwrap();
    assert!(seen.contains(r#""name":"eva""#) && seen.contains("--plugins-only") && seen.contains(&account.id), "{seen}");
    assert!(seen.contains("eva_visuals") && seen.contains("visuals"), "{seen}");
    assert_eq!(result["plan"]["plugin_handoff"]["uses_mcp_config_flag"], false);

    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn automatic_omp_preview_matches_the_trusted_launch_and_cleans_up() {
    let (root, repo) = init_git_repo("omp-automatic");
    let home = root.join("home");
    let bin = root.join("bin");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&bin).unwrap();
    let omp = create_strict_omp(&root);
    // Test an installation with the two siblings, even in a wb-only build.
    let wb = bin.join("wb");
    fs::copy(env!("CARGO_BIN_EXE_wb"), &wb).unwrap();
    fs::copy(&omp, bin.join("eva")).unwrap();
    fs::copy(&omp, repo.join("eva")).unwrap();
    let path = format!("{}:/usr/bin:/bin", repo.display());
    let store =
        eva_plugins::PluginStore::with_default_catalog(&home, eva_plugins::MemoryVault::new())
            .unwrap();
    let account = store
        .save_unassigned_account(
            "kubernetes",
            "Demo",
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
    store
        .set_allowed_tools(&account.id, &["list_pods"])
        .unwrap();
    store
        .set_enabled(
            &account.id,
            Some(eva_plugins::Harness::Omp),
            Some(&repo),
            true,
            false,
        )
        .unwrap();
    store
        .set_program(&account.id, eva_plugins::Program::Omp, true)
        .unwrap();

    let launch = |worker: &Path, args: &[&str]| {
        Command::new(&wb)
            .current_dir(&repo)
            .env("PATH", &path)
            .env("USERPROFILE", &home)
            .env("EVA_HOME", &home)
            .env("WB_LAUNCH_BIN", worker)
            .args(["launch", "--repo", ".", "--profile", "omp"])
            .args(args)
            .output()
            .unwrap()
    };
    assert!(!launch(&omp, &["--dry-run"]).status.success());
    let preview = launch(&omp, &["--trust", "--dry-run"]);
    let text = String::from_utf8_lossy(&preview.stdout);
    assert!(text.contains("kubernetes, eva_visuals"), "{text}");
    let json_launch = |args: &[&str]| {
        let out = launch(&omp, args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    let dry = json_launch(&["--dry-run", "--json"]);
    let plan = &dry["plan"]["plugin_handoff"];
    assert_eq!(
        plan["plugins"],
        json!([{"id":"kubernetes"},{"id":"eva_visuals"}])
    );
    assert_eq!(plan["env"]["WB_PLUGINS"], "kubernetes,eva_visuals");
    assert!(!Path::new(plan["handoff_file"].as_str().unwrap()).exists());

    let real = json_launch(&["--json"]);
    let handoff = &real["plan"]["plugin_handoff"];
    assert_eq!(plan["plugins"], handoff["plugins"]);
    let seen = real["stdout"].as_str().unwrap();
    assert!(
        seen.contains("eva_visuals")
            && seen.contains("--omp-folder=")
            && seen.contains(&account.id),
        "{seen}"
    );
    let file = Path::new(handoff["handoff_file"].as_str().unwrap());
    assert!(!file.parent().unwrap().exists());
    assert!(!launch(&root.join("missing"), &["--json"]).status.success());
    assert_eq!(
        fs::read_dir(file.parent().unwrap().parent().unwrap())
            .unwrap()
            .count(),
        0
    );

    store.set_paused(&account.id, true).unwrap();
    let revised = json_launch(&["--dry-run", "--json"]);
    assert_eq!(
        revised["plan"]["plugin_handoff"]["plugins"],
        json!([{"id":"eva_visuals"}])
    );
    store.set_paused(&account.id, false).unwrap();
    store
        .set_enabled(
            &account.id,
            Some(eva_plugins::Harness::Omp),
            Some(&repo),
            false,
            false,
        )
        .unwrap();
    let revoked = json_launch(&["--dry-run", "--json"]);
    assert_eq!(
        revoked["plan"]["plugin_handoff"]["plugins"],
        revised["plan"]["plugin_handoff"]["plugins"]
    );
    store.set_omp_all_folders(&account.id, true).unwrap();
    let global = json_launch(&["--dry-run", "--json"]);
    assert_eq!(global["plan"]["plugin_handoff"]["plugins"], plan["plugins"]);
    // Neither access to a folder nor an Eva on PATH replaces the installed sibling.
    fs::remove_file(bin.join("eva")).unwrap();
    let standalone = json_launch(&["--dry-run", "--json"]);
    assert!(standalone["plan"]["plugin_handoff"]["handoff_file"].is_null());
    fs::remove_dir_all(root).unwrap();
}

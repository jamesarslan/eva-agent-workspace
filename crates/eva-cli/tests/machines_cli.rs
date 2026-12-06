//! End-to-end CLI tests for `eva machines remove`, `forward --dry-run`,
//! `forwards`, `unforward`, and open-forward counts in `eva machines` / `list`.

mod common;

use common::run_eva_cmd;

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use eva_machines::identifier;
use serde_json::Value;

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "eva-cli-machines-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create scratch dir");
        fs::create_dir_all(path.join("home")).expect("create scratch home");
        fs::create_dir_all(path.join("eva-home")).expect("create scratch eva home");
        Self { path }
    }

    fn home(&self) -> PathBuf {
        self.path.join("home")
    }

    fn eva_home(&self) -> PathBuf {
        self.path.join("eva-home")
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn eva_bin() -> &'static str {
    env!("CARGO_BIN_EXE_eva")
}

fn eva_cmd(args: &[&str], scratch: &ScratchDir) -> Command {
    let mut cmd = Command::new(eva_bin());
    cmd.args(args)
        .env("HOME", scratch.home())
        .env("USERPROFILE", scratch.home())
        .env("EVA_HOME", scratch.eva_home())
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1");
    cmd
}

fn run_eva(args: &[&str], scratch: &ScratchDir) -> Output {
    run_eva_cmd(&mut eva_cmd(args, scratch))
}

#[test]
fn remove_requires_yes_without_terminal_and_leaves_user_ssh_untouched() {
    let scratch = ScratchDir::new("remove");

    // Seed user's own ~/.ssh files to verify Eva never touches them.
    let user_ssh = scratch.home().join(".ssh");
    fs::create_dir_all(&user_ssh).unwrap();
    let user_config = user_ssh.join("config");
    let user_known_hosts = user_ssh.join("known_hosts");
    fs::write(&user_config, "Host demo-box\n").unwrap();
    fs::write(&user_known_hosts, "192.0.2.10 ssh-ed25519 AAAA\n").unwrap();

    let added = run_eva(
        &["machines", "add", "demo-box", "user@192.0.2.10"],
        &scratch,
    );
    assert!(added.status.success());

    // Without a terminal and without --yes: non-zero exit + one plain sentence mentioning --yes.
    let refused = run_eva(&["machines", "remove", "demo-box"], &scratch);
    assert!(!refused.status.success());
    assert!(refused.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert_eq!(stderr.lines().count(), 1, "stderr:\n{stderr}");
    assert!(stderr.contains("--yes"), "stderr:\n{stderr}");

    // With --yes: removes the saved entry and states SSH settings/keys/known_hosts stay.
    let removed = run_eva(&["machines", "remove", "demo-box", "--yes"], &scratch);
    assert!(
        removed.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&removed.stderr)
    );
    let stdout = String::from_utf8_lossy(&removed.stdout);
    assert!(stdout.contains("Removed saved machine demo-box"), "stdout:\n{stdout}");
    assert!(stdout.contains("known_hosts"), "stdout:\n{stdout}");

    // User's own SSH files remain intact.
    assert_eq!(fs::read_to_string(&user_config).unwrap(), "Host demo-box\n");
    assert_eq!(
        fs::read_to_string(&user_known_hosts).unwrap(),
        "192.0.2.10 ssh-ed25519 AAAA\n"
    );

    // Machine is no longer listed.
    let listed = run_eva(&["machines", "--json"], &scratch);
    assert!(listed.status.success());
    let doc: Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(doc["machines"].as_array().map(Vec::len), Some(0));
}

#[test]
fn forward_dry_run_prints_loopback_ssh_command_and_starts_nothing() {
    let scratch = ScratchDir::new("dry-run");
    let added = run_eva(
        &[
            "machines",
            "add",
            "gpu-box",
            "user@192.0.2.10",
            "--port",
            "2222",
        ],
        &scratch,
    );
    assert!(added.status.success());

    let pq = run_eva(&["machines", "require-pq", "gpu-box", "on"], &scratch);
    assert!(pq.status.success());

    let dry = run_eva(
        &[
            "machines",
            "forward",
            "gpu-box",
            "11434",
            "--local-port",
            "18080",
            "--dry-run",
        ],
        &scratch,
    );
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let line = String::from_utf8_lossy(&dry.stdout);
    assert!(line.starts_with("ssh "), "stdout:\n{line}");
    assert!(
        line.contains("-L 127.0.0.1:18080:127.0.0.1:11434"),
        "stdout:\n{line}"
    );
    assert!(line.contains("-p 2222"), "stdout:\n{line}");
    assert!(line.contains("KexAlgorithms="), "stdout:\n{line}");
    assert!(line.trim_end().ends_with("user@192.0.2.10"), "stdout:\n{line}");

    // Nothing was started or recorded in forwards.
    let fwds = run_eva(&["machines", "forwards", "--json"], &scratch);
    assert!(fwds.status.success());
    let doc: Value = serde_json::from_slice(&fwds.stdout).unwrap();
    assert_eq!(doc["forwards"].as_array().map(Vec::len), Some(0));
}

#[test]
fn list_shows_open_forwards_and_forwards_unforward_handle_stale_record() {
    let scratch = ScratchDir::new("forwards-stale");
    let added = run_eva(
        &["machines", "add", "gpu-box", "user@192.0.2.10"],
        &scratch,
    );
    assert!(added.status.success());

    // Bare `eva machines` and `eva machines list` both show open forward counts.
    let bare = run_eva(&["machines"], &scratch);
    assert!(bare.status.success());
    let bare_out = String::from_utf8_lossy(&bare.stdout);
    assert!(bare_out.contains("forwards: 0"), "stdout:\n{bare_out}");

    let list_json = run_eva(&["machines", "list", "--json"], &scratch);
    assert!(list_json.status.success());
    let list_doc: Value = serde_json::from_slice(&list_json.stdout).unwrap();
    assert_eq!(list_doc["machines"][0]["open_forwards"], 0);

    // Seed a stale tunnel record (PID does not match any live ssh process).
    let id = identifier("user@192.0.2.10").unwrap();
    let ssh_dir = scratch.eva_home().join("ssh").join(id);
    fs::create_dir_all(&ssh_dir).unwrap();
    let tunnel_file = ssh_dir.join("tunnel-11434.json");
    fs::write(
        &tunnel_file,
        r#"{"port":41234,"remote":11434,"pid":999999,"born":1700000000.0}"#,
    )
    .unwrap();

    // `eva machines forwards` plain and --json show it as ended.
    let plain_fwds = run_eva(&["machines", "forwards"], &scratch);
    assert!(plain_fwds.status.success());
    let plain_text = String::from_utf8_lossy(&plain_fwds.stdout);
    assert!(plain_text.contains("gpu-box"), "stdout:\n{plain_text}");
    assert!(plain_text.contains("127.0.0.1:41234"), "stdout:\n{plain_text}");
    assert!(plain_text.contains("ended"), "stdout:\n{plain_text}");

    let json_fwds = run_eva(&["machines", "forwards", "--json"], &scratch);
    assert!(json_fwds.status.success());
    let fwds_doc: Value = serde_json::from_slice(&json_fwds.stdout).unwrap();
    let rows = fwds_doc["forwards"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["machine"], "gpu-box");
    assert_eq!(rows[0]["remote_port"], 11434);
    assert_eq!(rows[0]["local_address"], "127.0.0.1:41234");
    assert_eq!(rows[0]["status"], "ended");

    // `eva machines unforward` removes the stale record with a plain sentence.
    let unfwd = run_eva(&["machines", "unforward", "gpu-box", "11434"], &scratch);
    assert!(
        unfwd.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&unfwd.stderr)
    );
    let unfwd_out = String::from_utf8_lossy(&unfwd.stdout);
    assert!(
        unfwd_out.contains("Removed stale forward record"),
        "stdout:\n{unfwd_out}"
    );
    assert!(!tunnel_file.exists());
}

#[test]
fn forwards_old_record_without_time_shows_not_recorded_and_list_shows_local_and_utc() {
    let scratch = ScratchDir::new("legacy-time-and-check-tz");
    let added = run_eva(
        &["machines", "add", "gpu-box", "user@192.0.2.10"],
        &scratch,
    );
    assert!(added.status.success());

    // Seed a legacy tunnel record with no start time (born: 0.0, no started_at).
    let id = identifier("user@192.0.2.10").unwrap();
    let ssh_dir = scratch.eva_home().join("ssh").join(id);
    fs::create_dir_all(&ssh_dir).unwrap();
    fs::write(
        ssh_dir.join("tunnel-8081.json"),
        r#"{"port":41555,"remote":8081,"pid":999999,"born":0.0}"#,
    )
    .unwrap();

    let plain_fwds = run_eva(&["machines", "forwards"], &scratch);
    assert!(plain_fwds.status.success());
    let plain_text = String::from_utf8_lossy(&plain_fwds.stdout);
    assert!(
        plain_text.contains("since: not recorded"),
        "stdout:\n{plain_text}"
    );
    assert!(!plain_text.contains("unknown"), "stdout:\n{plain_text}");

    let json_fwds = run_eva(&["machines", "forwards", "--json"], &scratch);
    assert!(json_fwds.status.success());
    let fwds_doc: Value = serde_json::from_slice(&json_fwds.stdout).unwrap();
    let rows = fwds_doc["forwards"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["since"], "not recorded");
    assert!(rows[0]["since_unix"].is_null());

    // Seed a recorded last_check at 2026-12-04 11:58:00 UTC (1_796_385_480).
    fs::write(
        scratch.eva_home().join("machine-systems.json"),
        r#"{
            "user@192.0.2.10": {
                "os": "posix",
                "checked": 1796385480,
                "last_check": {
                    "reachable": true,
                    "kex_algorithm": "mlkem768x25519-sha256",
                    "pq_kex": true,
                    "checked": 1796385480
                }
            }
        }"#,
    )
    .unwrap();

    let list_plain = run_eva(&["machines", "list"], &scratch);
    assert!(list_plain.status.success());
    let list_text = String::from_utf8_lossy(&list_plain.stdout);
    assert!(
        list_text.contains("(2026-12-04 11:58 UTC)"),
        "stdout:\n{list_text}"
    );
    // Verify local timestamp precedes the bracketed UTC timestamp after "checked ".
    let checked_part = list_text
        .split("checked ")
        .nth(1)
        .expect("contains 'checked '");
    assert!(
        checked_part.contains(" (2026-12-04 11:58 UTC)"),
        "checked_part:\n{checked_part}"
    );

    let list_json = run_eva(&["machines", "list", "--json"], &scratch);
    assert!(list_json.status.success());
    let list_doc: Value = serde_json::from_slice(&list_json.stdout).unwrap();
    assert_eq!(
        list_doc["machines"][0]["last_check"]["checked_when"],
        "2026-12-04 11:58 UTC"
    );
}

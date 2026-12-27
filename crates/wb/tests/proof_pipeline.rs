//! End-to-end integration tests for the `wb run` proof-checking stage (`--proof-*` flags,
//! `proof.json` persistence, `wb_events` proof summary emission, and fresh-context verification).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "wb-proof-pipeline-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn wb_bin() -> &'static str {
    env!("CARGO_BIN_EXE_wb")
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-C", &dir.to_string_lossy()])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn init_repo(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init"]);
    git(dir, &["config", "user.name", "Demo User"]);
    git(dir, &["config", "user.email", "demo@example.com"]);
    fs::write(dir.join("README.md"), "# demo-repo\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-m", "initial commit"]);
}

fn ok_verify_cmd() -> &'static str {
    if cfg!(windows) {
        "cmd /C exit 0"
    } else {
        "true"
    }
}

fn spawn_mock_evidence_endpoint(response_json: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut content_len = 0usize;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line == "\r\n" || line == "\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            let mut body = vec![0u8; content_len];
            let _ = reader.read_exact(&mut body);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_json}",
                response_json.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    format!("http://{addr}/api/evidence/check")
}

#[test]
fn wb_run_help_advertises_all_proof_flags() {
    let out = Command::new(wb_bin()).env_remove("EVA_STARTED_BY_EVA")
        .args(["run", "--help"])
        .output()
        .expect("run wb --help");
    assert!(out.status.success());
    let help = String::from_utf8_lossy(&out.stdout);
    for flag in [
        "--proof-verify",
        "--proof-require-artifacts",
        "--proof-url",
        "--proof-fresh-verifier",
        "--proof-protected",
    ] {
        assert!(
            help.contains(flag),
            "expected `{flag}` in `wb run --help`:\n{help}"
        );
    }
}

#[test]
fn wb_run_proof_require_artifacts_without_urls_surfaces_unproven_and_emits_event() {
    let tmp = TempDir::new("unproven");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("demo-repo");
    let artifacts = tmp.path().join("artifacts");
    fs::create_dir_all(&home).unwrap();
    init_repo(&repo);

    let out = Command::new(wb_bin()).env_remove("EVA_STARTED_BY_EVA")
        .args([
            "run",
            "Check proof stage unproven path",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--profile",
            "replay",
            "--mode",
            "dark",
            "--min-free-ram-gb",
            "0.01",
            "--verify-cmd",
            ok_verify_cmd(),
            "--proof-verify",
            "--proof-require-artifacts",
            "--proof-protected",
            ".env",
            "--json",
        ])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("WB_ARTIFACTS_DIR", &artifacts)
        .output()
        .expect("run wb");
    assert!(
        out.status.success(),
        "wb failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let summary: Value = serde_json::from_slice(&out.stdout).expect("parse summary json");
    let run_id = summary["run_id"].as_str().expect("run_id");
    assert_eq!(summary["delivery_state"], "unproven", "summary: {summary}");
    assert_eq!(
        summary["proof_report"]["status"], "unproven",
        "proof_report: {}",
        summary["proof_report"]
    );
    let proof_path = PathBuf::from(
        summary["proof_report"]["proof_json_path"]
            .as_str()
            .expect("proof_json_path"),
    );
    assert!(proof_path.is_file(), "proof.json missing at {}", proof_path.display());

    // Confirm structured wb_events proof summary event was persisted with artifact_refs.
    let ev_out = Command::new(wb_bin()).env_remove("EVA_STARTED_BY_EVA")
        .args(["events", "--run", run_id, "--json"])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .output()
        .expect("wb events");
    assert!(ev_out.status.success());
    let ev_json: Value = serde_json::from_slice(&ev_out.stdout).expect("parse events json");
    let events = ev_json.as_array().expect("events array");
    let proof_ev = events
        .iter()
        .find(|e| e["stage"] == "proof_verify" && e["kind"] == "proof_unproven")
        .expect("expected proof_unproven event in wb_events");
    assert!(proof_ev["artifact_refs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r.as_str() == Some(proof_path.to_string_lossy().as_ref())));
}

#[test]
fn wb_run_proof_fresh_verifier_verified_and_failed_block_end_to_end() {
    let tmp = TempDir::new("fresh-verifier");
    let home = tmp.path().join("home");
    let repo = tmp.path().join("demo-repo");
    let artifacts = tmp.path().join("artifacts");
    fs::create_dir_all(&home).unwrap();
    init_repo(&repo);

    // 1. Mocked SAFE >= 90% evidence check -> verified.
    let ep_safe = spawn_mock_evidence_endpoint(
        json!({
            "verdict": "SAFE",
            "evidence_sufficiency_pct": 95,
            "send_allowed": true,
            "risk_score": 3,
            "hazards": [],
            "summary": "Evidence matches spec.",
            "judge_model": "demo-judge",
            "judge_tier": "tier1_demo",
            "deterministic_secret_hits": [],
            "small_checks": [],
            "duration_ms": 12
        })
        .to_string(),
    );

    let out_ok = Command::new(wb_bin()).env_remove("EVA_STARTED_BY_EVA")
        .args([
            "run",
            "Verify fresh verifier pass path",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--profile",
            "replay",
            "--mode",
            "dark",
            "--min-free-ram-gb",
            "0.01",
            "--verify-cmd",
            ok_verify_cmd(),
            "--proof-verify",
            "--proof-fresh-verifier",
            "--json",
        ])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("WB_ARTIFACTS_DIR", &artifacts)
        .env("WB_EVIDENCE_ENDPOINT", &ep_safe)
        .output()
        .expect("run wb verified");
    assert!(
        out_ok.status.success(),
        "wb verified failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out_ok.stdout),
        String::from_utf8_lossy(&out_ok.stderr)
    );
    let sum_ok: Value = serde_json::from_slice(&out_ok.stdout).expect("parse ok json");
    assert_eq!(sum_ok["proof_report"]["status"], "verified");
    assert_eq!(sum_ok["proof_report"]["fresh_verifier"]["status"], "verified");
    assert!(sum_ok["summary"].as_str().unwrap().contains("[proof=verified]"));
    let ok_run_id = sum_ok["run_id"].as_str().expect("ok run_id");
    let ok_ev_out = Command::new(wb_bin()).env_remove("EVA_STARTED_BY_EVA")
        .args(["events", "--run", ok_run_id, "--json"])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .output()
        .expect("wb events verified");
    let ok_events: Value = serde_json::from_slice(&ok_ev_out.stdout).expect("ok events json");
    assert!(ok_events
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["stage"] == "proof_verify" && e["kind"] == "proof_verified"));

    // 2. Mocked BLOCK evidence check -> run MUST fail, never passing silently.
    let ep_block = spawn_mock_evidence_endpoint(
        json!({
            "verdict": "BLOCK",
            "evidence_sufficiency_pct": 20,
            "send_allowed": false,
            "risk_score": 95,
            "hazards": ["Unverified change"],
            "summary": "Blocked by fresh verifier.",
            "judge_model": "demo-judge",
            "judge_tier": "tier1_demo",
            "deterministic_secret_hits": [],
            "small_checks": [],
            "duration_ms": 9
        })
        .to_string(),
    );

    let out_block = Command::new(wb_bin()).env_remove("EVA_STARTED_BY_EVA")
        .args([
            "run",
            "Verify fresh verifier block path",
            "--repo",
            &repo.to_string_lossy(),
            "--workflow",
            "sdlc",
            "--profile",
            "replay",
            "--mode",
            "dark",
            "--min-free-ram-gb",
            "0.01",
            "--verify-cmd",
            ok_verify_cmd(),
            "--proof-verify",
            "--proof-fresh-verifier",
            "--json",
        ])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .env("WB_ARTIFACTS_DIR", &artifacts)
        .env("WB_EVIDENCE_ENDPOINT", &ep_block)
        .output()
        .expect("run wb blocked");
    assert_eq!(out_block.status.code(), Some(1));
    let sum_block: Value = serde_json::from_slice(&out_block.stdout).expect("parse block json");
    assert_eq!(sum_block["status"], "failed", "blocked proof must fail run: {sum_block}");
    assert_eq!(sum_block["proof_report"]["status"], "failed");
    assert_eq!(
        sum_block["proof_report"]["fresh_verifier"]["status"],
        "failed"
    );
    let block_run_id = sum_block["run_id"].as_str().expect("block run_id");
    let block_ev_out = Command::new(wb_bin()).env_remove("EVA_STARTED_BY_EVA")
        .args(["events", "--run", block_run_id, "--json"])
        .env("USERPROFILE", &home)
        .env("HOME", &home)
        .output()
        .expect("wb events failed");
    let block_events: Value = serde_json::from_slice(&block_ev_out.stdout).expect("block events json");
    assert!(block_events
        .as_array()
        .unwrap()
        .iter()
        .any(|e| e["stage"] == "proof_verify" && e["kind"] == "proof_failed"));
}

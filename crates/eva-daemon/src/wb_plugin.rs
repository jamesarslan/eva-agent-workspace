//! Workbench CLI (`wb v1.8.0+`) Plugin Adapter.
//!
//! Clean, decoupled integration over `wb`'s read-only JSON surfaces (`wb status --json`,
//! `wb watch-events --once --json`, `wb doctor --json`) and explicit owner-approved actions
//! (`wb run --bg`; `wb approve` / `wb reject` via `approvals_exec`).

use std::process::{Command, Stdio};

use eva_worklevel::WorkLevel;
use serde_json::{json, Value};

use crate::config::WorkbenchPluginConfig;
use crate::db::EvaDb;

fn run_wb_json(wb_bin: &str, args: &[&str]) -> Result<Value, String> {
    let out = Command::new(wb_bin)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed invoking `{wb_bin}`: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("`{wb_bin} {}` failed: {err}", args.join(" ")));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str::<Value>(stdout.trim())
        .map_err(|e| format!("Invalid JSON from `{wb_bin}`: {e}"))
}

pub fn fetch_wb_status(cfg: &WorkbenchPluginConfig) -> Value {
    match run_wb_json(&cfg.wb_bin, &["status", "--json"]) {
        Ok(v) => v,
        Err(e) => json!({ "error": e, "instances": [] }),
    }
}

pub fn fetch_wb_doctor(cfg: &WorkbenchPluginConfig, profile: &str) -> Value {
    match run_wb_json(&cfg.wb_bin, &["doctor", "--profile", profile, "--json"]) {
        Ok(v) => v,
        Err(e) => json!({ "error": e }),
    }
}

/// Plain title for a Workbench inbox card.
pub fn workbench_card_title(category: &str, run_id: &str, repo: &str) -> String {
    let prefix = match category {
        "pending_approval" => "Approval needed",
        "stall_detected" => "Run stalled",
        _ => "Run failed",
    };
    if repo.trim().is_empty() {
        format!("{prefix}: {run_id}")
    } else {
        format!("{prefix}: {run_id} ({repo})")
    }
}

fn clean_one_line_reason(reason: &str) -> String {
    let trimmed = reason.trim();
    let stripped = if let Some(rest) = trimmed.strip_prefix('[') {
        rest.find(']').map(|i| rest[i + 1..].trim()).unwrap_or(trimmed)
    } else {
        trimmed
    };
    let one_line = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.is_empty() {
        return "the check did not pass.".to_string();
    }
    if !crate::evidence_gate::scan_deterministic_secrets(&one_line).is_empty() {
        return "details hidden because the output may contain a secret; inspect the run locally.".to_string();
    }
    let cleaned = one_line
        .replace("terminal failure", "failure")
        .replace("Terminal failure", "Failure")
        .replace("TERMINAL FAILURE", "failure");
    cleaned.chars().take(200).collect()
}

/// Plain-language body for a failed Workbench run card and notice (never says "terminal failure").
pub fn format_failure_card_body(run_id: &str, repo: &str, reason: &str) -> String {
    let where_part = if repo.trim().is_empty() {
        format!("Run {run_id}")
    } else {
        format!("Run {run_id} in {repo}")
    };
    let one_line = clean_one_line_reason(reason);
    format!(
        "{where_part} ended without delivering.\nReason: {one_line}\nInspect with `wb status {run_id}` or resume with `wb resume {run_id} --approve`."
    )
}

fn close_resolved_failure_cards(cfg: &WorkbenchPluginConfig, db: &EvaDb) -> Result<(), String> {
    let pending_ids = db.list_pending_wb_failure_run_ids()?;
    if pending_ids.is_empty() {
        return Ok(());
    }
    let status_val = fetch_wb_status(cfg);
    let Some(instances) = status_val.get("instances").and_then(|v| v.as_array()) else {
        return Ok(());
    };
    for inst in instances {
        let Some(id) = inst.get("instance_id").and_then(|v| v.as_str()) else {
            continue;
        };
        if !pending_ids.iter().any(|p| p == id) {
            continue;
        }
        let st = inst.get("status").and_then(|v| v.as_str()).unwrap_or("");
        if matches!(st, "completed" | "merged") {
            let note = format!("Closed automatically: run {id} has since {st}.");
            if db.close_pending_wb_failure_cards(id, &note)? > 0 {
                db.append_audit("sentinel", "close_wb_failure_card", &format!("{id}: {note}"));
            }
        }
    }
    Ok(())
}

/// Strictly read-only Sentinel poll: invokes `wb watch-events --once --json` and converts
/// actionable items into deduplicated Eva Inbox Approval Cards. Returns newly enqueued notifications.
pub fn poll_workbench_into_inbox(cfg: &WorkbenchPluginConfig, db: &EvaDb) -> Result<Vec<String>, String> {
    let stall_s = cfg.stall_secs.to_string();
    let rep = run_wb_json(
        &cfg.wb_bin,
        &[
            "watch-events",
            "--watcher-id",
            &cfg.watcher_id,
            "--once",
            "--stall-secs",
            &stall_s,
            "--json",
        ],
    )?;
    let empty: Vec<Value> = Vec::new();
    let items = rep.get("digest").and_then(|d| d.as_array()).unwrap_or(&empty);
    let mut added = Vec::new();
    for item in items {
        let dedupe_key = item["dedupe_key"].as_str().unwrap_or("");
        let category = item["category"].as_str().unwrap_or("info");
        let run_id = item["run_id"].as_str().unwrap_or("");
        let repo = item["repo"].as_str().unwrap_or("");
        let reason = item["reason"].as_str().unwrap_or("");
        if dedupe_key.is_empty() || run_id.is_empty() {
            continue;
        }
        let kind = match category {
            "pending_approval" => "wb_approval",
            "stall_detected" => "wb_stall",
            "terminal_failure" | "failed" | "blocked" => "wb_failure",
            _ => continue,
        };
        if kind == "wb_failure" && db.has_wb_failure_card_for_run(run_id)? {
            continue;
        }
        let title = workbench_card_title(category, run_id, repo);
        let body = if category == "blocked" || crate::runs::is_guard_event_reason(reason) {
            crate::runs::guard_detail(reason)
        } else if kind == "wb_failure" {
            format_failure_card_body(run_id, repo, reason)
        } else {
            reason.to_string()
        };
        let payload = json!({ "wb_run_id": run_id, "category": category }).to_string();
        if db.enqueue_approval_if_new(dedupe_key, "sentinel", kind, &title, &body, &payload)? {
            // v0.9.1: the exact argv a decision would run is stored with the card now.
            crate::approvals_exec::ensure_plan_by_dedupe(db, dedupe_key, &cfg.wb_bin);
            db.append_audit("sentinel", "enqueue_wb_card", &format!("{title}: {body}"));
            added.push(format!("{title}\n{body}\nOpen the Eva dashboard or send /inbox"));
        }
    }
    close_resolved_failure_cards(cfg, db)?;
    Ok(added)
}

// v0.9.1: `wb approve` / `wb reject` run only through `approvals_exec` (claim, single execution,
// `uncertain` on interruption); the v0.9.0 direct executor was removed.

/// Dispatch a detached SWE run via Workbench CLI (`wb run --bg`) under a run route `policy`
/// (v0.9.4, `crate::route`): under `agy-only` the profile is always `agy-cli`, `--policy agy-only`
/// is passed only when the installed wb advertises it, and nothing is launched when `agy` is missing.
///
/// The run gets `--safety <safety level>` (the computer's safety level, see `eva-worklevel`).
pub fn launch_wb_task(
    cfg: &WorkbenchPluginConfig,
    repo: &str,
    profile: &str,
    workflow: &str,
    task: &str,
    policy: &str,
    work: WorkLevel,
) -> Result<String, String> {
    launch_wb_task_with(cfg, repo, profile, workflow, task, policy, &crate::route::BinEnv::from_process(), work)
}

/// The sentence used when a swarm is asked for at Safe.
pub const SAFE_REFUSES_SWARM: &str = "This computer is at the Safe level, and a swarm runs several workers that cannot be held to it, so Eva did not start it. Run one task instead, or raise the level at the computer with `eva level balanced`.";

/// The sentence used when the computer is at Safe but the installed wb has no `--safety`.
pub const SAFE_NEEDS_NEWER_WB: &str = "This computer is at the Safe level, but the installed wb cannot keep its workers to that level (it has no --safety option). Update wb, then run again.";

/// The `--safety` arguments for the computer's safety level. An older wb without `--safety` runs
/// as it always did (Balanced); at Safe that is not enough, so the launch is refused.
pub fn safety_launch_args(cfg: &WorkbenchPluginConfig, work: WorkLevel) -> Result<Vec<String>, String> {
    if crate::route::wb_knows_safety(&cfg.wb_bin) {
        return Ok(vec!["--safety".to_string(), work.as_str().to_string()]);
    }
    if work == WorkLevel::Safe {
        return Err(SAFE_NEEDS_NEWER_WB.to_string());
    }
    Ok(Vec::new())
}

/// The profile and extra `wb run` arguments a launch under `policy` and the computer's work
/// level uses; `Err` (a plain sentence) when the policy or level forbids launching at all.
pub fn policy_launch_args(
    cfg: &WorkbenchPluginConfig,
    profile: &str,
    policy: &str,
    env: &crate::route::BinEnv,
    work: WorkLevel,
) -> Result<(String, Vec<String>), String> {
    let safety = safety_launch_args(cfg, work)?;
    if policy != crate::route::POLICY_AGY_ONLY {
        return Ok((profile.to_string(), safety));
    }
    if env.resolve("agy").is_none() {
        return Err(crate::route::AGY_MISSING.to_string());
    }
    let mut extra = if crate::route::wb_knows_agy_only(&cfg.wb_bin) {
        vec!["--policy".to_string(), crate::route::POLICY_AGY_ONLY.to_string()]
    } else {
        Vec::new()
    };
    extra.extend(safety);
    Ok((crate::route::AGY_PROFILE.to_string(), extra))
}

#[allow(clippy::too_many_arguments)]
pub fn launch_wb_task_with(
    cfg: &WorkbenchPluginConfig,
    repo: &str,
    profile: &str,
    workflow: &str,
    task: &str,
    policy: &str,
    env: &crate::route::BinEnv,
    work: WorkLevel,
) -> Result<String, String> {
    let (profile, extra) = policy_launch_args(cfg, profile, policy, env, work)?;
    let mut args: Vec<String> = ["run", "--repo", repo, "--profile", &profile, "--workflow", workflow].iter().map(|s| s.to_string()).collect();
    args.extend(extra);
    args.push("--bg".into());
    args.push(task.to_string());
    let out = Command::new(&cfg.wb_bin)
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed launching `wb run`: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(if text.is_empty() { "Detached wb run spawned.".into() } else { text })
    } else {
        Err(format!("wb run failed: {err} {text}"))
    }
}

/// Launch a bounded 2-builder + verifier swarm via `wb swarm run <manifest> --repo <repo> --json`.
///
/// `wb swarm` has no `--safety`, so a swarm is not started at the Safe level.
pub fn launch_wb_swarm(
    cfg: &WorkbenchPluginConfig,
    repo: &str,
    manifest_json: &str,
    work: WorkLevel,
) -> Result<Value, String> {
    if work == WorkLevel::Safe {
        return Err(SAFE_REFUSES_SWARM.to_string());
    }
    let tmp = std::env::temp_dir().join(format!("eva-swarm-{}.json", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, manifest_json).map_err(|e| format!("Failed writing swarm manifest: {e}"))?;
    let out = Command::new(&cfg.wb_bin)
        .args(["swarm", "run", &tmp.to_string_lossy(), "--repo", repo, "--json"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Failed launching `wb swarm`: {e}"))?;
    let _ = std::fs::remove_file(&tmp);
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if let Ok(v) = serde_json::from_str::<Value>(&stdout) {
        return Ok(v);
    }
    if out.status.success() {
        Ok(json!({ "ok": true, "output": stdout }))
    } else {
        Err(format!("wb swarm failed: {stderr} {stdout}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watcher_blocked_approvals_use_plain_guard_detail_and_hide_secrets() {
        let dir = std::env::temp_dir().join(format!("eva-wb-guard-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let planted = format!("{}{}", "AKIA", "9999888877776666");
        let digest = json!({
            "digest": [
                {
                    "dedupe_key": "k-secret",
                    "category": "blocked",
                    "run_id": "run-20261204-100010-0001",
                    "repo": "demo-repo",
                    "reason": format!("[GUARD] Run blocked: guardrails found 1 security issue(s) in the changes. [1 findings (tracked+untracked), main_ref_ok=true] {planted}")
                },
                {
                    "dedupe_key": "k-commit",
                    "category": "failed",
                    "run_id": "run-20261204-100011-0002",
                    "repo": "demo-repo",
                    "reason": format!("git commit failed (rc=Some(1)): rejected {planted}")
                },
                {
                    "dedupe_key": "k-merge",
                    "category": "blocked",
                    "run_id": "run-20261204-100012-0003",
                    "repo": "demo-repo",
                    "reason": "Merge conflict/failure (aborted cleanly on target repo): CONFLICT"
                },
                {
                    "dedupe_key": "k-missing",
                    "category": "blocked",
                    "run_id": "run-20261204-100013-0004",
                    "repo": "demo-repo",
                    "reason": "Verification command `pytest` exited without status"
                },
                {
                    "dedupe_key": "k-timeout",
                    "category": "blocked",
                    "run_id": "run-20261204-100014-0005",
                    "repo": "demo-repo",
                    "reason": "Verification command `cargo test` timed out after 120s."
                }
            ]
        });
        let out_file = dir.join("watch.json");
        std::fs::write(&out_file, digest.to_string()).unwrap();
        let wb = crate::omp_subagent::write_test_script(
            &dir,
            "fake-wb",
            &format!("cat '{}'", out_file.display()),
            &format!("type \"{}\"", out_file.display()),
        );

        let mut cfg = WorkbenchPluginConfig::default();
        cfg.wb_bin = wb.display().to_string();
        let notes = poll_workbench_into_inbox(&cfg, &db).unwrap();
        assert_eq!(notes.len(), 5);
        for n in &notes {
            assert!(!n.contains(&planted), "notification leaked secret: {n}");
            assert!(!n.contains("[GUARD]"), "notification kept raw [GUARD] line: {n}");
        }

        let cards = db.list_approvals(50).unwrap();
        let body_of = |key: &str| {
            cards
                .iter()
                .find(|c| c.dedupe_key == key)
                .map(|c| c.body.clone())
                .expect("card exists")
        };
        assert_eq!(
            body_of("k-secret"),
            "Held back: the check before delivery found 1 possible secret in the changes. Nothing was committed. Open the run's folder to look, remove it, then retry."
        );
        assert_eq!(
            body_of("k-commit"),
            "Held back: saving the changes with git commit failed. Open the run's folder to check the git status, then retry."
        );
        assert_eq!(
            body_of("k-merge"),
            "Held back: merging the run's branch into the main branch failed. The work is kept on the run's branch and needs to be merged by hand."
        );
        assert_eq!(
            body_of("k-missing"),
            "Held back: the check command `pytest` was not found on this computer. Nothing was committed."
        );
        assert_eq!(
            body_of("k-timeout"),
            "Held back: the check command `cargo test` timed out before it finished. Nothing was committed."
        );
        for c in &cards {
            assert!(!c.body.contains(&planted), "approval card leaked secret");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn daemon_failure_notice_is_single_plain_and_closes_when_run_recovers() {
        let dir = std::env::temp_dir().join(format!("eva-wb-fail-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        crate::approvals_exec::init_schema(&db).unwrap();

        let watch_file = dir.join("watch.json");
        let status_file = dir.join("status.json");

        // Poll 1: two failure items for the same failed run (e.g. legacy pair), zero for a repaired run.
        let watch1 = json!({
            "digest": [
                {
                    "dedupe_key": "sentinel:run-20261204-120000-aaaa:1:terminal_failure:1",
                    "category": "terminal_failure",
                    "run_id": "run-20261204-120000-aaaa",
                    "repo": "demo-repo",
                    "reason": "[GATE 3/3] `gates/run.sh` FAILED — test_parser failed"
                },
                {
                    "dedupe_key": "sentinel:run-20261204-120000-aaaa:1:run_failed:2",
                    "category": "terminal_failure",
                    "run_id": "run-20261204-120000-aaaa",
                    "repo": "demo-repo",
                    "reason": "[DISTIL] FAILED"
                }
            ]
        });
        let status1 = json!({
            "instances": [
                { "instance_id": "run-20261204-120000-aaaa", "status": "failed" },
                { "instance_id": "run-20261204-120001-bbbb", "status": "completed" }
            ]
        });
        std::fs::write(&watch_file, watch1.to_string()).unwrap();
        std::fs::write(&status_file, status1.to_string()).unwrap();

        let wb = crate::omp_subagent::write_test_script(
            &dir,
            "fake-wb",
            &format!(
                "if [ \"$1\" = \"status\" ]; then cat '{}'; else cat '{}'; fi",
                status_file.display(),
                watch_file.display()
            ),
            &format!(
                "if \"%~1\"==\"status\" (\n  type \"{}\"\n) else (\n  type \"{}\"\n)",
                status_file.display(),
                watch_file.display()
            ),
        );

        let mut cfg = WorkbenchPluginConfig::default();
        cfg.wb_bin = wb.display().to_string();

        let notes1 = poll_workbench_into_inbox(&cfg, &db).unwrap();
        assert_eq!(notes1.len(), 1, "expected exactly 1 notice for 1 failed run: {notes1:?}");
        let notice = &notes1[0];
        assert!(!notice.to_ascii_lowercase().contains("terminal failure"), "notice must not say terminal failure: {notice}");
        assert!(notice.contains("run-20261204-120000-aaaa"), "notice missing run id: {notice}");
        assert!(notice.contains("demo-repo"), "notice missing repo: {notice}");
        assert!(notice.contains("ended without delivering"), "notice missing plain outcome: {notice}");
        assert!(notice.contains("test_parser failed"), "notice missing check reason: {notice}");
        assert!(notice.contains("wb status run-20261204-120000-aaaa"), "notice missing next action: {notice}");

        let cards1 = db.list_approvals(50).unwrap();
        assert_eq!(cards1.len(), 1);
        assert_eq!(cards1[0].status, "pending");

        // Poll 2: run is later completed (e.g. re-run or restore under the same id) -> card closes with a sentence.
        std::fs::write(&watch_file, json!({ "digest": [] }).to_string()).unwrap();
        std::fs::write(
            &status_file,
            json!({
                "instances": [
                    { "instance_id": "run-20261204-120000-aaaa", "status": "completed" }
                ]
            })
            .to_string(),
        )
        .unwrap();

        let notes2 = poll_workbench_into_inbox(&cfg, &db).unwrap();
        assert!(notes2.is_empty(), "closing a card should not send a failure notice: {notes2:?}");
        let cards2 = db.list_approvals(50).unwrap();
        assert_eq!(cards2.len(), 1);
        assert_eq!(cards2[0].status, "closed");
        let note = cards2[0].decision_note.as_deref().unwrap_or("");
        assert!(
            note.contains("run-20261204-120000-aaaa") && note.contains("completed"),
            "expected closing sentence, got: {note}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Bounded 2-Builder + Independent Verifier Micro-DAG Swarm (P2 — v1.9.0).
//!
//! Enforces:
//! - Pre-launch disjoint file-ownership validation (rejects exact & prefix overlaps)
//! - 1 fresh isolated Git worktree per builder + 1 integration worktree
//! - Post-build ownership boundary verification (rejects out-of-scope file edits)
//! - Typed SQLite swarm board events (`assignment | observation | blocker | review_request | result`)
//! - Deterministic `acceptance_cmd` verification that ALWAYS outranks model verifier votes

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread;
use std::time::Instant;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::engine::{
    collect_whole_patch_for_guardrails, commit_identity_args, run_verification_gate,
    stage_worktree_changes, CheckOutcome,
};
use crate::harnesses::{invoke_profile, InvokeOpts};
use crate::registry_db::RegistryDb;
use crate::system::wait_for_ram_headroom;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BuilderSpec {
    pub id: String,
    pub task: String,
    pub owned_paths: Vec<String>,
    #[serde(default = "default_builder_profile")]
    pub profile: String,
}

fn default_builder_profile() -> String {
    "auto".into()
}

fn default_timeout() -> u64 {
    1200
}

fn default_ram() -> f64 {
    2.0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwarmManifest {
    pub goal: String,
    #[serde(default)]
    pub shared_interfaces: String,
    pub builders: Vec<BuilderSpec>,
    pub acceptance_cmd: String,
    #[serde(default = "default_builder_profile")]
    pub verifier_profile: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_ram")]
    pub min_free_ram_gb: f64,
    #[serde(default)]
    pub keep_worktrees: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwarmBoardEvent {
    pub id: i64,
    pub swarm_id: String,
    pub worker_id: String,
    pub kind: String, // assignment | observation | blocker | review_request | result
    pub summary: String,
    pub detail_json: String,
    pub occurred_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SwarmRunSummary {
    pub swarm_id: String,
    pub status: String, // verified | failed | blocked
    pub base_commit: String,
    pub integration_branch: String,
    pub commit_sha: String,
    pub check_outcome: CheckOutcome,
    pub check_evidence: String,
    pub verifier_verdict: String,
    pub deterministic_outranked_model: bool,
    pub builders_completed: usize,
    pub duration_s: f64,
    pub summary: String,
}

pub fn normalize_rel_path(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    while let Some(rest) = s.strip_prefix("./") {
        s = rest.to_string();
    }
    while s.ends_with('/') && s.len() > 1 {
        s.pop();
    }
    s
}

pub fn path_is_owned(rel_path: &str, owned_paths: &[String]) -> bool {
    let target = normalize_rel_path(rel_path);
    for raw_own in owned_paths {
        let own = normalize_rel_path(raw_own);
        if own.is_empty() {
            continue;
        }
        if target == own || target.starts_with(&format!("{own}/")) {
            return true;
        }
    }
    false
}

/// Reject empty builder lists, empty ownership scopes, duplicate IDs, or any overlapping file/directory paths.
pub fn validate_disjoint_ownership(builders: &[BuilderSpec]) -> Result<(), String> {
    if builders.is_empty() {
        return Err("Swarm manifest must define at least 1 builder".into());
    }
    if builders.len() > 4 {
        return Err("Bounded micro-DAG supports at most 4 builders (recommended: 2 builders + 1 verifier)".into());
    }
    let mut seen_ids = std::collections::HashSet::new();
    let mut owners: Vec<(String, String)> = Vec::new();
    for b in builders {
        if b.id.trim().is_empty() {
            return Err("Builder spec has empty `id`".into());
        }
        if !seen_ids.insert(b.id.clone()) {
            return Err(format!("Duplicate builder id `{}`", b.id));
        }
        if b.owned_paths.is_empty() {
            return Err(format!("Builder `{}` must declare explicit `owned_paths`", b.id));
        }
        for raw in &b.owned_paths {
            let norm = normalize_rel_path(raw);
            if norm.is_empty() || norm == "." || norm == "*" || norm.contains("..") {
                return Err(format!(
                    "Builder `{}` declared invalid or overly broad ownership path `{raw}`",
                    b.id
                ));
            }
            for (prev_owner, prev_path) in &owners {
                if prev_owner == &b.id {
                    continue;
                }
                let overlaps = norm == *prev_path
                    || norm.starts_with(&format!("{prev_path}/"))
                    || prev_path.starts_with(&format!("{norm}/"));
                if overlaps {
                    return Err(format!(
                        "Overlapping ownership rejected before launch: `{}` (`{norm}`) conflicts with `{prev_owner}` (`{prev_path}`)",
                        b.id
                    ));
                }
            }
            owners.push((b.id.clone(), norm));
        }
    }
    Ok(())
}

pub fn sample_manifest() -> SwarmManifest {
    SwarmManifest {
        goal: "Implement two disjoint modules and verify integration".into(),
        shared_interfaces: "Keep shared entry points owned by a single builder; expose typed DTOs.".into(),
        builders: vec![
            BuilderSpec {
                id: "builder-a".into(),
                task: "Implement module A and its unit tests".into(),
                owned_paths: vec!["src/module_a".into()],
                profile: "omp-gemini".into(),
            },
            BuilderSpec {
                id: "builder-b".into(),
                task: "Implement module B and its unit tests".into(),
                owned_paths: vec!["src/module_b".into()],
                profile: "omp-gemini".into(),
            },
        ],
        acceptance_cmd: "cargo test --quiet".into(),
        verifier_profile: "omp-claude".into(),
        timeout_secs: 1200,
        min_free_ram_gb: 2.0,
        keep_worktrees: false,
    }
}

fn git_out(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = crate::background_command("git")
        .args(["-C", &dir.to_string_lossy()])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git spawn failed: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

fn changed_files_in_worktree(wt: &Path, base_commit: &str) -> Vec<String> {
    let mut files = Vec::new();
    if let Ok(tracked) = git_out(wt, &["diff", "--name-only", base_commit]) {
        for l in tracked.lines().map(str::trim).filter(|s| !s.is_empty()) {
            files.push(normalize_rel_path(l));
        }
    }
    if let Ok(untracked) = git_out(wt, &["ls-files", "--others", "--exclude-standard"]) {
        for l in untracked.lines().map(str::trim).filter(|s| !s.is_empty()) {
            let norm = normalize_rel_path(l);
            if !files.contains(&norm) {
                files.push(norm);
            }
        }
    }
    files
}

fn add_worktree(repo: &Path, wt: &Path, branch: &str, base: &str) -> Result<(), String> {
    crate::engine::ensure_workbench_dir_excluded(repo);
    if let Some(p) = wt.parent() {
        let _ = fs::create_dir_all(p);
    }
    git_out(
        repo,
        &["worktree", "add", "-b", branch, &wt.to_string_lossy(), base],
    )?;
    Ok(())
}

fn remove_worktree(repo: &Path, wt: &Path) {
    let _ = git_out(repo, &["worktree", "remove", "--force", &wt.to_string_lossy()]);
    let _ = fs::remove_dir_all(wt);
}

/// Apply all modified/untracked files from `src_wt` into `dst_wt` for verified disjoint paths.
fn copy_owned_changes(src_wt: &Path, dst_wt: &Path, changed_files: &[String]) -> Result<(), String> {
    for rel in changed_files {
        let src = src_wt.join(rel);
        let dst = dst_wt.join(rel);
        if src.is_file() {
            if let Some(p) = dst.parent() {
                fs::create_dir_all(p).map_err(|e| format!("mkdir failed for {rel}: {e}"))?;
            }
            fs::copy(&src, &dst).map_err(|e| format!("copy failed for {rel}: {e}"))?;
        } else if dst.exists() {
            fs::remove_file(&dst).map_err(|e| format!("remove failed for {rel}: {e}"))?;
        }
    }
    Ok(())
}

/// Core reusable composition & verification routine (exercised directly by both CLI runs and P2 unit tests).
pub fn compose_and_verify_swarm(
    db: &RegistryDb,
    repo: &Path,
    swarm_id: &str,
    base_commit: &str,
    manifest: &SwarmManifest,
    builder_worktrees: &[(BuilderSpec, PathBuf)],
    t0: Instant,
) -> Result<SwarmRunSummary, String> {
    // 1. Validate every builder's edits stay strictly inside its owned_paths & pass guardrails
    let mut collected: Vec<(BuilderSpec, PathBuf, Vec<String>)> = Vec::new();
    for (spec, wt) in builder_worktrees {
        let changed = changed_files_in_worktree(wt, base_commit);
        for f in &changed {
            if !path_is_owned(f, &spec.owned_paths) {
                let msg = format!(
                    "Ownership violation: builder `{}` modified `{f}` outside owned_paths {:?}",
                    spec.id, spec.owned_paths
                );
                let _ = db.post_swarm_event(swarm_id, &spec.id, "blocker", &msg, "{}");
                return Ok(SwarmRunSummary {
                    swarm_id: swarm_id.into(),
                    status: "blocked".into(),
                    base_commit: base_commit.into(),
                    integration_branch: String::new(),
                    commit_sha: String::new(),
                    check_outcome: CheckOutcome::Blocked,
                    check_evidence: msg.clone(),
                    verifier_verdict: "SKIPPED".into(),
                    deterministic_outranked_model: false,
                    builders_completed: collected.len(),
                    duration_s: (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
                    summary: msg,
                });
            }
        }
        let snap = collect_whole_patch_for_guardrails(wt, base_commit);
        if !snap.findings.is_empty() {
            let msg = format!(
                "Guardrails blocked builder `{}`: {} BiDi/secret finding(s)",
                spec.id,
                snap.findings.len()
            );
            let _ = db.post_swarm_event(swarm_id, &spec.id, "blocker", &msg, "{}");
            return Ok(SwarmRunSummary {
                swarm_id: swarm_id.into(),
                status: "blocked".into(),
                base_commit: base_commit.into(),
                integration_branch: String::new(),
                commit_sha: String::new(),
                check_outcome: CheckOutcome::Blocked,
                check_evidence: msg.clone(),
                verifier_verdict: "SKIPPED".into(),
                deterministic_outranked_model: false,
                builders_completed: collected.len(),
                duration_s: (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
                summary: msg,
            });
        }
        let _ = db.post_swarm_event(
            swarm_id,
            &spec.id,
            "review_request",
            &format!("Ready for integration ({} changed file(s))", changed.len()),
            &serde_json::to_string(&changed).unwrap_or_else(|_| "[]".into()),
        );
        collected.push((spec.clone(), wt.clone(), changed));
    }

    // 2. Create fresh integration worktree and compose disjoint patches once
    let int_branch = format!("wb/{swarm_id}");
    let int_wt = repo.join(".workbench-cli").join("worktrees").join(swarm_id);
    add_worktree(repo, &int_wt, &int_branch, base_commit)?;

    let mut total_files = 0usize;
    for (_spec, wt, files) in &collected {
        copy_owned_changes(wt, &int_wt, files)?;
        total_files += files.len();
    }

    // 3. Deterministic acceptance check FIRST (ALWAYS outranks model vote!)
    let verify_rep = run_verification_gate(
        Some(manifest.acceptance_cmd.as_str()),
        &int_wt,
        manifest.timeout_secs.clamp(5, 900),
    );
    let _ = db.post_swarm_event(
        swarm_id,
        "integration",
        "observation",
        &format!("Deterministic acceptance `{}` -> {}", manifest.acceptance_cmd, verify_rep.outcome.as_str()),
        "{}",
    );

    // 4. Independent read-only Verifier against composed diff + deterministic test output
    let composed_diff = git_out(&int_wt, &["diff", base_commit]).unwrap_or_default();
    let verifier_prompt = format!(
        "Independent Read-Only Verifier for Swarm `{swarm_id}`.\n\
         GOAL: {}\n\
         DETERMINISTIC CHECK (`{}`): {}\n\
         EVIDENCE:\n{}\n\
         COMPOSED DIFF (truncated):\n{}\n\
         Return concise verdict starting with PASS or FAIL.",
        manifest.goal,
        manifest.acceptance_cmd,
        verify_rep.outcome.as_str(),
        verify_rep.evidence.chars().take(1200).collect::<String>(),
        composed_diff.chars().take(2400).collect::<String>()
    );
    let model_verdict = match invoke_profile(&InvokeOpts {
        profile: manifest.verifier_profile.clone(),
        cwd: int_wt.clone(),
        system_prompt: "You are an independent read-only SWE verifier. Judge strictly from diff and test evidence.".into(),
        prompt: verifier_prompt,
        read_only: true,
        model_override: String::new(),
        effort: String::new(),
        local_url: String::new(),
        claude_config_dir: String::new(),
        timeout_secs: manifest.timeout_secs.min(600),
        run_id: None,
        policy: "default".into(),
        safety: crate::safety::Safety::Balanced,
        check_commands: Vec::new(),
    }) {
        Ok(r) => {
            if r.content.to_uppercase().contains("FAIL") {
                "FAIL".to_string()
            } else {
                "PASS".to_string()
            }
        }
        Err(e) => format!("ERROR: {e}"),
    };

    // GOLDEN RULE: Deterministic check outranks model vote!
    let deterministic_outranked_model =
        verify_rep.outcome != CheckOutcome::Pass && model_verdict == "PASS";
    let final_status = match verify_rep.outcome {
        CheckOutcome::Pass => {
            if model_verdict == "FAIL" {
                "failed"
            } else {
                "verified"
            }
        }
        CheckOutcome::Blocked => "blocked",
        CheckOutcome::Fail | CheckOutcome::NotRun => "failed",
    };

    let mut commit_sha = String::new();
    if final_status == "verified" && total_files > 0 && stage_worktree_changes(&int_wt)? {
        let identity = commit_identity_args(&int_wt);
        let message = format!("wb({swarm_id}): {}", manifest.goal.chars().take(60).collect::<String>());
        let mut commit_args: Vec<&str> = identity.iter().map(String::as_str).collect();
        commit_args.extend(["commit", "-m", &message]);
        git_out(&int_wt, &commit_args)?;
        commit_sha = git_out(&int_wt, &["rev-parse", "HEAD"])?.trim().to_string();
    }

    let summary_text = format!(
        "SWARM {} [check={}, verifier={}, outranked={}, commit={}, files={}]",
        final_status.to_uppercase(),
        verify_rep.outcome.as_str(),
        model_verdict,
        deterministic_outranked_model,
        if commit_sha.is_empty() { "none" } else { &commit_sha[..commit_sha.len().min(12)] },
        total_files
    );
    let _ = db.post_swarm_event(swarm_id, "verifier", "result", &summary_text, "{}");

    if !manifest.keep_worktrees && final_status == "verified" {
        for (_, wt) in builder_worktrees {
            remove_worktree(repo, wt);
        }
        remove_worktree(repo, &int_wt);
    }

    Ok(SwarmRunSummary {
        swarm_id: swarm_id.into(),
        status: final_status.into(),
        base_commit: base_commit.into(),
        integration_branch: int_branch,
        commit_sha,
        check_outcome: verify_rep.outcome,
        check_evidence: verify_rep.evidence,
        verifier_verdict: model_verdict,
        deterministic_outranked_model,
        builders_completed: collected.len(),
        duration_s: (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
        summary: summary_text,
    })
}

pub fn run_bounded_swarm(repo: &Path, manifest: SwarmManifest) -> Result<SwarmRunSummary, String> {
    let t0 = Instant::now();
    validate_disjoint_ownership(&manifest.builders)?;
    let _ = wait_for_ram_headroom(manifest.min_free_ram_gb, 30)?;

    let base_commit = git_out(repo, &["rev-parse", "HEAD"])?.trim().to_string();
    let short_uid = &Uuid::new_v4().simple().to_string()[..4];
    let swarm_id = format!("swarm-{}-{short_uid}", Utc::now().format("%Y%m%d-%H%M%S"));
    let db = RegistryDb::open_default()?;

    // Prepare isolated worktrees serially (git worktree lock safety), then run builders in parallel!
    let mut prepared: Vec<(BuilderSpec, PathBuf)> = Vec::new();
    for b in &manifest.builders {
        let br = format!("wb/{swarm_id}-{}", b.id);
        let wt = repo.join(".workbench-cli").join("worktrees").join(format!("{swarm_id}-{}", b.id));
        add_worktree(repo, &wt, &br, &base_commit)?;
        let _ = db.post_swarm_event(
            &swarm_id,
            &b.id,
            "assignment",
            &format!("Assigned owned_paths={:?}: {}", b.owned_paths, b.task),
            "{}",
        );
        prepared.push((b.clone(), wt));
    }

    let mut handles = Vec::new();
    for (spec, wt) in &prepared {
        let s = spec.clone();
        let w = wt.clone();
        let goal = manifest.goal.clone();
        let iface = manifest.shared_interfaces.clone();
        let to = manifest.timeout_secs;
        handles.push(thread::spawn(move || {
            let prompt = format!(
                "SWARM GOAL: {goal}\nSHARED INTERFACES: {iface}\n\
                 YOUR OWNED PATHS (DO NOT EDIT OUTSIDE THESE): {:?}\n\
                 TASK:\n{}",
                s.owned_paths, s.task
            );
            invoke_profile(&InvokeOpts {
                profile: s.profile.clone(),
                cwd: w,
                system_prompt: "You are a scoped Swarm Builder in an isolated Git worktree. Edit ONLY files inside your owned_paths.".into(),
                prompt,
                read_only: false,
                model_override: String::new(),
                effort: String::new(),
                local_url: String::new(),
                claude_config_dir: String::new(),
                timeout_secs: to,
                run_id: None,
                policy: "default".into(),
                safety: crate::safety::Safety::Balanced,
                check_commands: Vec::new(),
            })
        }));
    }

    for (idx, h) in handles.into_iter().enumerate() {
        let res = h.join().map_err(|_| "Swarm builder thread panicked".to_string())?;
        if let Err(e) = res {
            let bid = &prepared[idx].0.id;
            let _ = db.post_swarm_event(&swarm_id, bid, "blocker", &format!("Builder failed: {e}"), "{}");
            return Err(format!("Builder `{bid}` failed: {e}"));
        }
    }

    compose_and_verify_swarm(&db, repo, &swarm_id, &base_commit, &manifest, &prepared, t0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_ok(dir: &Path, args: &[&str]) {
        git_out(dir, args).unwrap();
    }

    #[test]
    fn rejects_overlapping_ownership_pre_launch() {
        let overlap_exact = vec![
            BuilderSpec { id: "a".into(), task: "t1".into(), owned_paths: vec!["src/lib.rs".into()], profile: "replay".into() },
            BuilderSpec { id: "b".into(), task: "t2".into(), owned_paths: vec!["./src/lib.rs".into()], profile: "replay".into() },
        ];
        assert!(validate_disjoint_ownership(&overlap_exact).is_err());

        let overlap_prefix = vec![
            BuilderSpec { id: "a".into(), task: "t1".into(), owned_paths: vec!["src/auth".into()], profile: "replay".into() },
            BuilderSpec { id: "b".into(), task: "t2".into(), owned_paths: vec!["src/auth/jwt.rs".into()], profile: "replay".into() },
        ];
        assert!(validate_disjoint_ownership(&overlap_prefix).is_err());

        let disjoint = vec![
            BuilderSpec { id: "a".into(), task: "t1".into(), owned_paths: vec!["src/a".into()], profile: "replay".into() },
            BuilderSpec { id: "b".into(), task: "t2".into(), owned_paths: vec!["src/b".into()], profile: "replay".into() },
        ];
        assert!(validate_disjoint_ownership(&disjoint).is_ok());
    }

    #[test]
    fn composes_disjoint_patches_and_deterministic_checks_outrank_model_vote() {
        std::env::set_var("WB_DISABLE_GLOBAL_REGISTRY", "0");
        let root = std::env::temp_dir().join(format!("wb-swarm-test-{}", Uuid::new_v4().simple()));
        let repo = root.join("repo");
        let db_path = root.join("swarm.db");
        fs::create_dir_all(&repo).unwrap();
        let db = RegistryDb::open(db_path).unwrap();

        let init = crate::background_command("git").args(["init", "-b", "main", &repo.to_string_lossy()]).output().unwrap();
        assert!(init.status.success());
        git_ok(&repo, &["config", "user.name", "wb-test"]);
        git_ok(&repo, &["config", "user.email", "wb@test.local"]);
        fs::write(repo.join("README.md"), "# Swarm\n").unwrap();
        git_ok(&repo, &["add", "-A"]);
        git_ok(&repo, &["commit", "-m", "init"]);
        let base = git_out(&repo, &["rev-parse", "HEAD"]).unwrap().trim().to_string();

        // Prepare 2 disjoint builder worktrees with real edits
        let b1 = BuilderSpec { id: "b1".into(), task: "write a".into(), owned_paths: vec!["a.txt".into()], profile: "replay".into() };
        let b2 = BuilderSpec { id: "b2".into(), task: "write b".into(), owned_paths: vec!["b.txt".into()], profile: "replay".into() };
        let wt1 = repo.join(".workbench-cli").join("worktrees").join("test-b1");
        let wt2 = repo.join(".workbench-cli").join("worktrees").join("test-b2");
        add_worktree(&repo, &wt1, "wb/test-b1", &base).unwrap();
        add_worktree(&repo, &wt2, "wb/test-b2", &base).unwrap();
        fs::write(wt1.join("a.txt"), "alpha\n").unwrap();
        fs::write(wt2.join("b.txt"), "beta\n").unwrap();

        // 1. Passing deterministic check -> verified + real 40-char commit SHA
        let m_pass = SwarmManifest {
            goal: "Compose a and b".into(),
            shared_interfaces: String::new(),
            builders: vec![b1.clone(), b2.clone()],
            acceptance_cmd: "echo tests-passed".into(),
            verifier_profile: "replay".into(),
            timeout_secs: 30,
            min_free_ram_gb: 0.05,
            keep_worktrees: true,
        };
        let res_ok = compose_and_verify_swarm(&db, &repo, "swarm-pass-1", &base, &m_pass, &[(b1.clone(), wt1.clone()), (b2.clone(), wt2.clone())], Instant::now()).unwrap();
        assert_eq!(res_ok.status, "verified");
        assert_eq!(res_ok.commit_sha.len(), 40);
        assert!(!res_ok.deterministic_outranked_model);
        let board = db.list_swarm_events("swarm-pass-1").unwrap();
        assert!(board.iter().any(|e| e.kind == "review_request"));
        assert!(board.iter().any(|e| e.kind == "result"));

        // 2. Negative fixture: replay verifier returns PASS, but acceptance_cmd FAILS -> deterministic check MUST outrank!
        let fail_cmd = if cfg!(target_os = "windows") { "exit /b 1" } else { "exit 1" };
        let m_fail = SwarmManifest {
            goal: "Negative test".into(),
            shared_interfaces: String::new(),
            builders: vec![b1.clone(), b2.clone()],
            acceptance_cmd: fail_cmd.into(),
            verifier_profile: "replay".into(),
            timeout_secs: 30,
            min_free_ram_gb: 0.05,
            keep_worktrees: true,
        };
        let res_fail = compose_and_verify_swarm(&db, &repo, "swarm-fail-2", &base, &m_fail, &[(b1.clone(), wt1.clone()), (b2.clone(), wt2.clone())], Instant::now()).unwrap();
        assert_eq!(res_fail.status, "failed");
        assert!(res_fail.deterministic_outranked_model, "deterministic failure must outrank optimistic model PASS");
        assert!(res_fail.commit_sha.is_empty());

        // 3. Ownership violation: b1 touches unauthorized file -> blocked!
        fs::write(wt1.join("unauthorized.txt"), "oops\n").unwrap();
        let res_viol = compose_and_verify_swarm(&db, &repo, "swarm-viol-3", &base, &m_pass, &[(b1, wt1), (b2, wt2)], Instant::now()).unwrap();
        assert_eq!(res_viol.status, "blocked");
        assert!(res_viol.summary.contains("Ownership violation"));

        let _ = fs::remove_dir_all(&root);
    }
}

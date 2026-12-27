//! Repository-level project policy loader (`<repo>/.workbench-cli/policy.toml` or `--policy-file`).
//!
//! Enforces forbidden command patterns, maximum change size (files & lines), and protected paths.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde::Deserialize;

use crate::engine::RunConfig;
use crate::security::{matches_command_pattern, GuardFinding};

pub const DEFAULT_POLICY_REL_PATH: &str = ".workbench-cli/policy.toml";

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct ProjectPolicy {
    pub forbidden_commands: Vec<String>,
    pub max_changed_files: Option<usize>,
    pub max_changed_lines: Option<usize>,
    pub protected_paths: Vec<String>,
}

/// Loads a project policy from `override_path` if supplied, otherwise from
/// `<repo_dir>/.workbench-cli/policy.toml` when present.
pub fn load_project_policy(
    repo_dir: &Path,
    override_path: Option<&Path>,
) -> Result<Option<ProjectPolicy>, String> {
    let path = match override_path {
        Some(p) => p.to_path_buf(),
        None => {
            let default_path = repo_dir.join(DEFAULT_POLICY_REL_PATH);
            if !default_path.exists() {
                return Ok(None);
            }
            default_path
        }
    };

    let raw = fs::read_to_string(&path)
        .map_err(|e| format!("Cannot read project policy file `{}`: {e}", path.display()))?;
    let mut policy: ProjectPolicy = toml::from_str(&raw)
        .map_err(|e| format!("Invalid TOML in project policy file `{}`: {e}", path.display()))?;

    policy.forbidden_commands = clean_patterns(policy.forbidden_commands);
    policy.protected_paths = clean_patterns(policy.protected_paths);

    Ok(Some(policy))
}

fn clean_patterns(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in items {
        let trimmed = raw.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

/// Merges project policy limits and patterns into `RunConfig`.
///
/// Patterns are unioned without duplicates. Size limits keep the stricter bound
/// so a policy file cannot be weakened by a larger CLI limit (or vice versa).
pub fn merge_into_run_config(policy: &ProjectPolicy, cfg: &mut RunConfig) {
    let mut seen_protect: HashSet<String> = cfg.protect_patterns.iter().cloned().collect();
    for pat in &policy.protected_paths {
        if seen_protect.insert(pat.clone()) {
            cfg.protect_patterns.push(pat.clone());
        }
    }

    let mut seen_forbid: HashSet<String> = cfg.forbid_command_patterns.iter().cloned().collect();
    for pat in &policy.forbidden_commands {
        if seen_forbid.insert(pat.clone()) {
            cfg.forbid_command_patterns.push(pat.clone());
        }
    }

    cfg.max_changed_files = match (cfg.max_changed_files, policy.max_changed_files) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    cfg.max_changed_lines = match (cfg.max_changed_lines, policy.max_changed_lines) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };
}

/// Checks a verification command string against forbidden command patterns at preflight.
pub fn check_verify_cmd_against_forbidden(
    verify_cmd: Option<&str>,
    patterns: &[String],
) -> Vec<GuardFinding> {
    let Some(cmd) = verify_cmd.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    if patterns.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    let mut seen = HashSet::new();
    for pat in patterns {
        if matches_command_pattern(cmd, pat) && seen.insert(pat.clone()) {
            findings.push(GuardFinding {
                kind: "forbidden_command".into(),
                detail: format!(
                    "Verification command `{cmd}` violates forbidden_commands rule `{pat}`"
                ),
                path: None,
                pattern: Some(pat.clone()),
                command: Some(cmd.to_string()),
                actual: None,
                limit: None,
            });
        }
    }
    findings
}

/// Checks added lines in a unified diff and untracked file contents against forbidden command patterns.
pub fn find_forbidden_commands_in_diff(
    tracked_diff: &str,
    untracked_contents: &[(&str, &str)],
    patterns: &[String],
) -> Vec<GuardFinding> {
    if patterns.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    let mut seen = HashSet::new();

    for line in tracked_diff.lines() {
        if let Some(added) = line.strip_prefix('+') {
            if added.starts_with("++") {
                continue;
            }
            check_diff_line("git-diff", added, patterns, &mut seen, &mut findings);
        }
    }

    for (rel, content) in untracked_contents {
        for line in content.lines() {
            check_diff_line(rel, line, patterns, &mut seen, &mut findings);
        }
    }

    findings
}

fn check_diff_line(
    source: &str,
    line: &str,
    patterns: &[String],
    seen: &mut HashSet<(String, String)>,
    findings: &mut Vec<GuardFinding>,
) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }
    for pat in patterns {
        if matches_command_pattern(trimmed, pat) && seen.insert((trimmed.to_string(), pat.clone())) {
            let preview: String = trimmed.chars().take(120).collect();
            findings.push(GuardFinding {
                kind: "forbidden_command".into(),
                detail: format!(
                    "Added line in `{source}` violates forbidden_commands rule `{pat}`: `{preview}`"
                ),
                path: Some(source.to_string()),
                pattern: Some(pat.clone()),
                command: Some(preview),
                actual: None,
                limit: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "wb-policy-{label}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn base_cfg(repo: &Path) -> RunConfig {
        RunConfig {
            safety: Default::default(),
            task: "test".into(),
            repo_path: repo.to_path_buf(),
            workflow: "sdlc".into(),
            profile: "replay".into(),
            plan_profile: None,
            review_profile: None,
            mode: "default".into(),
            policy: "default".into(),
            policy_file: None,
            arch_file: None,
            model_override: String::new(),
            effort: String::new(),
            local_url: String::new(),
            claude_config_dir: String::new(),
            min_free_ram_gb: 0.1,
            notify_cmd: None,
            keep_worktree: false,
            merge_on_approve: false,
            timeout_secs: 30,
            verify_cmd: None,
            max_loops: 1,
            critic: false,
            critic_loops: 2,
            reviewers: false,
            strict_review: false,
            negative_test: false,
            test_file_patterns: Vec::new(),
            protect_patterns: vec!["Cargo.lock".into()],
            forbid_command_patterns: vec!["curl * | sh".into()],
            merge_into: None,
            allow_main: false,
            max_changed_lines: Some(500),
            max_changed_files: Some(20),
            require_check: false,
            no_lessons: false,
            skills: Vec::new(),
            proof_verify: false,
            proof_require_artifacts: false,
            proof_urls: Vec::new(),
            proof_fresh_verifier: false,
            proof_protected: Vec::new(),
        }
    }

    #[test]
    fn loads_default_policy_file_from_repo() {
        let dir = temp_dir("default-load");
        assert_eq!(load_project_policy(&dir, None).unwrap(), None);

        let policy_dir = dir.join(".workbench-cli");
        fs::create_dir_all(&policy_dir).unwrap();
        fs::write(
            policy_dir.join("policy.toml"),
            r#"
forbidden_commands = ["rm -rf /", "git push --force"]
max_changed_files = 12
max_changed_lines = 400
protected_paths = ["gates/**", ".github/workflows/**"]
"#,
        )
        .unwrap();

        let loaded = load_project_policy(&dir, None).unwrap().expect("policy");
        assert_eq!(loaded.forbidden_commands, vec!["rm -rf /", "git push --force"]);
        assert_eq!(loaded.max_changed_files, Some(12));
        assert_eq!(loaded.max_changed_lines, Some(400));
        assert_eq!(loaded.protected_paths, vec!["gates/**", ".github/workflows/**"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_override_policy_file_and_errors_on_missing_or_invalid() {
        let dir = temp_dir("override-load");
        let custom = dir.join("custom-policy.toml");
        fs::write(&custom, "max_changed_files = 3\n").unwrap();

        let loaded = load_project_policy(&dir, Some(&custom)).unwrap().expect("policy");
        assert_eq!(loaded.max_changed_files, Some(3));
        assert!(loaded.forbidden_commands.is_empty());

        let missing = dir.join("does-not-exist.toml");
        assert!(load_project_policy(&dir, Some(&missing)).is_err());

        let invalid = dir.join("bad.toml");
        fs::write(&invalid, "max_changed_files = \"not-a-number\"\n").unwrap();
        assert!(load_project_policy(&dir, Some(&invalid)).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn merges_protected_paths_forbidden_commands_and_stricter_size_limits() {
        let dir = temp_dir("merge");
        let mut cfg = base_cfg(&dir);
        let policy = ProjectPolicy {
            forbidden_commands: vec!["curl * | sh".into(), "git push --force".into()],
            max_changed_files: Some(10),
            max_changed_lines: Some(1000),
            protected_paths: vec!["Cargo.lock".into(), "gates/**".into()],
        };

        merge_into_run_config(&policy, &mut cfg);
        assert_eq!(cfg.protect_patterns, vec!["Cargo.lock", "gates/**"]);
        assert_eq!(cfg.forbid_command_patterns, vec!["curl * | sh", "git push --force"]);
        assert_eq!(cfg.max_changed_files, Some(10));
        assert_eq!(cfg.max_changed_lines, Some(500));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_verify_cmd_flags_forbidden_command() {
        let patterns = vec!["rm -rf /".into(), "git push --force".into()];
        let clean = check_verify_cmd_against_forbidden(Some("cargo test"), &patterns);
        assert!(clean.is_empty());

        let bad = check_verify_cmd_against_forbidden(Some("git push --force origin main"), &patterns);
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].kind, "forbidden_command");
        assert!(bad[0].detail.contains("git push --force"));
    }

    #[test]
    fn find_forbidden_commands_in_diff_detects_added_lines_only() {
        let patterns = vec!["rm -rf /".into()];
        let diff = "--- a/run.sh\n+++ b/run.sh\n@@ -1 +1,2 @@\n-rm -rf /\n+echo ok\n+rm -rf /tmp/foo\n";
        let findings = find_forbidden_commands_in_diff(diff, &[("new.sh", "echo safe\n")], &patterns);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].kind, "forbidden_command");
        assert!(findings[0].detail.contains("rm -rf /"));
    }
}

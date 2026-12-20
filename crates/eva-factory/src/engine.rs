//! Engine abstraction (`FactoryHost`), `wb` capability probing, command building, and baseline checks.

use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::recipe::{FactoryLevel, FactoryRecipe};
use crate::FactoryError;
use eva_worklevel::WorkLevel;

/// Captured result of running an external command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    /// Combined stdout + stderr tail (last `max_lines` lines) for failure reports.
    pub fn tail(&self, max_lines: usize) -> String {
        let mut combined = String::new();
        if !self.stdout.trim().is_empty() {
            combined.push_str(self.stdout.trim_end());
        }
        if !self.stderr.trim().is_empty() {
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(self.stderr.trim_end());
        }
        let lines: Vec<&str> = combined.lines().collect();
        let start = lines.len().saturating_sub(max_lines);
        lines[start..].join("\n")
    }
}

/// Host seam for all external process / git interactions so unit tests use fakes.
pub trait FactoryHost {
    /// Run `wb run --help` and return its combined output text.
    fn probe_wb_run_help(&self, wb_bin: &Path) -> Result<String, FactoryError>;

    /// Run one shell check command inside `folder`.
    fn run_shell_check(&self, folder: &Path, command: &str) -> Result<CommandOutput, FactoryError>;

    /// Spawn `wb` with `args` and wait for completion.
    fn run_wb(&self, wb_bin: &Path, args: &[String]) -> Result<CommandOutput, FactoryError>;

    /// Detect the folder's main branch name (e.g. `main` or `master`), if it is a git repository.
    fn detect_main_branch(&self, folder: &Path) -> Option<String>;
}

/// Real OS-backed implementation of [`FactoryHost`].
#[derive(Debug, Default, Clone, Copy)]
pub struct RealFactoryHost;

fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = Command::new(program);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    Command::new(program)
}

impl FactoryHost for RealFactoryHost {
    fn probe_wb_run_help(&self, wb_bin: &Path) -> Result<String, FactoryError> {
        let output = hidden_command(wb_bin)
            .args(["run", "--help"])
            .output()
            .map_err(|err| {
                FactoryError::new(format!(
                    "Could not run '{}' to check wb capabilities: {err}.",
                    wb_bin.display()
                ))
            })?;
        let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.stderr.is_empty() {
            text.push('\n');
            text.push_str(&String::from_utf8_lossy(&output.stderr));
        }
        if !output.status.success() && text.trim().is_empty() {
            return Err(FactoryError::new(format!(
                "Could not read help output from '{} run --help'.",
                wb_bin.display()
            )));
        }
        Ok(text)
    }

    fn run_shell_check(&self, folder: &Path, command: &str) -> Result<CommandOutput, FactoryError> {
        #[cfg(windows)]
        let mut cmd = {
            use std::os::windows::process::CommandExt;
            let mut c = hidden_command("cmd");
            c.arg("/D").arg("/S").arg("/C").raw_arg(format!("\"{command}\""));
            c
        };
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = hidden_command("sh");
            c.args(["-c", command]);
            c
        };
        let output = cmd.current_dir(folder).output().map_err(|err| {
            FactoryError::new(format!("Could not run check command '{command}': {err}."))
        })?;
        Ok(CommandOutput {
            success: output.status.success(),
            exit_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    fn run_wb(&self, wb_bin: &Path, args: &[String]) -> Result<CommandOutput, FactoryError> {
        let output = hidden_command(wb_bin).args(args).output().map_err(|err| {
            FactoryError::new(format!(
                "Could not start wb at '{}': {err}.",
                wb_bin.display()
            ))
        })?;
        Ok(CommandOutput {
            success: output.status.success(),
            exit_code: output.status.code(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    fn detect_main_branch(&self, folder: &Path) -> Option<String> {
        // 1. Check origin/HEAD symbolic-ref if present.
        if let Ok(out) = hidden_command("git")
            .args(["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
            .current_dir(folder)
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if let Some(branch) = s.strip_prefix("origin/") {
                    if !branch.is_empty() {
                        return Some(branch.to_string());
                    }
                }
            }
        }
        // 2. Check local refs for main or master.
        for candidate in ["main", "master"] {
            if let Ok(out) = hidden_command("git")
                .args([
                    "show-ref",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{candidate}"),
                ])
                .current_dir(folder)
                .output()
            {
                if out.status.success() {
                    return Some(candidate.to_string());
                }
            }
        }
        // 3. Fallback to current HEAD branch name if it is a git repo.
        if let Ok(out) = hidden_command("git")
            .args(["symbolic-ref", "--short", "HEAD"])
            .current_dir(folder)
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
        None
    }
}

/// Capabilities advertised by `wb run --help`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct WbCapabilities {
    pub merge_into: bool,
    pub protect: bool,
    pub critic: bool,
    pub reviewers: bool,
    pub negative_test: bool,
    /// `wb run --safety safe|balanced|turbo` (the computer's safety level reaches the workers).
    #[serde(default)]
    pub safety: bool,
    /// `wb run --proof-verify` (proof-checking stage binding command outputs, diff scope, artifacts, and verifier).
    #[serde(default)]
    pub proof_verify: bool,
}

impl WbCapabilities {
    /// True when the engine supports both `--merge-into` and `--protect`.
    pub fn supports_autonomous_and_merge(&self) -> bool {
        self.merge_into && self.protect
    }

    /// Return a single-sentence error describing which engine capability is missing.
    pub fn require_autonomous_or_merge(&self, reason: &str) -> Result<(), FactoryError> {
        match (self.merge_into, self.protect) {
            (true, true) => Ok(()),
            (false, false) => Err(FactoryError::new(format!(
                "{reason} requires a wb engine that supports both --merge-into and --protect, which this wb does not have yet."
            ))),
            (false, true) => Err(FactoryError::new(format!(
                "{reason} requires a wb engine that supports --merge-into, which this wb does not have yet."
            ))),
            (true, false) => Err(FactoryError::new(format!(
                "{reason} requires a wb engine that supports --protect, which this wb does not have yet."
            ))),
        }
    }
}

/// Parse `wb run --help` text for optional engine flags.
pub fn parse_wb_capabilities(help_text: &str) -> WbCapabilities {
    WbCapabilities {
        merge_into: has_flag(help_text, "--merge-into"),
        protect: has_flag(help_text, "--protect"),
        critic: has_flag(help_text, "--critic"),
        reviewers: has_flag(help_text, "--reviewers"),
        negative_test: has_flag(help_text, "--negative-test"),
        safety: has_flag(help_text, "--safety"),
        proof_verify: has_flag(help_text, "--proof-verify"),
    }
}

fn has_flag(help_text: &str, flag: &str) -> bool {
    help_text.split(|c: char| {
        c.is_whitespace() || matches!(c, ',' | ';' | ')' | '(' | '[' | ']' | '<' | '>' | '=')
    })
    .any(|tok| tok == flag)
}

/// Resolved `wb run` invocation and any capability notices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WbRunPlan {
    pub program: String,
    pub args: Vec<String>,
    pub notices: Vec<String>,
}

impl WbRunPlan {
    /// Human-readable command line with shell quoting where needed.
    pub fn command_line(&self) -> String {
        let mut parts = Vec::with_capacity(self.args.len() + 1);
        parts.push(shell_quote(&self.program));
        for arg in &self.args {
            parts.push(shell_quote(arg));
        }
        parts.join(" ")
    }
}

fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '/' | '.' | ':' | '=' | '@'))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Build the `wb run` command for a factory recipe and task on a computer at `work_level`.
///
/// Enforces:
/// - Runs at the factory's level capped by the safety level (never above it), with a notice when
///   capped, and passes `--safety <safety level>` so the workers get that level's permissions.
/// - Refuses at the Safe level when `wb` has no `--safety` (it could not keep to Safe).
/// - Never emits plain `--merge`.
/// - Refuses Autonomous or merge delivery when `wb` lacks `--merge-into` or `--protect`.
/// - Refuses merge to main branch unless `merge_to_main = true`.
/// - Passes `--critic`, `--reviewers`, `--negative-test` only if `wb` supports them, otherwise
///   adds a single-sentence notice per unsupported stage.
pub fn build_wb_run_plan(
    wb_bin: &Path,
    recipe: &FactoryRecipe,
    task: &str,
    caps: &WbCapabilities,
    main_branch: Option<&str>,
    work_level: WorkLevel,
) -> Result<WbRunPlan, FactoryError> {
    recipe.validate()?;
    if task.trim().is_empty() {
        return Err(FactoryError::new("A task description is required to start a run."));
    }
    recipe.check_main_branch_guard(main_branch)?;
    let level = recipe.level.capped(work_level);
    if !caps.safety && work_level == WorkLevel::Safe {
        return Err(FactoryError::new(
            "This computer is at the Safe level, but the installed wb cannot keep its workers to that level (it has no --safety option). Update wb, then run again.",
        ));
    }

    if level == FactoryLevel::Autonomous {
        caps.require_autonomous_or_merge("Running an Autonomous factory")?;
    }
    if recipe.deliver.merge_target().is_some() {
        caps.require_autonomous_or_merge("Using a merge target")?;
    }

    let mut args = vec![
        "run".to_string(),
        task.to_string(),
        "--repo".to_string(),
        recipe.folder.clone(),
        "--workflow".to_string(),
        "sdlc".to_string(),
        "--profile".to_string(),
        recipe.worker.clone(),
        "--mode".to_string(),
        level.wb_mode().to_string(),
        "--max-loops".to_string(),
        level.effective_repair_passes(recipe.repair_passes).to_string(),
        "--verify-cmd".to_string(),
        recipe.combined_verify_cmd(),
    ];

    if let Some(rules) = recipe.rules_file.as_deref().filter(|s| !s.trim().is_empty()) {
        args.push("--arch".to_string());
        args.push(rules.to_string());
    }

    if let Some(minutes) = recipe.limits.minutes_per_run {
        let secs = u64::from(minutes) * 60;
        args.push("--timeout".to_string());
        args.push(secs.to_string());
    }

    if let Some(target) = recipe.deliver.merge_target() {
        if level == FactoryLevel::Autonomous || caps.supports_autonomous_and_merge() {
            args.push("--merge-into".to_string());
            args.push(target.to_string());
        }
    }

    if caps.protect {
        for path in &recipe.protected_paths {
            args.push("--protect".to_string());
            args.push(path.clone());
        }
    }

    let mut notices = Vec::new();
    if let Some(note) = recipe.level.capped_note(work_level) {
        notices.push(note);
    }
    if caps.safety {
        args.push("--safety".to_string());
        args.push(work_level.as_str().to_string());
    } else {
        notices.push(format!(
            "The installed wb has no --safety option, so this run uses its usual worker permissions instead of the {} level's; update wb.",
            work_level.title()
        ));
    }
    let stage_flags = [
        (recipe.stages.critic, caps.critic, "--critic", "critic"),
        (
            recipe.stages.reviewers,
            caps.reviewers,
            "--reviewers",
            "reviewers",
        ),
        (
            recipe.stages.negative_test,
            caps.negative_test,
            "--negative-test",
            "negative-test",
        ),
    ];
    for (enabled, supported, flag, label) in stage_flags {
        if enabled {
            if supported {
                args.push(flag.to_string());
            } else {
                notices.push(format!(
                    "This wb does not have the {label} stage yet; starting without {flag}."
                ));
            }
        }
    }

    if recipe.proof.is_active() {
        if caps.proof_verify {
            args.push("--proof-verify".to_string());
            if recipe.proof.require_artifacts {
                args.push("--proof-require-artifacts".to_string());
            }
            for url in &recipe.proof.browser_urls {
                args.push("--proof-url".to_string());
                args.push(url.clone());
            }
            if recipe.proof.fresh_verifier {
                args.push("--proof-fresh-verifier".to_string());
            }
            for path in &recipe.proof.protected_paths {
                args.push("--proof-protected".to_string());
                args.push(path.clone());
            }
        } else {
            notices.push(
                "This wb does not have the proof-verify stage yet; starting without --proof-verify."
                    .to_string(),
            );
        }
    }

    Ok(WbRunPlan {
        program: wb_bin.display().to_string(),
        args,
        notices,
    })
}

/// Run all check commands once in `folder` to prove the untouched baseline.
pub fn run_baseline_checks(
    host: &dyn FactoryHost,
    folder: &Path,
    checks: &[String],
) -> Result<(), (String, String)> {
    for cmd in checks {
        let out = host
            .run_shell_check(folder, cmd)
            .map_err(|e| (cmd.clone(), e.0))?;
        if !out.success {
            return Err((cmd.clone(), out.tail(25)));
        }
    }
    Ok(())
}

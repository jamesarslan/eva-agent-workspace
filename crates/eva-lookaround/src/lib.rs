//! Read-only repository survey for Eva.
//!
//! Inspects a folder's languages, build tools, CI `run` lines, coding-agent rules,
//! size, sanitized git state, risks, and proposed verification commands without
//! ever running folder scripts, following symlinks, mutating files, or exposing
//! secret contents.

#![forbid(unsafe_code)]

#[allow(dead_code)]
#[path = "../../wb/src/security.rs"]
mod wb_security;

pub mod agents;
pub mod git;
pub mod risks;
pub mod tools;
pub mod types;
pub mod walk;

use std::path::Path;

pub use agents::{inspect_agent_files, AgentFileEntry, AgentFilesGroup, AgentFilesReport};
pub use git::{extract_remote_host, GitRunner, RealGitRunner};
pub use types::{
    AgentRuleFile, BuildTool, Certainty, CheckCommand, CiFile, FileSizeEntry, GitSummary,
    LanguageStat, LimitNotice, LookError, LookOptions, LookReport, ProposedCheck, Risk, RiskKind,
    SizeSummary, DEFAULT_LARGE_FILE_BYTES, DEFAULT_MAX_DURATION, DEFAULT_MAX_FILES,
    DEFAULT_MAX_READ_BYTES, SCHEMA_VERSION,
};

/// Inspect `folder` with default limits and the real read-only `git` runner.
pub fn look(folder: &Path) -> Result<LookReport, LookError> {
    look_with_options(folder, &LookOptions::default(), &RealGitRunner)
}

/// Inspect `folder` with custom limits and an injectable [`GitRunner`].
pub fn look_with_options(
    folder: &Path,
    options: &LookOptions,
    git_runner: &dyn GitRunner,
) -> Result<LookReport, LookError> {
    let walk_res = walk::walk_folder(folder, options)?;
    let build_tools = tools::detect_build_tools(
        &walk_res.all_files,
        &walk_res.special_dirs,
        &walk_res.file_heads,
    );
    let ci_files = tools::extract_ci_files(&walk_res.all_files, &walk_res.file_heads);
    let proposed_check = tools::propose_check(&walk_res.all_files, &ci_files, &build_tools);
    let git_summary = git::inspect_git(folder, git_runner);
    let risk_list = risks::build_risks(
        &walk_res.secret_files,
        &walk_res.secret_pattern_hits,
        &walk_res.large_files,
        walk_res.has_gitmodules,
        walk_res.has_tests,
        &build_tools,
    );

    Ok(LookReport {
        schema_version: SCHEMA_VERSION,
        folder: folder.display().to_string(),
        languages: walk_res.languages,
        build_tools,
        ci_files,
        agent_rules: walk_res.agent_rules,
        size: walk_res.size,
        git: git_summary,
        risks: risk_list,
        limits: walk_res.limits,
        proposed_check,
    })
}

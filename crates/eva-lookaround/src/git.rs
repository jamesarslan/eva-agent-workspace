//! Read-only git repository inspection with credential-stripping remote parsing.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::types::GitSummary;

/// Abstraction over running read-only `git` commands so tests can inject fakes.
pub trait GitRunner {
    /// Run `git` with fixed read-only arguments in `repo`. Returns stdout on exit 0.
    fn run(&self, repo: &Path, args: &[&str]) -> Option<String>;
}

/// Real `git` runner that disables hooks, fsmonitor, optional locks, and prompts.
#[derive(Clone, Copy, Debug, Default)]
pub struct RealGitRunner;

impl GitRunner for RealGitRunner {
    fn run(&self, repo: &Path, args: &[&str]) -> Option<String> {
        let mut cmd = Command::new("git");
        cmd.env("GIT_TERMINAL_PROMPT", "0")
            .args([
                "--no-optional-locks",
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.pager=cat",
                "-C",
            ])
            .arg(repo)
            .args(args);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let output = cmd.output().ok()?;

        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    }
}

/// Inspect git state for `root` using only read-only queries.
pub fn inspect_git(root: &Path, runner: &dyn GitRunner) -> GitSummary {
    let has_dot_git = fs::symlink_metadata(root.join(".git")).is_ok();
    let inside = runner
        .run(root, &["rev-parse", "--is-inside-work-tree"])
        .map(|s| s.trim() == "true")
        .unwrap_or(false);

    if !inside {
        return GitSummary {
            is_repo: false,
            branch: None,
            clean: None,
            commits: None,
            has_remote: false,
            remote_hosts: Vec::new(),
            evidence: Vec::new(),
        };
    }

    let branch = runner
        .run(root, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            runner
                .run(root, &["symbolic-ref", "--short", "HEAD"])
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });

    let clean = runner
        .run(root, &["status", "--porcelain"])
        .map(|s| s.trim().is_empty());

    let commits = runner
        .run(root, &["rev-list", "--count", "HEAD"])
        .and_then(|s| s.trim().parse::<u64>().ok())
        .or(Some(0));

    let mut has_remote = false;
    let mut hosts = BTreeSet::new();
    if let Some(remotes) = runner.run(root, &["remote", "-v"]) {
        for line in remotes.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            // Format: "<name>\t<url> (<fetch|push>)"
            let mut parts = trimmed.split_whitespace();
            let _name = parts.next();
            if let Some(url) = parts.next() {
                has_remote = true;
                if let Some(host) = extract_remote_host(url) {
                    hosts.insert(host);
                }
            }
        }
    }

    let evidence = if has_dot_git {
        vec![".git".to_string()]
    } else {
        Vec::new()
    };

    GitSummary {
        is_repo: true,
        branch,
        clean,
        commits,
        has_remote,
        remote_hosts: hosts.into_iter().collect(),
        evidence,
    }
}

/// Extract only the host name from a git remote URL, stripping any credentials, port, or path.
pub fn extract_remote_host(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }

    // Scheme-based URL: https://user:pass@host:port/path, ssh://git@host/path, git://host/path
    if let Some(scheme_pos) = trimmed.find("://") {
        let scheme = &trimmed[..scheme_pos];
        if scheme.eq_ignore_ascii_case("file") {
            return None;
        }
        let after_scheme = &trimmed[scheme_pos + 3..];
        let authority = after_scheme.split('/').next().unwrap_or("");
        let host_port = authority.rsplit('@').next().unwrap_or("");
        return clean_host(host_port);
    }

    // SCP-like syntax: [user@]host:path (must not start with '/' or '.' and must have ':')
    if !trimmed.starts_with('/') && !trimmed.starts_with('.') {
        if let Some(colon) = trimmed.find(':') {
            // Avoid treating Windows drive letters like C:\repo as hosts.
            if colon > 1 {
                let before_colon = &trimmed[..colon];
                let host_part = before_colon.rsplit('@').next().unwrap_or("");
                return clean_host(host_part);
            }
        }
    }

    None
}

fn clean_host(host_port: &str) -> Option<String> {
    let trimmed = host_port.trim();
    if trimmed.is_empty() {
        return None;
    }
    // IPv6 literal: [::1]:22
    if let Some(rest) = trimmed.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        if host.is_empty() {
            return None;
        }
        return Some(host.to_ascii_lowercase());
    }
    let host = trimmed.split(':').next().unwrap_or("").trim();
    if host.is_empty() {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

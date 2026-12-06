//! Read-only inspector for coding-agent instruction and configuration files.
//!
//! Scans a repository folder without executing anything or following symlinks,
//! and groups discovered instruction/configuration files by coding agent.

use std::fs;
use std::path::Path;

use serde::Serialize;

const MAX_DIR_DEPTH: usize = 4;
const MAX_DIR_FILES: usize = 100;

/// One instruction or configuration file read by a coding agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentFileEntry {
    pub path: String,
    pub size_bytes: u64,
    pub purpose: String,
}

/// Files read by a single coding agent in the inspected folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentFilesGroup {
    pub agent: String,
    pub files: Vec<AgentFileEntry>,
}

/// Per-agent summary of instruction and configuration files in a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentFilesReport {
    pub folder: String,
    pub agents: Vec<AgentFilesGroup>,
    pub agents_with_instructions: Vec<String>,
}

/// Inspect `root` read-only and report which instruction and configuration files
/// each coding agent will automatically read.
///
/// Explicitly checks known coding-agent paths even when listed in `.gitignore`
/// or `.git/info/exclude`, never follows symlinks, and never executes anything.
pub fn inspect_agent_files(root: &Path) -> AgentFilesReport {
    let mut groups = vec![
        inspect_claude(root),
        inspect_codex(root),
        inspect_omp(root),
        inspect_antigravity(root),
        inspect_cursor(root),
        inspect_copilot(root),
        inspect_workbench(root),
        inspect_eva(root),
    ];

    for group in &mut groups {
        group.files.sort_by(|a, b| a.path.cmp(&b.path));
    }

    let agents_with_instructions = groups
        .iter()
        .filter(|g| !g.files.is_empty())
        .map(|g| g.agent.clone())
        .collect();

    AgentFilesReport {
        folder: root.display().to_string(),
        agents: groups,
        agents_with_instructions,
    }
}

fn inspect_claude(root: &Path) -> AgentFilesGroup {
    let mut files = Vec::new();
    push_if_file(
        root,
        "CLAUDE.md",
        "Repository instructions read by Claude Code",
        &mut files,
    );
    push_if_file(
        root,
        ".claude/CLAUDE.md",
        "Claude Code project instructions",
        &mut files,
    );
    push_if_file(
        root,
        ".claude/settings.json",
        "Claude Code project settings",
        &mut files,
    );
    AgentFilesGroup {
        agent: "Claude Code".to_string(),
        files,
    }
}

fn inspect_codex(root: &Path) -> AgentFilesGroup {
    let mut files = Vec::new();
    push_if_file(
        root,
        "AGENTS.md",
        "Repository instructions read by Codex",
        &mut files,
    );
    AgentFilesGroup {
        agent: "Codex".to_string(),
        files,
    }
}

fn inspect_omp(root: &Path) -> AgentFilesGroup {
    let mut files = Vec::new();
    push_if_file(
        root,
        "AGENTS.md",
        "Repository instructions read by OMP",
        &mut files,
    );
    collect_dir_files(
        root,
        ".omp",
        "OMP configuration or skill file",
        &[],
        &[],
        &mut files,
    );
    collect_dir_files(
        root,
        ".pi",
        "Pi configuration or skill file",
        &[],
        &[],
        &mut files,
    );
    AgentFilesGroup {
        agent: "OMP / Pi".to_string(),
        files,
    }
}

fn inspect_antigravity(root: &Path) -> AgentFilesGroup {
    let mut files = Vec::new();
    push_if_file(
        root,
        "GEMINI.md",
        "Repository instructions read by Antigravity / Gemini CLI",
        &mut files,
    );
    collect_dir_files(
        root,
        ".gemini",
        "Antigravity / Gemini CLI configuration file",
        &[],
        &[],
        &mut files,
    );
    AgentFilesGroup {
        agent: "Antigravity / Gemini CLI".to_string(),
        files,
    }
}

fn inspect_cursor(root: &Path) -> AgentFilesGroup {
    let mut files = Vec::new();
    push_if_file(
        root,
        ".cursorrules",
        "Cursor repository rules",
        &mut files,
    );
    collect_dir_files(
        root,
        ".cursor/rules",
        "Cursor rule file",
        &[],
        &[],
        &mut files,
    );
    AgentFilesGroup {
        agent: "Cursor".to_string(),
        files,
    }
}

fn inspect_copilot(root: &Path) -> AgentFilesGroup {
    let mut files = Vec::new();
    push_if_file(
        root,
        ".github/copilot-instructions.md",
        "GitHub Copilot repository instructions",
        &mut files,
    );
    AgentFilesGroup {
        agent: "GitHub Copilot".to_string(),
        files,
    }
}

fn inspect_workbench(root: &Path) -> AgentFilesGroup {
    let mut files = Vec::new();
    push_if_file(
        root,
        "AGENTS.md",
        "Repository instructions read by Workbench CLI",
        &mut files,
    );
    push_if_file(
        root,
        ".workbench-cli/policy.toml",
        "Workbench CLI policy configuration",
        &mut files,
    );
    collect_dir_files(
        root,
        ".workbench-cli",
        "Workbench CLI configuration file",
        &[".workbench-cli/policy.toml"],
        &["worktrees"],
        &mut files,
    );
    AgentFilesGroup {
        agent: "Workbench CLI".to_string(),
        files,
    }
}

fn inspect_eva(root: &Path) -> AgentFilesGroup {
    let mut files = Vec::new();
    push_if_file(
        root,
        "AGENTS.md",
        "Repository instructions read by Eva",
        &mut files,
    );
    AgentFilesGroup {
        agent: "Eva".to_string(),
        files,
    }
}

fn push_if_file(root: &Path, rel: &str, purpose: &str, out: &mut Vec<AgentFileEntry>) {
    let full = root.join(rel);
    let Ok(meta) = fs::symlink_metadata(&full) else {
        return;
    };
    if !meta.file_type().is_file() {
        return;
    }
    out.push(AgentFileEntry {
        path: rel.to_string(),
        size_bytes: meta.len(),
        purpose: purpose.to_string(),
    });
}

fn collect_dir_files(
    root: &Path,
    rel_dir: &str,
    purpose: &str,
    skip_rel_files: &[&str],
    skip_dir_names: &[&str],
    out: &mut Vec<AgentFileEntry>,
) {
    let dir_path = root.join(rel_dir);
    let Ok(meta) = fs::symlink_metadata(&dir_path) else {
        return;
    };
    if !meta.file_type().is_dir() {
        return;
    }
    let mut count = 0usize;
    walk_agent_dir(
        &dir_path,
        rel_dir,
        purpose,
        skip_rel_files,
        skip_dir_names,
        0,
        &mut count,
        out,
    );
}

#[allow(clippy::too_many_arguments)]
fn walk_agent_dir(
    abs_dir: &Path,
    rel_prefix: &str,
    purpose: &str,
    skip_rel_files: &[&str],
    skip_dir_names: &[&str],
    depth: usize,
    count: &mut usize,
    out: &mut Vec<AgentFileEntry>,
) {
    if depth > MAX_DIR_DEPTH || *count >= MAX_DIR_FILES {
        return;
    }
    let Ok(read_dir) = fs::read_dir(abs_dir) else {
        return;
    };
    let mut entries: Vec<_> = read_dir.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        if *count >= MAX_DIR_FILES {
            break;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{rel_prefix}/{name}");
        if ft.is_dir() {
            if skip_dir_names.iter().any(|s| *s == name) {
                continue;
            }
            walk_agent_dir(
                &entry.path(),
                &rel,
                purpose,
                skip_rel_files,
                skip_dir_names,
                depth + 1,
                count,
                out,
            );
        } else if ft.is_file() {
            if skip_rel_files.iter().any(|s| *s == rel) {
                continue;
            }
            *count += 1;
            out.push(AgentFileEntry {
                path: rel,
                size_bytes: meta.len(),
                purpose: purpose.to_string(),
            });
        }
    }
}

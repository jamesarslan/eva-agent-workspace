//! Read-only folder survey subcommand (`eva look [FOLDER]`).

use std::env;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Args;
use eva_lookaround::{inspect_agent_files, look, AgentFilesReport, Certainty, LookReport};

use crate::{emit_error, format_bytes, out_line, plural, print_json, Style};

#[derive(Args)]
pub(crate) struct LookArgs {
    /// Code folder to inspect read-only (defaults to the current folder).
    pub(crate) folder: Option<PathBuf>,

    /// Show which instruction and config files each coding agent reads in this folder.
    #[arg(long)]
    pub(crate) agents: bool,
}

pub(crate) fn run_look(args: LookArgs, json: bool, style: &Style) -> io::Result<ExitCode> {
    let target = match args.folder {
        Some(path) => path,
        None => match env::current_dir() {
            Ok(dir) => dir,
            Err(_) => {
                return emit_error("Current folder could not be read.", json, 1);
            }
        },
    };

    if args.agents {
        if !target.exists() {
            return emit_error(
                &format!("Folder '{}' does not exist.", target.display()),
                json,
                1,
            );
        }
        if !target.is_dir() {
            return emit_error(
                &format!("'{}' is not a folder.", target.display()),
                json,
                1,
            );
        }
        let report = inspect_agent_files(&target);
        if json {
            return print_json(&report);
        }
        let text = format_agents_plain(&report, style);
        out_line(&text)?;
        return Ok(ExitCode::SUCCESS);
    }

    let report = match look(&target) {
        Ok(r) => r,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&report);
    }

    let text = format_plain(&report, style);
    out_line(&text)?;
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn format_plain(report: &LookReport, style: &Style) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("Folder: {}", report.folder));

    // Languages
    if report.languages.is_empty() {
        lines.push("Languages: none detected".to_string());
    } else {
        let parts: Vec<String> = report
            .languages
            .iter()
            .take(5)
            .map(|l| {
                format!(
                    "{} ({}, {} lines)",
                    l.name,
                    plural(l.files, "file", "files"),
                    l.lines
                )
            })
            .collect();
        lines.push(format!("Languages: {}", parts.join(", ")));
    }

    // Build tools
    if report.build_tools.is_empty() {
        lines.push("Build tools: none detected".to_string());
    } else {
        lines.push("Build tools:".to_string());
        for tool in &report.build_tools {
            let mut cmds = Vec::new();
            if let Some(c) = &tool.test {
                cmds.push(format!(
                    "test `{}` ({})",
                    c.command,
                    certainty_word(c.certainty)
                ));
            }
            if let Some(c) = &tool.lint {
                cmds.push(format!(
                    "lint `{}` ({})",
                    c.command,
                    certainty_word(c.certainty)
                ));
            }
            if let Some(c) = &tool.build {
                cmds.push(format!(
                    "build `{}` ({})",
                    c.command,
                    certainty_word(c.certainty)
                ));
            }
            let summary = if cmds.is_empty() {
                "no check commands".to_string()
            } else {
                cmds.join("; ")
            };
            let ev = if tool.evidence.is_empty() {
                String::new()
            } else {
                format!(" [from {}]", tool.evidence.join(", "))
            };
            lines.push(format!("  - {}: {}{}", tool.name, summary, ev));
        }
    }

    // CI files
    if !report.ci_files.is_empty() {
        lines.push("CI:".to_string());
        for ci in &report.ci_files {
            if ci.commands.is_empty() {
                lines.push(format!("  - {} (no run lines)", ci.path));
            } else {
                let preview: Vec<&str> = ci.commands.iter().take(4).map(String::as_str).collect();
                let more = if ci.commands.len() > 4 {
                    format!(" (+{} more)", ci.commands.len() - 4)
                } else {
                    String::new()
                };
                lines.push(format!("  - {}: {}{}", ci.path, preview.join(" ; "), more));
            }
        }
    }

    // Agent rules
    if !report.agent_rules.is_empty() {
        let parts: Vec<String> = report
            .agent_rules
            .iter()
            .map(|r| format!("{} ({}, {} lines)", r.path, format_bytes(r.bytes), r.lines))
            .collect();
        lines.push(format!("Agent rules: {}", parts.join(", ")));
    }

    // Size
    let mut size_line = format!(
        "Size: {}, {} lines ({})",
        plural(report.size.files, "file", "files"),
        report.size.lines,
        format_bytes(report.size.bytes)
    );
    if let Some(biggest) = report.size.largest_files.first() {
        size_line.push_str(&format!(
            "; largest: {} ({})",
            biggest.path,
            format_bytes(biggest.bytes)
        ));
    }
    lines.push(size_line);

    // Git
    if !report.git.is_repo {
        lines.push("Git: not a git repository".to_string());
    } else {
        let branch = report.git.branch.as_deref().unwrap_or("unknown");
        let state = match report.git.clean {
            Some(true) => "clean",
            Some(false) => "dirty",
            None => "unknown status",
        };
        let commits = report
            .git
            .commits
            .map(|c| format!("{c} commits"))
            .unwrap_or_else(|| "unknown commits".to_string());
        let remote = if !report.git.has_remote {
            "no remote".to_string()
        } else if report.git.remote_hosts.is_empty() {
            "remote present".to_string()
        } else {
            format!("remote: {}", report.git.remote_hosts.join(", "))
        };
        lines.push(format!("Git: {branch} ({state}, {commits}, {remote})"));
    }

    // Risks
    if report.risks.is_empty() {
        lines.push("Risks: none noted".to_string());
    } else {
        lines.push("Risks:".to_string());
        for risk in &report.risks {
            lines.push(format!("  - {}", style.yellow(&risk.summary)));
        }
    }

    // Limits
    if report.limits.hit {
        let reason = report
            .limits
            .reason
            .as_deref()
            .unwrap_or("Inspection limit reached");
        lines.push(format!(
            "Limits: {} (not looked at: {})",
            reason,
            report.limits.not_looked_at.join(", ")
        ));
    }

    // Proposed check (always last)
    lines.push(String::new());
    lines.push(style.green("Proposed check:"));
    if report.proposed_check.commands.is_empty() {
        lines.push(format!("  {}", report.proposed_check.reason));
    } else {
        for cmd in &report.proposed_check.commands {
            lines.push(format!("  {cmd}"));
        }
        lines.push(format!("  Why: {}", report.proposed_check.reason));
    }

    lines.join("\n")
}

pub(crate) fn format_agents_plain(report: &AgentFilesReport, style: &Style) -> String {
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("Folder: {}", report.folder));
    if report.agents_with_instructions.is_empty() {
        lines.push("Coding-agent files: none found".to_string());
        return lines.join("\n");
    }
    lines.push(format!(
        "Agents with instructions: {}",
        report.agents_with_instructions.join(", ")
    ));
    for group in &report.agents {
        if group.files.is_empty() {
            continue;
        }
        lines.push(String::new());
        lines.push(style.green(&format!("{}:", group.agent)));
        for entry in &group.files {
            lines.push(format!(
                "  {} ({}) - {}",
                entry.path,
                format_bytes(entry.size_bytes),
                entry.purpose
            ));
        }
    }
    lines.join("\n")
}

fn certainty_word(c: Certainty) -> &'static str {
    match c {
        Certainty::Stated => "stated",
        Certainty::Usual => "usual",
    }
}

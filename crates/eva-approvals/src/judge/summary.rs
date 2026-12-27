//! One plain-English line saying what a command does, when the judge knows it.

use super::{
    analyze, command_only_reads_settings, is_interpreter, named_files, parse_shell, reason, resolve, Cmd, Ctx, Inv,
    Place, ReadArgs, RedirectKind,
};
use std::path::Path;

/// A short plain-English description of `command` when the judge can tell what it does, or `None`
/// when the command is unclear or does too many different things to sum up honestly.
pub fn plain_summary(command: &str, project_dir: &Path) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut ids = 0;
    let cmds = parse_shell(trimmed, 0, &mut ids).ok()?;
    let assessment = analyze(trimmed, project_dir, true, true, true);
    let ctx = Ctx::new(project_dir);

    // Only summarise a single clear finding; with two or more findings a one-liner would hide one.
    match assessment.findings.as_slice() {
        [only] => return summary_for_finding(only.reason).map(str::to_string),
        [] => {}
        _ => return None,
    }

    // With no findings, summarise a single read-only command or small read-only snippet.
    if cmds.len() == 1 {
        let cmd = &cmds[0];
        if !cmd.redirects.iter().any(|r| r.kind == RedirectKind::Write) {
            if let Some(inv) = resolve(&cmd.words).inv {
                if let Some(line) = read_summary(&inv, cmd, &ctx) {
                    return Some(line);
                }
            }
        }
    }

    None
}

fn summary_for_finding(r: &str) -> Option<&'static str> {
    Some(match r {
        reason::WIPE => "Wipes a disk, a home folder, or the system",
        reason::EVA_SETTINGS | reason::EVA_BY_CODE => "Touches Eva's own settings or data",
        reason::FORCE_PUSH => "Force-pushes to a remote repository",
        reason::PUSH => "Pushes commits to a remote repository",
        reason::PUBLISH => "Publishes a package",
        reason::DEPLOY => "Deploys a live service",
        reason::SEND => "Sends a message",
        reason::DELETE_PROJECT => "Deletes this project folder",
        reason::DELETE_FOLDER_OUTSIDE => "Deletes a folder outside this folder",
        reason::DELETE_OUTSIDE => "Deletes files outside this folder",
        reason::DELETE_FOLDER => "Deletes a folder in this project",
        reason::SECRETS_CHANGE => "Changes a file that may hold keys or passwords",
        reason::SECRETS => "Reads a file that may hold keys or passwords",
        reason::AGENT_SETTINGS => "Changes this project's coding-tool settings",
        reason::AGENT_SETTINGS_HOME => "Changes coding-tool settings in your home folder",
        reason::WRITE_OUTSIDE | reason::CHANGE_OUTSIDE => "Writes outside this folder",
        reason::INSTALL | reason::NEW_PACKAGE => "Installs software or packages",
        reason::NETWORK_WRITE => "Sends data to a website or service",
        reason::REMOTE => "Connects to another computer",
        reason::RESET_HARD | reason::GIT_CLEAN | reason::GIT_DISCARD => "Discards uncommitted changes",
        _ => return None,
    })
}

fn read_summary(inv: &Inv, cmd: &Cmd, ctx: &Ctx) -> Option<String> {
    if !command_only_reads_settings(inv, cmd, true, ctx) {
        return None;
    }
    let p = inv.program.as_str();
    if is_interpreter(p) {
        let paths = quoted_paths_in_code(inv, cmd);
        return describe_reads(&paths, ctx, false);
    }
    if matches!(p, "ls" | "tree" | "find") {
        let files: Vec<&str> = named_files(p, &inv.args).into_iter().map(|w| w.text.as_str()).collect();
        let outside = files.iter().any(|t| matches!(ctx.place_text(t, false), Place::Outside));
        return Some(if outside {
            "Lists files outside this folder".into()
        } else {
            "Lists files in this folder".into()
        });
    }
    match super::read_tool_kind(p) {
        Some(ReadArgs::AllPaths | ReadArgs::PatternThenPaths) => {
            let files: Vec<String> = named_files(p, &inv.args)
                .into_iter()
                .filter(|w| !w.dynamic)
                .map(|w| w.text.clone())
                .collect();
            let searching = matches!(p, "grep" | "egrep" | "fgrep" | "rg" | "ag" | "ack");
            describe_reads(&files, ctx, searching)
        }
        _ => None,
    }
}

fn quoted_paths_in_code(inv: &Inv, cmd: &Cmd) -> Vec<String> {
    let mut out = Vec::new();
    for text in inv.args.iter().map(|w| w.text.as_str()).chain(cmd.stdin_text.iter().map(String::as_str)) {
        for piece in text.split(['"', '\'', '`']) {
            let trimmed = piece.trim();
            if !trimmed.is_empty()
                && !trimmed.contains(|c: char| c.is_whitespace() || matches!(c, '\n' | '\r' | '(' | ')' | '{' | '}' | '='))
                && (trimmed.starts_with(['/', '~']) || trimmed.contains('/'))
                && !trimmed.contains("://")
                && !out.iter().any(|seen| seen == trimmed)
            {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

fn describe_reads(paths: &[String], ctx: &Ctx, searching: bool) -> Option<String> {
    if paths.is_empty() {
        return None;
    }
    let outside = paths.iter().filter(|p| matches!(ctx.place_text(p, false), Place::Outside)).count();
    let verb = if searching { "Searches" } else { "Reads" };
    if outside == paths.len() {
        Some(match outside {
            1 => format!("{verb} one file outside this folder"),
            n => format!("{verb} {n} files outside this folder"),
        })
    } else if outside == 0 {
        Some(match paths.len() {
            1 => format!("{verb} one file in this folder"),
            n => format!("{verb} {n} files in this folder"),
        })
    } else {
        Some(format!("{verb} files inside and outside this folder"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_summary_describes_known_reads_and_writes() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path();
        std::fs::write(project.join("README.md"), "A local file").unwrap();
        assert_eq!(
            plain_summary(
                "python3 -c 'import json\npath = \"/home/user/.omp/agent/sessions/chat.jsonl\"\nwith open(path) as f:\n    print(f.read())'",
                project,
            )
            .as_deref(),
            Some("Reads one file outside this folder")
        );
        assert_eq!(plain_summary("cat /etc/hosts", project).as_deref(), Some("Reads one file outside this folder"));
        assert_eq!(plain_summary("cat README.md", project).as_deref(), Some("Reads one file in this folder"));
        assert_eq!(plain_summary("git push", project).as_deref(), Some("Pushes commits to a remote repository"));
        assert_eq!(
            plain_summary("echo x > ~/.omp/agent/config.yml", project).as_deref(),
            Some("Changes coding-tool settings in your home folder")
        );
        assert_eq!(
            plain_summary("echo x > .omp/config.yml", project).as_deref(),
            Some("Changes this project's coding-tool settings")
        );
        assert_eq!(plain_summary("cat ~/.omp/agent/auth.json", project).as_deref(), Some("Reads a file that may hold keys or passwords"));
        // Multiple findings: omit summary so neither finding is hidden.
        assert_eq!(plain_summary("cat ~/.omp/agent/auth.json && git push", project), None);
        assert_eq!(plain_summary("echo 'unclosed", project), None);
    }
}

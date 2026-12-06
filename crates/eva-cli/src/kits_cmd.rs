//! Starter-kit subcommands (`eva kits`, `suggest`, `show`, `plan`).

use std::collections::BTreeMap;
use std::env;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Subcommand;
use eva_kits::{PlanAction, PlanItemKind, PlanOptions};
use serde::Serialize;

use crate::{emit_error, out_line, plural, print_json, Style};

#[derive(Subcommand)]
pub(crate) enum KitsAction {
    /// List bundled starter kits.
    List,

    /// Suggest which starter kit fits a project folder and explain why.
    Suggest {
        /// Project folder to inspect (defaults to the current folder).
        folder: Option<PathBuf>,
    },

    /// Show the skills and services inside one starter kit.
    Show {
        /// Starter kit identifier (for example: general, web, python-data).
        kit: String,
    },

    /// Show what applying a starter kit would write and what it would leave alone.
    Plan {
        /// Starter kit identifier (for example: general, web, python-data).
        kit: String,

        /// Project folder to plan against (defaults to the current folder).
        folder: Option<PathBuf>,

        /// Agent tool to plan files for (OMP, Pi, "Claude Code", Codex, Hermes, opencode).
        #[arg(long, default_value = "OMP")]
        harness: String,
    },
}

#[derive(Serialize)]
struct KitsListOutput {
    kits: Vec<eva_kits::KitSummary>,
}

#[derive(Serialize)]
struct KitSuggestOutput {
    folder: String,
    suggested: String,
    label: String,
    summary: String,
    alternatives: Vec<String>,
    evidence: BTreeMap<String, Vec<String>>,
    scanned: usize,
    truncated: bool,
}

pub(crate) fn run_kits(
    action: Option<KitsAction>,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    match action {
        None | Some(KitsAction::List) => run_list(json),
        Some(KitsAction::Suggest { folder }) => run_suggest(folder.as_deref(), json, style),
        Some(KitsAction::Show { kit }) => run_show(&kit, json, style),
        Some(KitsAction::Plan {
            kit,
            folder,
            harness,
        }) => run_plan(&kit, folder.as_deref(), &harness, json, style),
    }
}

fn resolve_folder(folder: Option<&Path>) -> Result<PathBuf, String> {
    match folder {
        Some(p) => Ok(p.to_path_buf()),
        None => env::current_dir().map_err(|err| format!("Could not read current folder: {err}")),
    }
}

fn run_list(json: bool) -> io::Result<ExitCode> {
    let kits = eva_kits::list_kits();
    if json {
        return print_json(&KitsListOutput { kits });
    }
    if kits.is_empty() {
        out_line("No starter kits are bundled.")?;
        return Ok(ExitCode::SUCCESS);
    }
    let id_w = kits.iter().map(|k| k.id.len()).max().unwrap_or(0);
    for kit in &kits {
        out_line(&format!("{:<id_w$}  {}", kit.id, kit.summary))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn run_suggest(folder: Option<&Path>, json: bool, style: &Style) -> io::Result<ExitCode> {
    let dir = match resolve_folder(folder) {
        Ok(d) => d,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let result = match eva_kits::detect(&dir) {
        Ok(r) => r,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };
    let kits = eva_kits::list_kits();
    let matched = kits.iter().find(|k| k.id == result.suggested);
    let label = matched
        .map(|k| k.label.clone())
        .unwrap_or_else(|| result.suggested.clone());
    let summary = matched.map(|k| k.summary.clone()).unwrap_or_default();

    if json {
        return print_json(&KitSuggestOutput {
            folder: dir.to_string_lossy().into_owned(),
            suggested: result.suggested,
            label,
            summary,
            alternatives: result.alternatives,
            evidence: result.evidence,
            scanned: result.scanned,
            truncated: result.truncated,
        });
    }

    out_line(&format!("Folder:    {}", dir.display()))?;
    out_line(&format!(
        "Suggested: {} ({})",
        style.green(&result.suggested),
        label
    ))?;
    if !summary.is_empty() {
        out_line(&format!("For:       {summary}"))?;
    }

    let reasons = result.evidence.get(&result.suggested);
    if let Some(items) = reasons.filter(|v| !v.is_empty()) {
        out_line(&format!("Why:       {}", items.join("; ")))?;
    } else {
        out_line("Why:       No project-specific signals matched, so the default kit was chosen.")?;
    }

    if !result.alternatives.is_empty() {
        out_line(&format!("Other fits: {}", result.alternatives.join(", ")))?;
    }
    if result.truncated {
        out_line(&style.yellow(&format!(
            "Note:      Stopped scanning after {} files.",
            result.scanned
        )))?;
    }
    Ok(ExitCode::SUCCESS)
}

fn run_show(kit_id: &str, json: bool, style: &Style) -> io::Result<ExitCode> {
    if let Err(err) = eva_kits::load_kit(kit_id) {
        return emit_error(&err.to_string(), json, 1);
    }
    let Some(summary) = eva_kits::list_kits().into_iter().find(|k| k.id == kit_id) else {
        return emit_error(eva_kits::NO_KIT, json, 1);
    };

    if json {
        return print_json(&summary);
    }

    out_line(&format!("Kit:          {} ({})", summary.id, summary.label))?;
    out_line(&format!("For:          {}", summary.summary))?;
    if !summary.works_with.is_empty() {
        out_line(&format!("Works with:   {}", summary.works_with))?;
    }
    out_line(&format!(
        "Instructions: AGENTS.md ({})",
        plural(summary.agents_md_lines, "line", "lines")
    ))?;

    out_line("")?;
    if summary.skills.is_empty() {
        out_line("Skills: none")?;
    } else {
        out_line(&format!(
            "Skills ({}):",
            summary.skills.len()
        ))?;
        let name_w = summary.skills.iter().map(|s| s.name.len()).max().unwrap_or(0);
        for skill in &summary.skills {
            out_line(&format!("  {:<name_w$}  {}", skill.name, skill.description))?;
        }
    }

    out_line("")?;
    if summary.mcp.is_empty() {
        out_line("Services: none")?;
    } else {
        out_line(&format!("Services ({}):", summary.mcp.len()))?;
        for svc in &summary.mcp {
            let id = svc
                .name
                .as_deref()
                .or(svc.builtin.as_deref())
                .unwrap_or(&svc.label);
            let tag = if svc.default {
                style.green("default")
            } else {
                style.dim("optional")
            };
            let detail = if !svc.summary.is_empty() {
                svc.summary.as_str()
            } else if !svc.note.is_empty() {
                svc.note.as_str()
            } else {
                svc.transport.as_str()
            };
            out_line(&format!("  {} [{}] — {}", id, tag, detail))?;
            if !svc.warning.is_empty() {
                out_line(&format!("    {}", style.yellow(&format!("note: {}", svc.warning))))?;
            }
        }
    }

    Ok(ExitCode::SUCCESS)
}

fn kind_label(kind: PlanItemKind) -> &'static str {
    match kind {
        PlanItemKind::Instructions => "instructions",
        PlanItemKind::Pointer => "pointer",
        PlanItemKind::Skill => "skill",
        PlanItemKind::Mcp => "service",
    }
}

fn run_plan(
    kit_id: &str,
    folder: Option<&Path>,
    harness: &str,
    json: bool,
    style: &Style,
) -> io::Result<ExitCode> {
    let dir = match resolve_folder(folder) {
        Ok(d) => d,
        Err(msg) => return emit_error(&msg, json, 1),
    };
    let plan = match eva_kits::plan(&dir, kit_id, harness, &PlanOptions::default()) {
        Ok(p) => p,
        Err(err) => return emit_error(&err.to_string(), json, 1),
    };

    if json {
        return print_json(&plan);
    }

    out_line(&format!(
        "Plan for kit '{}' in {} (agent: {}):",
        plan.kit, plan.workspace, plan.harness
    ))?;
    out_line("Nothing was written to disk.")?;

    let writes: Vec<_> = plan
        .items
        .iter()
        .filter(|i| matches!(i.action, PlanAction::Create | PlanAction::Update))
        .collect();
    let skips: Vec<_> = plan
        .items
        .iter()
        .filter(|i| i.action == PlanAction::Skip)
        .collect();

    out_line("")?;
    if writes.is_empty() {
        out_line("Would write: nothing")?;
    } else {
        out_line(&format!("Would write ({}):", writes.len()))?;
        for item in writes {
            let verb = match item.action {
                PlanAction::Create => style.green("create"),
                PlanAction::Update => style.yellow("update"),
                PlanAction::Skip => style.dim("skip"),
            };
            let suffix = if item.reason.is_empty() {
                String::new()
            } else {
                format!(" — {}", item.reason)
            };
            out_line(&format!(
                "  [{}] {} ({}){suffix}",
                verb,
                item.path,
                kind_label(item.kind),
            ))?;
        }
    }

    out_line("")?;
    if skips.is_empty() {
        out_line("Would leave alone: nothing")?;
    } else {
        out_line(&format!("Would leave alone ({}):", skips.len()))?;
        for item in skips {
            out_line(&format!(
                "  [{}] {} ({}) — {}",
                style.dim("keep"),
                item.path,
                kind_label(item.kind),
                item.reason
            ))?;
        }
    }

    for warning in &plan.warnings {
        out_line(&format!("Warning: {}", style.yellow(warning)))?;
    }

    Ok(ExitCode::SUCCESS)
}

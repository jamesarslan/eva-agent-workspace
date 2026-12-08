//! Pipeline tree and JSON graph representation for `eva factory show`.

use serde::{Deserialize, Serialize};

use crate::engine::WbCapabilities;
use crate::recipe::{DeliverMode, FactoryLevel, FactoryRecipe};
use crate::store::FactoryState;
use crate::AUTONOMOUS_MARK;

/// A single step node in the factory pipeline graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub summary: String,
    pub why: String,
    pub risk: String,
    pub removable: bool,
}

/// Directed link from one step to the next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphLink {
    pub from: String,
    pub to: String,
}

/// Complete graph representation for web, phone, and CLI rendering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryGraph {
    pub name: String,
    pub level: FactoryLevel,
    pub autonomous: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub autonomous_mark: Option<String>,
    pub checks_proven: bool,
    pub folder: String,
    pub worker: String,
    pub protected_paths: Vec<String>,
    pub protection_enforced: bool,
    /// The level the factory really runs at: its own level, capped by the computer's safety level.
    #[serde(default)]
    pub effective_level: FactoryLevel,
    /// Plain sentence present only when the factory runs below its saved level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level_note: Option<String>,
    pub nodes: Vec<GraphNode>,
    pub links: Vec<GraphLink>,
}

/// Build the ordered pipeline graph for a factory recipe without engine capability info
/// (assumes path protection is not enforced).
pub fn build_graph(recipe: &FactoryRecipe, state: &FactoryState) -> FactoryGraph {
    build_graph_with_capabilities(recipe, state, None)
}

/// Build the graph as the factory really runs on a computer at `work`: the steps follow the
/// capped level, `level` stays the saved one, and `effective_level` / `level_note` say the rest.
pub fn build_graph_at_level(
    recipe: &FactoryRecipe,
    state: &FactoryState,
    caps: Option<&WbCapabilities>,
    work: eva_worklevel::WorkLevel,
) -> FactoryGraph {
    let effective = recipe.level.capped(work);
    let mut running = recipe.clone();
    running.level = effective;
    let mut graph = build_graph_with_capabilities(&running, state, caps);
    graph.level = recipe.level;
    graph.autonomous = recipe.level == FactoryLevel::Autonomous;
    graph.autonomous_mark = graph.autonomous.then(|| AUTONOMOUS_MARK.to_string());
    graph.effective_level = effective;
    graph.level_note = recipe.level.capped_note(work);
    graph
}

/// Build the ordered pipeline graph for a factory recipe using probed `wb` engine capabilities.
pub fn build_graph_with_capabilities(
    recipe: &FactoryRecipe,
    state: &FactoryState,
    caps: Option<&WbCapabilities>,
) -> FactoryGraph {
    let mut nodes = Vec::new();
    let protection_enforced = caps.is_some_and(|c| c.protect);
    let effective_loops = recipe.level.effective_repair_passes(recipe.repair_passes);

    // 1. Intake
    let rules_text = recipe
        .rules_file
        .as_deref()
        .map(|r| format!(" and read rules from {r}"))
        .unwrap_or_default();
    let concurrency_text = match (recipe.level, recipe.limits.runs_at_once) {
        (FactoryLevel::Autonomous, Some(n)) => format!(" (up to {n} runs at once)"),
        _ => String::new(),
    };
    nodes.push(GraphNode {
        id: "intake".into(),
        kind: "intake".into(),
        label: "Intake".into(),
        summary: format!(
            "Open an isolated worktree of {}{rules_text}{concurrency_text}.",
            recipe.folder
        ),
        why: "Keeps every run isolated from your working checkout and loads the folder's rules before work starts.".into(),
        risk: "A missing rules file or dirty base state can steer the worker in the wrong direction.".into(),
        removable: false,
    });

    // 2. Plan
    nodes.push(GraphNode {
        id: "plan".into(),
        kind: "plan".into(),
        label: "Plan".into(),
        summary: format!(
            "Worker '{}' plans the change before editing any file.",
            recipe.worker
        ),
        why: "Forces the worker to map affected files and steps before touching code.".into(),
        risk: "An under-specified task can produce a plan that solves the wrong problem.".into(),
        removable: true,
    });

    // 3. Approval (Guarded only)
    if recipe.level == FactoryLevel::Guarded {
        nodes.push(GraphNode {
            id: "approval".into(),
            kind: "approval".into(),
            label: "Approval".into(),
            summary: "Pause after planning and wait for a person to approve before any file changes.".into(),
            why: "Gives a human a clear checkpoint before the worker writes to the repository.".into(),
            risk: "Runs stay paused until someone reviews and approves the plan.".into(),
            removable: true,
        });
    }

    // 4. Build
    let time_note = recipe
        .limits
        .minutes_per_run
        .map(|m| format!(" within {m} minutes"))
        .unwrap_or_default();
    nodes.push(GraphNode {
        id: "build".into(),
        kind: "build".into(),
        label: "Build".into(),
        summary: format!(
            "Worker '{}' implements the change in mode '{}' (workflow sdlc){time_note}.",
            recipe.worker,
            recipe.level.wb_mode()
        ),
        why: "Applies the planned edits inside the isolated worktree.".into(),
        risk: "A worker can make partial or overly broad edits if the task scope is ambiguous.".into(),
        removable: false,
    });

    // 5. Check (never removable)
    let checks_joined = recipe.combined_verify_cmd();
    let proven_note = if state.checks_proven {
        ""
    } else {
        " [checks not proven on untouched folder]"
    };
    nodes.push(GraphNode {
        id: "check".into(),
        kind: "check".into(),
        label: "Check".into(),
        summary: format!("Run `{checks_joined}` and stop at the first failure{proven_note}."),
        why: "Proves the change against real commands rather than trusting the worker's claim.".into(),
        risk: "Weak or slow checks let bugs slip through or stall the repair loop.".into(),
        removable: false,
    });

    // 6. Repair
    nodes.push(GraphNode {
        id: "repair".into(),
        kind: "repair".into(),
        label: "Repair".into(),
        summary: format!(
            "Feed failing check output back to '{}' for up to {effective_loops} repair pass(es).",
            recipe.worker
        ),
        why: "Recovers automatically from compiler errors, lint issues, and test failures.".into(),
        risk: "Repeated repair passes can thrash or paper over root causes if checks are unclear.".into(),
        removable: true,
    });

    // Extra stages (only when switched on)
    if recipe.stages.critic {
        nodes.push(GraphNode {
            id: "critic".into(),
            kind: "stage".into(),
            label: "Critic".into(),
            summary: "Run the critic stage (--critic) to challenge the diff before delivery.".into(),
            why: "Catches design flaws, missed edge cases, and subtle regressions.".into(),
            risk: "If the installed wb lacks --critic, this stage is skipped with a notice.".into(),
            removable: true,
        });
    }
    if recipe.stages.negative_test {
        nodes.push(GraphNode {
            id: "negative_test".into(),
            kind: "stage".into(),
            label: "Negative Test".into(),
            summary: "Run negative tests (--negative-test) to verify failure paths and boundaries.".into(),
            why: "Ensures invalid inputs and error conditions fail safely instead of silently.".into(),
            risk: "If the installed wb lacks --negative-test, this stage is skipped with a notice.".into(),
            removable: true,
        });
    }
    if recipe.proof.is_active() {
        let mut proof_parts = vec!["diff scope and test integrity".to_string()];
        if !recipe.proof.browser_urls.is_empty() || recipe.proof.require_artifacts {
            proof_parts.push("runtime/browser artifacts".to_string());
        }
        if recipe.proof.fresh_verifier {
            proof_parts.push("independent fresh-context verification".to_string());
        }
        if !recipe.proof.protected_paths.is_empty() {
            proof_parts.push(format!(
                "extra protected paths ({})",
                recipe.proof.protected_paths.join(", ")
            ));
        }
        nodes.push(GraphNode {
            id: "proof_verify".into(),
            kind: "proof".into(),
            label: "Proof Verify".into(),
            summary: "Prove it works: bind command outputs, diff scope, runtime artifacts, and independent verdict to this commit".into(),
            why: format!(
                "Replaces self-reports with real evidence bound to this commit: {}.",
                proof_parts.join(", ")
            ),
            risk: "Missing required artifacts or an unreachable verifier mark the run unproven (amber) instead of green; protected-path violations or deleted tests fail the run.".into(),
            removable: false,
        });
    }
    if recipe.stages.reviewers {
        nodes.push(GraphNode {
            id: "reviewers".into(),
            kind: "stage".into(),
            label: "Reviewers".into(),
            summary: "Run independent reviewer checks (--reviewers) over the proposed change.".into(),
            why: "Adds a second perspective on correctness and maintainability.".into(),
            risk: "If the installed wb lacks --reviewers, this stage is skipped with a notice.".into(),
            removable: true,
        });
    }

    // 7. Guard (never removable)
    let protected_list = recipe.protected_paths.join(", ");
    let (guard_summary, guard_why, guard_risk) = if protection_enforced {
        (
            format!(
                "Verify checks passed and protected paths were untouched ({protected_list})."
            ),
            "Prevents a run from weakening its own checks, CI files, rules, or .eva/ settings."
                .to_string(),
            "If a legitimate task needs to edit a protected file, a human must apply that change directly."
                .to_string(),
        )
    } else {
        (
            format!(
                "Verify checks passed; protected paths ({protected_list}) — this engine can not yet stop a run from changing these files; they are listed so you can look at them in the result."
            ),
            "Checks still run, but this engine can not yet stop a run from changing these files; they are listed so you can look at them in the result."
                .to_string(),
            "This engine can not yet stop a run from changing protected files; review the diff for listed paths before accepting the result."
                .to_string(),
        )
    };
    nodes.push(GraphNode {
        id: "guard".into(),
        kind: "guard".into(),
        label: "Guard".into(),
        summary: guard_summary,
        why: guard_why,
        risk: guard_risk,
        removable: false,
    });

    // 8. Deliver
    let deliver_summary = match (recipe.deliver.mode, recipe.deliver.merge_target()) {
        (DeliverMode::Merge, Some(branch)) => {
            format!("Merge passing work into branch '{branch}' via --merge-into.")
        }
        _ => "Leave passing work on the run's own branch for review.".into(),
    };
    nodes.push(GraphNode {
        id: "deliver".into(),
        kind: "deliver".into(),
        label: "Deliver".into(),
        summary: deliver_summary,
        why: "Places verified work where the team expects to review or integrate it.".into(),
        risk: "Merging directly into a shared branch can still cause merge conflicts with concurrent work.".into(),
        removable: false,
    });

    // 9. Notice
    let (notice_summary, notice_why) = if recipe.limits.has_any() {
        let limit_text = recipe.limits.summary();
        (
            format!(
                "Record run outcome in Eva's ledger and report status (limits: {limit_text})."
            ),
            "Keeps an audit trail and enforces the configured run limits.".to_string(),
        )
    } else {
        (
            "Record run outcome in Eva's ledger and report status (no limits set).".to_string(),
            "Keeps an audit trail of every run; no run limits are set.".to_string(),
        )
    };
    nodes.push(GraphNode {
        id: "notice".into(),
        kind: "notice".into(),
        label: "Notice".into(),
        summary: notice_summary,
        why: notice_why,
        risk: "Ignoring failure notices leaves broken branches unreviewed.".into(),
        removable: true,
    });

    let mut links = Vec::with_capacity(nodes.len().saturating_sub(1));
    for pair in nodes.windows(2) {
        links.push(GraphLink {
            from: pair[0].id.clone(),
            to: pair[1].id.clone(),
        });
    }

    let autonomous = recipe.level == FactoryLevel::Autonomous;
    FactoryGraph {
        name: recipe.name.clone(),
        level: recipe.level,
        autonomous,
        autonomous_mark: autonomous.then(|| AUTONOMOUS_MARK.to_string()),
        checks_proven: state.checks_proven,
        folder: recipe.folder.clone(),
        worker: recipe.worker.clone(),
        protected_paths: recipe.protected_paths.clone(),
        protection_enforced,
        effective_level: recipe.level,
        level_note: None,
        nodes,
        links,
    }
}

/// Render a factory graph as a plain-text tree, optionally with `--explain` lines.
pub fn render_tree(graph: &FactoryGraph, explain: bool) -> String {
    let mut out = String::new();
    let header_mark = if graph.autonomous {
        format!(" {AUTONOMOUS_MARK}")
    } else {
        String::new()
    };
    let unproven = if graph.checks_proven {
        ""
    } else {
        " (checks not proven)"
    };
    out.push_str(&format!(
        "Factory: {} [{}]{header_mark}{unproven}\n",
        graph.name,
        graph.level.display_name()
    ));
    if let Some(note) = &graph.level_note {
        out.push_str(&format!("Level:   {note}\n"));
    }
    out.push_str(&format!("Folder:  {}\n", graph.folder));
    out.push_str(&format!("Worker:  {}\n", graph.worker));
    out.push_str(&format!(
        "Protected paths: {}\n",
        graph.protected_paths.join(", ")
    ));
    out.push('\n');

    let total = graph.nodes.len();
    for (idx, node) in graph.nodes.iter().enumerate() {
        let is_last = idx + 1 == total;
        let branch = if is_last { "└─" } else { "├─" };
        let cont = if is_last { "   " } else { "│  " };
        let lock = if !node.removable && matches!(node.id.as_str(), "check" | "guard") {
            " (required)"
        } else {
            ""
        };
        out.push_str(&format!("{branch} {}{lock}: {}\n", node.label, node.summary));
        if explain {
            out.push_str(&format!("{cont}Why:  {}\n", node.why));
            out.push_str(&format!("{cont}Risk: {}\n", node.risk));
        }
    }
    out
}

//! Helpers of Eva Native Chat and Work, powered by `eva-helpers`.

use super::UiMsg;
use eva_harness::ToolSecretHook;
use eva_router::ModelPurpose;
use eva_turns::LaneModelOptions;
use std::sync::{mpsc, Arc};

#[cfg(test)]
pub(crate) use eva_helpers::serial_transport;
pub(crate) use eva_helpers::{CurrentLane, Step, TaskTool, WAITS};

const STARTED: &str = "started";
const WORKING: &str = "works";
const FINISHED: &str = "finished";
const PARTIAL: &str = "reached the step limit";
const FAILED: &str = "stopped without a result";

fn status(step: &Step<'_>) -> &'static str {
    match (step.done, step.waits) {
        (Some(true), _) if step.incomplete => PARTIAL,
        (Some(true), _) => FINISHED,
        (Some(false), _) => FAILED,
        (None, Some(true)) => WAITS,
        (None, Some(false)) => WORKING,
        (None, None) => STARTED,
    }
}

/// The progress callback carries text. Only recognize states emitted here,
/// without sending any part of the assignment or report to the page.
pub(crate) fn worker_state(text: &str) -> Option<(usize, &'static str)> {
    let (id, line) = text.strip_prefix("Worker ")?.split_once(' ')?;
    let id = id.parse().ok()?;
    if !(1..=eva_helpers::MAX_WORKERS).contains(&id) {
        return None;
    }
    let state = match line {
        STARTED => "started",
        WORKING => "working",
        WAITS => "waiting",
        FINISHED => "finished",
        PARTIAL => "incomplete",
        FAILED => "failed",
        _ => return None,
    };
    Some((id, state))
}

/// Build the `task` tool for a daemon Chat turn, forwarding helper status lines to `ui`.
pub(super) fn for_chat(
    lane: CurrentLane,
    purpose: ModelPurpose,
    options: LaneModelOptions,
    secrets: Arc<dyn ToolSecretHook>,
    ui: mpsc::Sender<UiMsg>,
) -> TaskTool {
    TaskTool::reporting(lane, purpose, options, secrets, move |step| {
        let status = status(&step);
        let _ = ui.send(UiMsg::Progress(
            "worker".into(),
            format!("Worker {} {status}", step.n),
            Some(step.model.into()),
        ));
    })
}

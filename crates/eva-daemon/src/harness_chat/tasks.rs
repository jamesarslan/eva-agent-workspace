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
        (None, None) if step.advanced() => WORKING,
        (None, None) => STARTED,
    }
}

/// The progress callback carries text. Only recognize states emitted here,
/// without passing assignments or reports through the activity log.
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

/// Only the bounded final answer and a count. No tool output, arguments or private thoughts.
pub(crate) fn details(event: &mut serde_json::Value, step: &Step<'_>, safe: impl Fn(&str) -> String) {
    event["helper_calls"] = serde_json::json!(step.calls);
    if let (Some(true), Some(text)) = (step.done, step.report) {
        let mut report = safe(text);
        if report.len() > 8192 {
            report.truncate(report.floor_char_boundary(8192));
            report.push_str("\n[Report shortened]");
        }
        event["helper_report"] = serde_json::json!(report);
    }
}

/// Build the `task` tool for a daemon Chat turn, forwarding helper status lines to `ui`.
pub(super) fn for_chat(
    lane: CurrentLane,
    purpose: ModelPurpose,
    options: LaneModelOptions,
    secrets: Arc<dyn ToolSecretHook>,
    ui: mpsc::Sender<UiMsg>,
) -> TaskTool {
    TaskTool::reporting(lane, purpose, options, Arc::clone(&secrets), move |step| {
        let text = format!("Worker {} {}", step.n, status(&step));
        if !step.advanced() {
            let _ = ui.send(UiMsg::Progress("worker".into(), text.clone(), Some(step.model.into())));
        }
        // Only the live answer receives details. A page joining later gets the
        // latest complete snapshot for this number, including the final report.
        let mut event = crate::sse_status_payload("worker", &text, Some(step.model));
        details(&mut event, &step, |s| secrets.scrub_output(s));
        event["helper_task"] = serde_json::json!(crate::work_sessions::truncate_title(
            &secrets.scrub_output(&eva_router::strip_thinking(step.task)), 120,
        ));
        let _ = ui.send(UiMsg::News("status", event));
    })
}

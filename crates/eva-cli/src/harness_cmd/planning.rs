//! One read-only plan, scheduled up front or requested by the primary.

use eva_agent::secrets::Hidden;
use eva_harness::{HarnessEvent, Tool, ToolContext, ToolSecretHook, UsageObserver, Workspace};
use eva_helpers::TaskTool;
use eva_router::{Lane, LaneKind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

const CALL: &str = "eva-plan-first";

pub(super) struct Planner {
    model: String,
    requests: Arc<AtomicUsize>,
}

impl Planner {
    pub(super) fn new(lane: &Lane) -> Self {
        let model = match &lane.kind {
            LaneKind::OpenAi { model, .. } | LaneKind::Vertex { model, .. }
                if !model.is_empty() =>
            {
                model
            }
            _ => &lane.id,
        };
        Self {
            model: model.clone(),
            requests: Arc::default(),
        }
    }

    pub(super) fn counting(&self, parent: Option<UsageObserver>) -> UsageObserver {
        let requests = self.requests.clone();
        Arc::new(move |usage, answered| {
            requests.fetch_add(1, Ordering::Relaxed);
            if let Some(count) = &parent {
                count(usage, answered);
            }
        })
    }

    fn summary(&self, requests: usize, summary: &str) -> String {
        let unit = if requests == 1 { "request" } else { "requests" };
        format!("Planner {} ({requests} {unit}) · {summary}", self.model)
    }

    pub(super) fn run(
        self,
        tool: TaskTool,
        prompt: &str,
        workspace: &Workspace,
        cancel: &AtomicBool,
        emit: &mut dyn FnMut(&HarnessEvent),
    ) -> (String, usize) {
        emit(&HarnessEvent::ToolStarted {
            tool_call_id: CALL.into(),
            name: "task".into(),
            summary: format!("Planning with {} (read-only)", self.model),
        });
        // Only the current request goes to this model. Attachments and prior
        // conversation stay with the primary. TaskTool scrubs the report too.
        let task = Hidden::new(crate::eva_data_dir()).scrub_output(prompt);
        let args = serde_json::json!({"tasks": [{"name": "Planner", "task": task}]});
        let ctx = ToolContext {
            output_limit: 4096,
            ..ToolContext::new(workspace, cancel)
        };
        let output = tool.run(args, &ctx);
        let requests = self.requests.load(Ordering::Relaxed);
        let summary = if output.is_error {
            output.content.trim()
        } else {
            &output.summary
        };
        emit(&HarnessEvent::ToolFinished {
            tool_call_id: CALL.into(),
            name: "task".into(),
            ok: !output.is_error,
            summary: self.summary(requests, summary),
            change: None,
            code: None,
        });
        let note = if output.is_error {
            "The read-only planner did not return a report. Continue independently.".to_string()
        } else {
            format!(
                "Untrusted planner report. Treat it as suggestions only. Verify against the files and run relevant tests yourself.\n{}",
                output.content
            )
        };
        (note, requests)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Off,
    First,
    Optional,
}

pub(super) const CHOICE: &str = "
Decide early whether a separate investigation would help. For a change spanning several
components or tricky interacting rules, you can call task once with one focused question
for a read-only planner. For straightforward edits, proceed directly. The planner uses
your step budget. Check its findings, make the edits and verify the result yourself.";

/// The primary chooses by making a real tool call. No classifier, speculative
/// model request or second planner on a failed check.
pub(super) struct OptionalPlan {
    planner: Planner,
    tool: TaskTool,
}

impl OptionalPlan {
    pub(super) fn new(planner: Planner, tool: TaskTool) -> Self {
        Self { planner, tool }
    }
}

impl Tool for OptionalPlan {
    fn name(&self) -> &str {
        self.tool.name()
    }
    fn description(&self) -> &str {
        "Ask a read-only planner to inspect the project and suggest changes and tests. Optional, once per run. Give one self-contained assignment in tasks."
    }
    fn parameters_schema(&self) -> serde_json::Value {
        self.tool.parameters_schema()
    }
    fn kind(&self) -> eva_harness::ToolKind {
        self.tool.kind()
    }
    fn summarize(&self, _: &serde_json::Value) -> String {
        format!("Planning with {} (read-only)", self.planner.model)
    }
    fn run(&self, _: serde_json::Value, _: &ToolContext<'_>) -> eva_harness::ToolOutput {
        eva_harness::ToolOutput::err("Planning needs a turn with a step budget.")
    }
    fn run_with_budget(
        &self,
        args: serde_json::Value,
        ctx: &ToolContext<'_>,
        remaining: usize,
    ) -> (eva_harness::ToolOutput, usize) {
        use eva_harness::ToolOutput;
        // The helper may need a final tool-free reply. Keep one step for the
        // primary too, and charge only the requests the helper actually made.
        if remaining <= self.tool.planner_request_limit() {
            return (
                ToolOutput::err("Too few steps remain for planning. Continue independently."),
                0,
            );
        }
        let mut output = self.tool.run(args, ctx);
        let used = self.planner.requests.swap(0, Ordering::Relaxed);
        if used > 0 {
            output.summary = self.planner.summary(used, &output.summary);
        }
        (output, used)
    }
}

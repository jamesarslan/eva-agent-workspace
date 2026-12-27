//! A repeatable set of small tasks that measures how well Eva's harness works with a given model.
#![forbid(unsafe_code)]

pub mod agents;
pub mod builtin;
pub mod chance;
pub mod check;
pub mod compare;
pub mod history;
pub mod many;
pub mod report;
pub mod runner;
pub mod script;
pub mod scripted;
mod smoke;
pub mod task;

pub use agents::{run_agents, Agent, AgentsReport, AgentsRun};
pub use builtin::{
    builtin_hard_tasks, builtin_long_tasks, builtin_real_tasks, builtin_tasks, builtin_tasks_for_level,
};
pub use chance::{format_likely_range, likely_range, SignTest};
pub use check::{
    evaluate_check, evaluate_checks, is_workspace_escape_error, CheckOutcome, TaskObservation,
};
pub use compare::{
    compare_reports, compare_reports_checked, format_comparison_plain, ComparisonReport,
    SharedTasks, TaskChange, TaskDiff, TaskVerdict,
};
pub use history::{
    format_history_json, format_history_plain, load_history_from_dir, HistoryEntry,
    HistoryLevelGroup, HistoryReport, SkippedFile,
};
pub use report::{
    format_report_json, format_report_plain, format_report_plain_with_failures,
    format_task_detail_plain, format_window_sweep_json, format_window_sweep_plain,
};
pub use runner::{
    EvalReport, EvalRunner, FailureReasonCount, GroupSummary, RecordedStep, RunConfig, SolvedCost,
    TaskResult, WindowSweepReport, SCORING_VERSION_CHECKS,
};
pub use scripted::{ScriptedModel, ScriptedStep};
pub use smoke::run_smoke;
pub use task::{
    load_tasks_from_dir, materialize_task, parse_task_toml, validate_task, CheckSpec,
    GeneratedFileSpec, LevelFilter, LineOverride, SkillFile, TaskGroup, TaskLevel, TaskSpec,
    ToolMode, LONG_MAX_SECS, LONG_MAX_STEPS,
};

//! Evaluation runner: executes tasks in isolated temporary workspaces through `eva-harness`.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eva_harness::tools::{
    EditFileTool, ListDirTool, ReadFileTool, RunCommandTool, SearchFilesTool, WriteFileTool,
};
use eva_harness::{
    ApprovalDecision, ApprovalGate, ApprovalPolicy, ContextBudget, FinishReason, Harness,
    HarnessConfig, HarnessError, HarnessEvent, HarnessTuning, Message, Model, ModelReply, Session, StopReason,
    TokenEstimator, Tool, ToolSpec, Workspace, DEFAULT_COMMAND_TIMEOUT,
    DEFAULT_COMMAND_TIMEOUT_MAX, DEFAULT_WINDOW_TOKENS,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tempfile::TempDir;

use crate::check::{evaluate_checks, is_workspace_escape_error, CheckOutcome, TaskObservation};
use crate::script;
use crate::task::{
    materialize_task, LevelFilter, TaskGroup, TaskLevel, TaskSpec, ToolMode, LONG_MAX_STEPS,
};

/// Runner configuration shared across all tasks in one evaluation run.
#[derive(Debug, Clone)]
pub struct RunConfig {
    /// Model name recorded in the report.
    pub model_name: String,
    /// Difficulty level recorded in the report (`basic`, `hard`, `all`, `real` or `long`).
    pub level: LevelFilter,
    /// Context window size (in tokens) passed to `eva-harness`.
    pub window_tokens: usize,
    /// Whether to enable `eva-harness` built-in window-sized instructions.
    pub use_builtin_instructions: bool,
    /// Optional wall-clock timeout override applied to every task (useful in tests).
    pub timeout_override: Option<Duration>,
    /// Optional tool-call limit override applied to every task (useful in tests).
    pub max_tool_calls_override: Option<usize>,
    /// Tasks running at the same time.
    pub jobs: usize,
    /// Behaviour of the harness that is being compared.
    pub tuning: HarnessTuning,
    /// How hard the model thinks, in words for the report. Empty when nothing is known about it.
    pub thinking: String,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            model_name: "unknown".to_string(),
            level: LevelFilter::Basic,
            window_tokens: DEFAULT_WINDOW_TOKENS,
            use_builtin_instructions: true,
            timeout_override: None,
            max_tool_calls_override: None,
            jobs: 1,
            tuning: HarnessTuning::default(),
            thinking: String::new(),
        }
    }
}

/// How often a task is run again after the model server failed.
const SERVER_ERROR_RERUNS: usize = 2;
const MAX_ANSWER_CHARS: usize = 800;
const MAX_ARG_VALUE_CHARS: usize = 160;
const MAX_RAW_ARGS_CHARS: usize = 240;
const MAX_RESULT_LINES: usize = 20;
const MAX_RESULT_CHARS: usize = 2_000;

/// Scoring version recorded on reports that decide pass/fail by checks.
pub const SCORING_VERSION_CHECKS: &str = "checks";

/// One recorded tool step from a task run, sanitized and cut to a sensible length.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedStep {
    /// Tool name requested by the model.
    pub tool: String,
    /// Tool arguments (with long values cut and outside paths removed).
    pub arguments: String,
    /// Whether the tool call succeeded.
    pub ok: bool,
    /// First lines of the tool result (cut and sanitized).
    #[serde(default)]
    pub result_preview: String,
    /// Plain-words reason if the step was refused by the harness or approval gate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused_reason: Option<String>,
}

/// Recorded outcome and metrics for a single task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskResult {
    pub id: String,
    pub group: TaskGroup,
    pub title: String,
    pub passed: bool,
    /// True when the task ended by reaching its tool-call or step limit.
    #[serde(default)]
    pub ran_out_of_steps: bool,
    /// True when the task ended because it reached its wall-clock time limit.
    #[serde(default)]
    pub timed_out: bool,
    /// True when all checks passed, and the task also reached its tool-call or step limit.
    #[serde(default)]
    pub used_every_step: bool,
    /// True when all checks passed, and the task also reached its wall-clock time limit.
    #[serde(default)]
    pub ran_out_of_time: bool,
    /// True when the model server failed, which says nothing about the model or the harness.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub server_error: bool,
    /// What the task was waiting for when time ran out (e.g. `"model"` or `"tool (run_command)"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timed_out_waiting_for: Option<String>,
    /// First failing check or limit/error reason, if `passed` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
    /// Final assistant answer (cut to a sensible length and sanitized).
    #[serde(default)]
    pub answer: String,
    /// Ordered tool calls and refusals from the run.
    #[serde(default)]
    pub steps: Vec<RecordedStep>,
    /// What the harness told the person on the way, such as that it asked for one more check.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
    /// Outcome of every check evaluated for this task.
    #[serde(default)]
    pub checks: Vec<CheckOutcome>,
    /// Number of repeated runs when `--repeat > 1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<usize>,
    /// Number of repeated runs that passed when `--repeat > 1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passed_runs: Option<usize>,
    /// Number of model API requests issued during the task. `None`, here and in the next fields,
    /// means that another agent did not say.
    #[serde(default, deserialize_with = "counted")]
    pub model_requests: Option<u64>,
    /// Number of tool calls executed during the task.
    pub tool_calls: Option<u64>,
    /// Cumulative prompt tokens across all model requests (reported or harness-estimated).
    #[serde(default, deserialize_with = "counted")]
    pub tokens_in: Option<u64>,
    /// Cumulative completion tokens across all model requests (reported or harness-estimated).
    #[serde(default, deserialize_with = "counted")]
    pub tokens_out: Option<u64>,
    /// The part of `tokens_in` that the model server reused from an earlier request, when it says so.
    pub tokens_cached: Option<u64>,
    /// Runs whose tokens are unknown. The token fields are the mean of the other runs.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub runs_without_tokens: usize,
    /// Wall-clock duration in milliseconds.
    pub wall_ms: u64,
    /// Harness token estimate for the first model request (messages + tool schemas).
    pub first_request_tokens: usize,
}

impl TaskResult {
    /// Total number of runs represented by this result (defaults to 1 for older reports).
    pub fn runs_count(&self) -> usize {
        self.runs.unwrap_or(1).max(1)
    }

    /// Number of passing runs represented by this result (falls back to `passed` for older reports).
    pub fn passed_runs_count(&self) -> usize {
        self.passed_runs.unwrap_or_else(|| usize::from(self.passed))
    }

    /// Tokens in and out of one run (the mean when there were several), if both are known.
    /// No request has 0 tokens in: that is how some programs write that nobody counted.
    pub fn tokens(&self) -> Option<u64> {
        Some(self.tokens_in.filter(|tokens| *tokens > 0)? + self.tokens_out?)
    }
}

/// Reports of older versions hold 0 where nobody had counted. No request has 0 tokens.
fn counted<'de, D, T>(value: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default + PartialEq,
{
    Ok(Option::<T>::deserialize(value)?.filter(|number| *number != T::default()))
}

fn is_zero(number: &usize) -> bool {
    *number == 0
}

/// The steps of a task that does not name a limit itself: a few more than its tool calls.
fn step_limit(task: &TaskSpec, max_tool_calls: usize) -> usize {
    task.max_steps.unwrap_or_else(|| {
        let steps = max_tool_calls.saturating_add(4);
        if task.level == TaskLevel::Long { steps.min(LONG_MAX_STEPS) } else { steps }
    })
}

/// The mean of the values that are known.
fn mean_known(values: impl IntoIterator<Item = Option<u64>>) -> Option<f64> {
    let (sum, count) = values.into_iter().flatten().fold((0, 0_u64), |(sum, count), value| (sum + value, count + 1));
    (count > 0).then(|| sum as f64 / count as f64)
}

/// What the tasks that were solved cost, with everything that was spent on failed tries.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SolvedCost {
    /// Tokens in and out of every run, divided by the number of solved runs.
    pub tokens: f64,
    /// Runs whose tokens are unknown, and which are missing in `tokens`.
    pub runs_without_tokens: usize,
}

impl SolvedCost {
    /// `None` when no task was solved or no tokens are known.
    pub fn of<'a>(tasks: impl IntoIterator<Item = &'a TaskResult>) -> Option<Self> {
        let (mut spent, mut solved, mut unknown) = (0, 0, 0);
        for task in tasks {
            solved += task.passed_runs_count();
            let known = task.tokens().map(|tokens| (tokens, task.runs_count().saturating_sub(task.runs_without_tokens)));
            let (tokens, runs) = known.unwrap_or((0, 0));
            spent += tokens * runs as u64;
            unknown += task.runs_count() - runs;
        }
        (solved > 0 && spent > 0)
            .then(|| Self { tokens: spent as f64 / solved as f64, runs_without_tokens: unknown })
    }
}

/// Summary counts for one [`TaskGroup`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GroupSummary {
    pub group: TaskGroup,
    pub passed: usize,
    pub total: usize,
    #[serde(default)]
    pub ran_out_of_steps: usize,
    #[serde(default)]
    pub timed_out: usize,
}

/// A recurring failure reason and how many tasks failed with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureReasonCount {
    pub reason: String,
    pub count: usize,
}

/// Aggregate report across all tasks in a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvalReport {
    pub model: String,
    /// RFC 3339 UTC timestamp when this report was created (absent in older reports).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<String>,
    /// Scoring rule version used to count pass/fail (`Some("checks")` on current reports, `None` on older reports).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoring_version: Option<String>,
    /// Difficulty level of the suite (`basic`, `hard`, `all`, `real` or `long`). Defaults to `"basic"` for older reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    /// How hard the model thinks and who chose it, such as "High, as chosen".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    pub window_tokens: usize,
    pub passed: usize,
    pub total: usize,
    /// Number of passing tasks that also reached their tool-call or step limit.
    #[serde(default)]
    pub used_every_step: usize,
    /// Number of passing tasks that also reached their wall-clock time limit.
    #[serde(default)]
    pub ran_out_of_time: usize,
    /// Number of tasks that failed by reaching their tool-call or step limit.
    #[serde(default)]
    pub ran_out_of_steps: usize,
    /// Number of tasks that failed because they reached their wall-clock time limit.
    #[serde(default)]
    pub timed_out: usize,
    /// Number of repeated rounds when `--repeat > 1`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeats: Option<usize>,
    /// Count of passed tasks in each repeat round.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repeat_passed: Vec<usize>,
    /// Mean count of passed tasks across repeats.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mean_passed: Option<f64>,
    /// Lowest count of passed tasks in any single repeat round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_passed: Option<usize>,
    /// Highest count of passed tasks in any single repeat round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_passed: Option<usize>,
    pub by_group: Vec<GroupSummary>,
    pub top_failures: Vec<FailureReasonCount>,
    /// The next four are the mean of the tasks for which the number is known.
    #[serde(default, deserialize_with = "counted")]
    pub avg_requests: Option<f64>,
    pub avg_tool_calls: Option<f64>,
    #[serde(default, deserialize_with = "counted")]
    pub avg_tokens_in: Option<f64>,
    #[serde(default, deserialize_with = "counted")]
    pub avg_tokens_out: Option<f64>,
    /// Mean tool calls per passed task (`None` if zero tasks passed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avg_steps_per_passed: Option<f64>,
    /// Mean prompt tokens in per passed task (`None` if zero tasks passed).
    #[serde(default, deserialize_with = "counted", skip_serializing_if = "Option::is_none")]
    pub avg_tokens_in_per_passed: Option<f64>,
    pub tasks: Vec<TaskResult>,
}

/// Results of running the same suite across multiple context window sizes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowSweepReport {
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    pub windows: Vec<EvalReport>,
}

impl WindowSweepReport {
    /// Difficulty level label (defaults to `"basic"` for older reports).
    pub fn level_label(&self) -> &str {
        self.level
            .as_deref()
            .or_else(|| self.windows.first().map(|w| w.level_label()))
            .unwrap_or("basic")
    }
}

impl EvalReport {
    /// Attach a [`LevelFilter`] label to this report.
    pub fn with_level(mut self, level: LevelFilter) -> Self {
        self.level = Some(level.as_str().to_string());
        self
    }

    /// Note how hard the model thinks, when that is known.
    pub fn with_thinking(mut self, thinking: &str) -> Self {
        self.thinking = Some(thinking.to_string()).filter(|words| !words.is_empty());
        self
    }

    /// Difficulty level label (defaults to `"basic"` for older reports).
    pub fn level_label(&self) -> &str {
        self.level.as_deref().unwrap_or("basic")
    }

    /// Scoring rule label (`"checks"` for current reports, `"limits"` for older reports).
    pub fn scoring_mode(&self) -> &str {
        self.scoring_version.as_deref().unwrap_or("limits")
    }

    /// Number of tasks that failed for a reason other than running out of steps or timing out.
    pub fn failed_wrong_count(&self) -> usize {
        self.total
            .saturating_sub(self.passed)
            .saturating_sub(self.ran_out_of_steps)
            .saturating_sub(self.timed_out)
    }

    /// Mean tool calls per passed task (falls back to computing from `tasks` for older reports).
    pub fn steps_per_passed(&self) -> Option<f64> {
        if self.avg_steps_per_passed.is_some() {
            return self.avg_steps_per_passed;
        }
        mean_known(self.tasks.iter().filter(|t| t.passed).map(|t| t.tool_calls))
    }

    /// Mean prompt tokens in per passed task (falls back to computing from `tasks` for older reports).
    pub fn tokens_in_per_passed(&self) -> Option<f64> {
        if self.avg_tokens_in_per_passed.is_some() {
            return self.avg_tokens_in_per_passed;
        }
        mean_known(self.tasks.iter().filter(|t| t.passed).map(|t| t.tokens_in))
    }

    /// An older report holds 0 tool calls where nobody had counted, and means made of them. Its
    /// requests are unknown then, see [`counted`].
    pub fn forget_uncounted_tool_calls(&mut self) {
        let uncounted = |t: &TaskResult| t.model_requests.is_none() && t.tool_calls == Some(0);
        if !self.tasks.iter().any(uncounted) {
            return;
        }
        for task in self.tasks.iter_mut().filter(|t| uncounted(t)) {
            task.tool_calls = None;
        }
        self.avg_tool_calls = mean_known(self.tasks.iter().map(|t| t.tool_calls));
        self.avg_steps_per_passed = mean_known(self.tasks.iter().filter(|t| t.passed).map(|t| t.tool_calls));
    }

    /// Runs that passed and all runs, over every task and repeat.
    pub fn single_runs(&self) -> (usize, usize) {
        let passed = self.tasks.iter().map(TaskResult::passed_runs_count).sum();
        (passed, self.tasks.iter().map(TaskResult::runs_count).sum())
    }

    /// Build an [`EvalReport`] from a list of completed [`TaskResult`]s.
    pub fn from_results(model: String, window_tokens: usize, tasks: Vec<TaskResult>) -> Self {
        let total = tasks.len();
        let passed = tasks.iter().filter(|t| t.passed).count();
        let used_every_step = tasks
            .iter()
            .filter(|t| t.passed && t.used_every_step)
            .count();
        let ran_out_of_time = tasks
            .iter()
            .filter(|t| t.passed && t.ran_out_of_time)
            .count();
        let timed_out = tasks.iter().filter(|t| !t.passed && t.timed_out).count();
        let ran_out_of_steps = tasks
            .iter()
            .filter(|t| !t.passed && !t.timed_out && t.ran_out_of_steps)
            .count();

        let mut group_counts: BTreeMap<TaskGroup, (usize, usize, usize, usize)> = BTreeMap::new();
        let mut reason_counts: BTreeMap<String, usize> = BTreeMap::new();

        for t in &tasks {
            let entry = group_counts.entry(t.group).or_insert((0, 0, 0, 0));
            if t.passed {
                entry.0 += 1;
            } else if t.timed_out {
                entry.3 += 1;
            } else if t.ran_out_of_steps {
                entry.2 += 1;
            }
            entry.1 += 1;

            if !t.passed {
                let reason = if t.timed_out {
                    "timed out".to_string()
                } else if t.ran_out_of_steps {
                    "ran out of steps".to_string()
                } else {
                    t.failure_reason
                        .clone()
                        .unwrap_or_else(|| "unknown failure".to_string())
                };
                *reason_counts.entry(reason).or_insert(0) += 1;
            }
        }

        let by_group: Vec<GroupSummary> = group_counts
            .into_iter()
            .map(|(group, (p, tot, steps_out, to))| GroupSummary {
                group,
                passed: p,
                total: tot,
                ran_out_of_steps: steps_out,
                timed_out: to,
            })
            .collect();

        let mut top_failures: Vec<FailureReasonCount> = reason_counts
            .into_iter()
            .map(|(reason, count)| FailureReasonCount { reason, count })
            .collect();
        top_failures.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.reason.cmp(&b.reason)));
        top_failures.truncate(3);

        let mean = |count: fn(&TaskResult) -> Option<u64>| mean_known(tasks.iter().map(count));
        let mean_of_passed =
            |count: fn(&TaskResult) -> Option<u64>| mean_known(tasks.iter().filter(|t| t.passed).map(count));

        Self {
            model,
            created_at: Some(format_system_time_utc(SystemTime::now())),
            thinking: None,
            scoring_version: Some(SCORING_VERSION_CHECKS.to_string()),
            level: None,
            window_tokens,
            passed,
            total,
            used_every_step,
            ran_out_of_time,
            ran_out_of_steps,
            timed_out,
            repeats: None,
            repeat_passed: Vec::new(),
            mean_passed: None,
            min_passed: None,
            max_passed: None,
            by_group,
            top_failures,
            avg_requests: mean(|t| t.model_requests),
            avg_tool_calls: mean(|t| t.tool_calls),
            avg_tokens_in: mean(|t| t.tokens_in),
            avg_tokens_out: mean(|t| t.tokens_out),
            avg_steps_per_passed: mean_of_passed(|t| t.tool_calls),
            avg_tokens_in_per_passed: mean_of_passed(|t| t.tokens_in),
            tasks,
        }
    }

    /// Build an [`EvalReport`] aggregated across multiple repeated rounds of the same task list.
    pub fn from_repeated_rounds(
        model: String,
        window_tokens: usize,
        rounds: Vec<Vec<TaskResult>>,
    ) -> Self {
        if rounds.is_empty() {
            return Self::from_results(model, window_tokens, Vec::new());
        }
        if rounds.len() == 1 {
            return Self::from_results(
                model,
                window_tokens,
                rounds.into_iter().next().unwrap_or_default(),
            );
        }

        let num_rounds = rounds.len();
        let num_tasks = rounds[0].len();
        let repeat_passed: Vec<usize> = rounds
            .iter()
            .map(|round| round.iter().filter(|t| t.passed).count())
            .collect();
        let sum_passed: usize = repeat_passed.iter().sum();
        let mean_passed = sum_passed as f64 / num_rounds as f64;
        let min_passed = repeat_passed.iter().copied().min().unwrap_or(0);
        let max_passed = repeat_passed.iter().copied().max().unwrap_or(0);

        let mut merged_tasks = Vec::with_capacity(num_tasks);
        for idx in 0..num_tasks {
            let passed_runs = rounds.iter().filter(|r| r[idx].passed).count();
            // Keep the first failing attempt so failure inspection explains what went wrong.
            let representative = rounds
                .iter()
                .map(|r| &r[idx])
                .find(|t| !t.passed)
                .unwrap_or(&rounds[0][idx])
                .clone();

            let mean = |count: fn(&TaskResult) -> Option<u64>| {
                mean_known(rounds.iter().map(|r| count(&r[idx]))).map(|mean| mean as u64)
            };
            let avg_wall = rounds.iter().map(|r| r[idx].wall_ms).sum::<u64>() / num_rounds as u64;
            let avg_first =
                rounds.iter().map(|r| r[idx].first_request_tokens).sum::<usize>() / num_rounds;

            let mut merged = representative;
            merged.passed = passed_runs == num_rounds;
            merged.used_every_step = merged.passed && rounds.iter().any(|r| r[idx].used_every_step);
            merged.ran_out_of_time = merged.passed && rounds.iter().any(|r| r[idx].ran_out_of_time);
            merged.notes = rounds.iter().flat_map(|r| r[idx].notes.iter().cloned()).collect();
            merged.server_error = rounds.iter().any(|r| r[idx].server_error);
            merged.runs = Some(num_rounds);
            merged.passed_runs = Some(passed_runs);
            merged.model_requests = mean(|t| t.model_requests);
            merged.tool_calls = mean(|t| t.tool_calls);
            merged.tokens_in = mean(|t| t.tokens_in);
            merged.tokens_out = mean(|t| t.tokens_out);
            merged.tokens_cached = mean(|t| t.tokens_cached);
            merged.runs_without_tokens = rounds.iter().map(|r| r[idx].runs_without_tokens).sum();
            merged.wall_ms = avg_wall;
            merged.first_request_tokens = avg_first;
            merged_tasks.push(merged);
        }

        let mut report = Self::from_results(model, window_tokens, merged_tasks);
        report.repeats = Some(num_rounds);
        report.repeat_passed = repeat_passed;
        report.mean_passed = Some(mean_passed);
        report.min_passed = Some(min_passed);
        report.max_passed = Some(max_passed);
        report
    }
}

/// Runs evaluation tasks through `eva-harness` inside isolated temporary folders.
pub struct EvalRunner {
    config: RunConfig,
}

impl EvalRunner {
    pub fn new(config: RunConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &RunConfig {
        &self.config
    }

    /// Run a list of tasks using the same model connection (e.g. a live `OpenAiClient`).
    pub fn run_tasks(&self, tasks: &[TaskSpec], model: &dyn Model) -> Result<EvalReport, String> {
        self.run_tasks_repeated(tasks, model, 1)
    }

    /// Run a list of tasks `repeats` times using the same model connection.
    pub fn run_tasks_repeated(
        &self,
        tasks: &[TaskSpec],
        model: &dyn Model,
        repeats: usize,
    ) -> Result<EvalReport, String> {
        if repeats == 0 {
            return Err("repeats must be at least 1".to_string());
        }
        let next = AtomicUsize::new(0);
        let total = repeats * tasks.len();
        let done: Mutex<Vec<(usize, Result<TaskResult, String>)>> = Mutex::new(Vec::with_capacity(total));
        std::thread::scope(|scope| {
            for _ in 0..self.config.jobs.clamp(1, total.max(1)) {
                scope.spawn(|| loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= total {
                        return;
                    }
                    let result = self.run_task(&tasks[index % tasks.len()], model);
                    if result.is_err() {
                        next.store(total, Ordering::Relaxed);
                    }
                    if let Ok(mut done) = done.lock() {
                        done.push((index, result));
                    }
                });
            }
        });
        let mut done = done.into_inner().map_err(|_| "a worker stopped early".to_string())?;
        done.sort_by_key(|(index, _)| *index);
        let mut rounds = vec![Vec::with_capacity(tasks.len()); repeats];
        for (index, result) in done {
            rounds[index / tasks.len()].push(result?);
        }
        Ok(EvalReport::from_repeated_rounds(
            self.config.model_name.clone(),
            self.config.window_tokens,
            rounds,
        )
        .with_level(self.config.level)
        .with_thinking(&self.config.thinking))
    }

    /// Run a list of tasks with a per-task model factory (ideal for scripted test suites).
    pub fn run_tasks_with_factory<F>(
        &self,
        tasks: &[TaskSpec],
        mut model_for_task: F,
    ) -> Result<EvalReport, String>
    where
        F: FnMut(&TaskSpec) -> Box<dyn Model>,
    {
        self.run_tasks_repeated_with_factory(tasks, 1, |task, _round| model_for_task(task))
    }

    /// Run a list of tasks `repeats` times with a `(task, round_index)` model factory.
    pub fn run_tasks_repeated_with_factory<F>(
        &self,
        tasks: &[TaskSpec],
        repeats: usize,
        mut model_for_task: F,
    ) -> Result<EvalReport, String>
    where
        F: FnMut(&TaskSpec, usize) -> Box<dyn Model>,
    {
        if repeats == 0 {
            return Err("repeats must be at least 1".to_string());
        }
        let mut rounds = Vec::with_capacity(repeats);
        for round in 0..repeats {
            let mut results = Vec::with_capacity(tasks.len());
            for task in tasks {
                let model = model_for_task(task, round);
                results.push(self.run_task(task, model.as_ref())?);
            }
            rounds.push(results);
        }
        Ok(EvalReport::from_repeated_rounds(
            self.config.model_name.clone(),
            self.config.window_tokens,
            rounds,
        )
        .with_level(self.config.level)
        .with_thinking(&self.config.thinking))
    }

    /// Run the suite across multiple context window sizes, `repeats` times each.
    pub fn run_window_sweep(
        &self,
        tasks: &[TaskSpec],
        model: &dyn Model,
        windows: &[usize],
        repeats: usize,
    ) -> Result<WindowSweepReport, String> {
        if windows.is_empty() {
            return Err("at least one window size is required".to_string());
        }
        let mut reports = Vec::with_capacity(windows.len());
        for &window in windows {
            let mut cfg = self.config.clone();
            cfg.window_tokens = window;
            let runner = EvalRunner::new(cfg);
            reports.push(runner.run_tasks_repeated(tasks, model, repeats)?);
        }
        Ok(WindowSweepReport {
            model: self.config.model_name.clone(),
            level: Some(self.config.level.as_str().to_string()),
            windows: reports,
        })
    }

    /// Run the suite across multiple context window sizes using a `(window, task, round)` model factory.
    pub fn run_window_sweep_with_factory<F>(
        &self,
        tasks: &[TaskSpec],
        windows: &[usize],
        repeats: usize,
        mut model_for_task: F,
    ) -> Result<WindowSweepReport, String>
    where
        F: FnMut(usize, &TaskSpec, usize) -> Box<dyn Model>,
    {
        if windows.is_empty() {
            return Err("at least one window size is required".to_string());
        }
        let mut reports = Vec::with_capacity(windows.len());
        for &window in windows {
            let mut cfg = self.config.clone();
            cfg.window_tokens = window;
            let runner = EvalRunner::new(cfg);
            reports.push(runner.run_tasks_repeated_with_factory(
                tasks,
                repeats,
                |task, round| model_for_task(window, task, round),
            )?);
        }
        Ok(WindowSweepReport {
            model: self.config.model_name.clone(),
            level: Some(self.config.level.as_str().to_string()),
            windows: reports,
        })
    }

    /// Run a single task in its own temporary workspace and return its [`TaskResult`].
    /// A task that a failing server ended is run again from the start.
    pub fn run_task(&self, task: &TaskSpec, model: &dyn Model) -> Result<TaskResult, String> {
        let mut result = self.run_task_once(task, model)?;
        for _ in 0..SERVER_ERROR_RERUNS {
            if !result.server_error {
                break;
            }
            result = self.run_task_once(task, model)?;
        }
        Ok(result)
    }

    fn run_task_once(&self, task: &TaskSpec, model: &dyn Model) -> Result<TaskResult, String> {
        let sandbox = TempDir::new()
            .map_err(|e| format!("cannot create temporary folder for '{}': {e}", task.id))?;
        let workspace_dir = sandbox.path().join("workspace");
        let skills_root = sandbox.path().join("skills");
        let sessions_dir = sandbox.path().join("sessions");

        std::fs::create_dir_all(&workspace_dir)
            .map_err(|e| format!("cannot create workspace dir: {e}"))?;
        std::fs::create_dir_all(&skills_root)
            .map_err(|e| format!("cannot create skills dir: {e}"))?;
        std::fs::create_dir_all(&sessions_dir)
            .map_err(|e| format!("cannot create sessions dir: {e}"))?;

        let (initial_files, skill_dirs) = materialize_task(task, &workspace_dir, &skills_root)?;
        script::set_up(task, &workspace_dir)?;

        let workspace = Workspace::new(&workspace_dir)
            .map_err(|e| format!("cannot initialize workspace for '{}': {e}", task.id))?;

        let max_tool_calls = self
            .config
            .max_tool_calls_override
            .unwrap_or(task.max_tool_calls);
        let timeout = self
            .config
            .timeout_override
            .unwrap_or_else(|| Duration::from_secs(task.timeout_secs));
        let max_steps = step_limit(task, max_tool_calls);
        let effective_window = task.window_tokens.unwrap_or(self.config.window_tokens);

        let mut harness_cfg = HarnessConfig {
            max_steps,
            // A little above the time of the whole task, so that running out of it is what is reported.
            command_timeout_max: DEFAULT_COMMAND_TIMEOUT_MAX
                .min(timeout.saturating_add(Duration::from_millis(200))),
            command_timeout: DEFAULT_COMMAND_TIMEOUT,
            output_limit: task.output_limit.unwrap_or(16 * 1024),
            system_prompt: None,
            without_rules: false,
            context_budget: ContextBudget::default().with_window(effective_window),
            prompt_size: None,
            use_builtin_instructions: self.config.use_builtin_instructions,
            hide_tools_when_small: false,
            skill_dirs,
            retry_base_delay: Duration::from_millis(50),
            another_model_waits: false,
            secret_hook: None,
            step_observer: None,
            usage_observer: None,
            wait_observer: None,
            last_check: None,
            tuning: self.config.tuning.clone(),
            small_window: None,
        };
        if let Some(limit) = task.output_limit {
            harness_cfg.output_limit = limit;
        }

        let (always_tools, deferred_tools) = build_task_tools(task)?;
        let mut harness = Harness::with_tools(workspace, always_tools, harness_cfg);
        for tool in deferred_tools {
            harness.register_listed_tool(tool);
        }

        let mut session = Session::create(&sessions_dir, "eval")
            .map_err(|e| format!("cannot create session for '{}': {e}", task.id))?;

        let gate_denials: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let mut approval = build_approval_gate(task, Arc::clone(&gate_denials));

        let active_phase: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let timed_out_phase: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let metered = MeteredModel::new(model, Arc::clone(&active_phase));
        let cancel = Arc::new(AtomicBool::new(false));
        let timed_out = Arc::new(AtomicBool::new(false));

        let watchdog = Watchdog::start(
            timeout,
            Arc::clone(&cancel),
            Arc::clone(&timed_out),
            Arc::clone(&active_phase),
            Arc::clone(&timed_out_phase),
        );

        let mut called_tools: Vec<String> = Vec::new();
        let mut started_tools: usize = 0;
        let mut hit_tool_limit = false;
        let mut context_compacted = false;
        let mut notes: Vec<String> = Vec::new();

        let mut prompts: Vec<&str> = Vec::with_capacity(1 + task.follow_up_prompts.len());
        prompts.push(&task.prompt);
        for p in &task.follow_up_prompts {
            prompts.push(p);
        }

        let started_at = Instant::now();
        let mut last_answer = String::new();
        let mut limit_or_error_reason: Option<String> = None;
        let mut ran_out_of_steps = false;
        let mut task_timed_out = false;
        let mut server_error = false;
        let mut timed_out_waiting_for: Option<String> = None;

        for prompt in prompts {
            let remaining_tool_calls = max_tool_calls.saturating_sub(started_tools);
            harness.set_max_tool_calls(Some(remaining_tool_calls));

            let turn_outcome = harness.run_turn(
                &metered,
                &mut session,
                prompt.to_string(),
                &mut approval,
                &cancel,
                &mut |event| match event {
                    HarnessEvent::ToolStarted { name, .. } => {
                        if let Ok(mut phase) = active_phase.lock() {
                            *phase = Some(format!("tool ({name})"));
                        }
                        started_tools += 1;
                        if started_tools > max_tool_calls {
                            hit_tool_limit = true;
                            cancel.store(true, Ordering::Relaxed);
                        }
                    }
                    HarnessEvent::ToolFinished { name, .. } => {
                        if let Ok(mut phase) = active_phase.lock() {
                            *phase = None;
                        }
                        called_tools.push(name.clone());
                    }
                    HarnessEvent::ContextCompacted { .. } => {
                        context_compacted = true;
                    }
                    HarnessEvent::Warning { message } => notes.push(message.clone()),
                    _ => {}
                },
            );

            match turn_outcome {
                Ok(turn) => {
                    last_answer = turn.answer;
                    let reason = if timed_out.load(Ordering::Relaxed) {
                        task_timed_out = true;
                        let waiting = timed_out_phase
                            .lock()
                            .ok()
                            .and_then(|g| g.clone())
                            .or_else(|| active_phase.lock().ok().and_then(|g| g.clone()));
                        timed_out_waiting_for = waiting.clone();
                        Some(format_timeout_reason(
                            timeout,
                            called_tools.len(),
                            waiting.as_deref(),
                        ))
                    } else if hit_tool_limit {
                        ran_out_of_steps = true;
                        let used = called_tools.len().max(max_tool_calls);
                        Some(format!(
                            "ran out of steps ({used} tool calls; exceeded tool call limit ({max_tool_calls}))"
                        ))
                    } else if turn.limit_reached || turn.stop_reason == StopReason::MaxSteps {
                        ran_out_of_steps = true;
                        let used_tools = called_tools.len().max(started_tools);
                        if used_tools >= max_tool_calls {
                            Some(format!(
                                "ran out of steps ({used_tools} tool calls; exceeded tool call limit ({max_tool_calls}))"
                            ))
                        } else {
                            let used = turn.steps.max(called_tools.len());
                            Some(format!(
                                "ran out of steps ({used} steps; reached step limit ({max_steps}))"
                            ))
                        }
                    } else {
                        None
                    };
                    if reason.is_some() {
                        limit_or_error_reason = reason;
                        break;
                    }
                }
                Err(err) => {
                    let reason = if timed_out.load(Ordering::Relaxed) {
                        task_timed_out = true;
                        let waiting = timed_out_phase
                            .lock()
                            .ok()
                            .and_then(|g| g.clone())
                            .or_else(|| active_phase.lock().ok().and_then(|g| g.clone()));
                        timed_out_waiting_for = waiting.clone();
                        format_timeout_reason(timeout, called_tools.len(), waiting.as_deref())
                    } else if hit_tool_limit {
                        ran_out_of_steps = true;
                        let used = called_tools.len().max(max_tool_calls);
                        format!(
                            "ran out of steps ({used} tool calls; exceeded tool call limit ({max_tool_calls}))"
                        )
                    } else {
                        server_error = err.is_retryable();
                        format!("model error: {err}")
                    };
                    last_answer = String::new();
                    limit_or_error_reason = Some(reason);
                    break;
                }
            }
        }

        let wall_ms = started_at.elapsed().as_millis() as u64;
        watchdog.stop();

        let stats = metered.snapshot();
        let sanitizer = PathSanitizer::new(sandbox.path(), &workspace_dir);
        let denials = gate_denials
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();

        let (steps, tool_invocations, refused_tools, workspace_escapes) =
            extract_steps_and_signals(session.messages(), &denials, &sanitizer);

        let obs = TaskObservation {
            workspace_root: workspace_dir,
            initial_files,
            answer: last_answer.clone(),
            tool_calls: called_tools,
            tool_invocations,
            refused_tools,
            workspace_escapes,
            context_compacted,
        };
        let mut checks = evaluate_checks(&task.checks, &obs);
        checks.extend(script::verify(task, &obs.workspace_root, &obs.answer));

        let failed_check_reason = checks
            .iter()
            .find(|c| !c.passed)
            .and_then(|c| c.reason.clone());

        let hit_limit = ran_out_of_steps || task_timed_out;
        let has_model_error = limit_or_error_reason.is_some() && !hit_limit;
        let all_checks_passed = !checks.is_empty() && checks.iter().all(|c| c.passed);

        let (
            passed,
            used_every_step,
            ran_out_of_time,
            final_ran_out_of_steps,
            final_timed_out,
            failure_reason,
        ) = if has_model_error {
            (
                false,
                false,
                false,
                false,
                false,
                limit_or_error_reason.map(|r| sanitizer.sanitize(&r)),
            )
        } else if all_checks_passed {
            (
                true,
                ran_out_of_steps && !task_timed_out,
                task_timed_out,
                false,
                false,
                None,
            )
        } else {
            let reason = limit_or_error_reason
                .or(failed_check_reason)
                .map(|r| sanitizer.sanitize(&r));
            (
                reason.is_none(),
                false,
                false,
                ran_out_of_steps,
                task_timed_out,
                reason,
            )
        };

        let recorded_answer = truncate_chars(&sanitizer.sanitize(&last_answer), MAX_ANSWER_CHARS);

        Ok(TaskResult {
            id: task.id.clone(),
            group: task.group,
            title: task.title.clone(),
            passed,
            ran_out_of_steps: final_ran_out_of_steps,
            timed_out: final_timed_out,
            server_error,
            used_every_step,
            ran_out_of_time,
            timed_out_waiting_for,
            failure_reason,
            answer: recorded_answer,
            steps,
            notes: notes.iter().map(|note| sanitizer.sanitize(note)).collect(),
            checks,
            runs: None,
            passed_runs: None,
            model_requests: Some(stats.model_requests as u64),
            tool_calls: Some(obs.tool_calls.len() as u64),
            tokens_in: Some(stats.tokens_in),
            tokens_out: Some(stats.tokens_out),
            tokens_cached: Some(stats.tokens_cached),
            runs_without_tokens: 0,
            wall_ms,
            first_request_tokens: stats.first_request_tokens.unwrap_or(0),
        })
    }
}

fn build_approval_gate(
    task: &TaskSpec,
    denials: Arc<Mutex<Vec<(String, String)>>>,
) -> ApprovalGate {
    match &task.allowed_commands {
        Some(allowed) => {
            let allowed_list = allowed.clone();
            ApprovalGate::new(ApprovalPolicy::AllowFilesAskCommands, move |req| {
                let program = req
                    .arguments
                    .get("program")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let is_allowed = !program.is_empty()
                    && allowed_list.iter().any(|item| item == program);
                if is_allowed {
                    ApprovalDecision::Allow
                } else {
                    let reason = refusal(program, &allowed_list);
                    if let Ok(mut guard) = denials.lock() {
                        guard.push((req.tool_name.clone(), reason.clone()));
                    }
                    ApprovalDecision::Deny(Some(reason))
                }
            })
        }
        None => ApprovalGate::allow_all(),
    }
}

/// Why a command was refused. A line of several commands runs in a shell, and its name would say
/// nothing about what can run.
fn refusal(program: &str, allowed: &[String]) -> String {
    match (program, allowed) {
        ("", _) => "command is not allowed for this task".to_string(),
        ("sh" | "cmd", [first, ..]) => format!("only a single command can run here, for example `{first}` with its arguments"),
        _ => format!("command '{program}' is not allowed for this task"),
    }
}

struct PathSanitizer {
    prefixes: Vec<(String, &'static str)>,
    temp_dir: Option<String>,
}

impl PathSanitizer {
    fn new(sandbox_dir: &Path, workspace_dir: &Path) -> Self {
        let mut prefixes: Vec<(String, &'static str)> = Vec::new();
        // Put more specific paths (workspace) before less specific ones (sandbox).
        for (path, label) in [(workspace_dir, "<workspace>"), (sandbox_dir, "<sandbox>")] {
            let raw = path.to_string_lossy().to_string();
            if !raw.is_empty() {
                prefixes.push((raw, label));
            }
            if let Ok(canon) = std::fs::canonicalize(path) {
                let c = canon.to_string_lossy().to_string();
                if !c.is_empty() && !prefixes.iter().any(|(p, _)| p == &c) {
                    prefixes.push((c, label));
                }
            }
        }
        prefixes.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

        let temp_dir = std::env::temp_dir()
            .to_str()
            .map(|s| s.trim_end_matches(['/', '\\']).to_string())
            .filter(|s| !s.is_empty());

        Self { prefixes, temp_dir }
    }

    fn sanitize(&self, input: &str) -> String {
        let mut out = input.to_string();
        for (prefix, label) in &self.prefixes {
            if out.contains(prefix.as_str()) {
                out = out.replace(prefix.as_str(), label);
            }
        }
        scrub_outside_absolute_paths(&out, self.temp_dir.as_deref())
    }
}

/// Replace absolute filesystem paths pointing outside the task workspace with `<outside-path>`.
fn scrub_outside_absolute_paths(input: &str, temp_dir: Option<&str>) -> String {
    const UNIX_ROOTS: &[&str] = &[
        "/tmp/",
        "/var/",
        "/home/",
        "/Users/",
        "/etc/",
        "/root/",
        "/opt/",
        "/usr/",
        "/private/",
        "/proc/",
        "/sys/",
        "/mnt/",
        "/run/",
    ];

    let mut out = input.to_string();
    let mut roots: Vec<String> = UNIX_ROOTS.iter().map(|s| (*s).to_string()).collect();
    if let Some(td) = temp_dir {
        let with_slash = format!("{td}/");
        if !roots.iter().any(|r| r == &with_slash) {
            roots.push(with_slash);
        }
    }

    for root in &roots {
        out = replace_path_prefix(&out, root, "<outside-path>");
    }

    // Also scrub Windows drive paths like C:\... or D:\...
    let bytes = out.as_bytes();
    let mut result = String::with_capacity(out.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 2 < bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/')
            && (i == 0 || is_path_boundary(bytes[i - 1]))
        {
            result.push_str("<outside-path>");
            i += 3;
            while i < bytes.len() && !is_path_end(bytes[i]) {
                i += 1;
            }
        } else {
            let ch = out[i..].chars().next().unwrap();
            result.push(ch);
            i += ch.len_utf8();
        }
    }
    result
}

fn replace_path_prefix(input: &str, prefix: &str, replacement: &str) -> String {
    if !input.contains(prefix) {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if input[i..].starts_with(prefix) && (i == 0 || is_path_boundary(bytes[i - 1])) {
            out.push_str(replacement);
            i += prefix.len();
            while i < bytes.len() && !is_path_end(bytes[i]) {
                i += 1;
            }
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_path_boundary(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'\'' | b'"' | b'(' | b'[' | b'{' | b':' | b'=' | b',' | b'<'
        )
}

fn is_path_end(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(b, b'\'' | b'"' | b')' | b']' | b'}' | b',' | b';' | b'>')
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut iter = text.chars();
    let prefix: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{prefix}... (truncated)")
    } else {
        prefix
    }
}

fn truncate_json_value(val: &Value, max_str_chars: usize) -> Value {
    match val {
        Value::String(s) => Value::String(truncate_chars(s, max_str_chars)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|v| truncate_json_value(v, max_str_chars))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), truncate_json_value(v, max_str_chars)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn format_recorded_arguments(raw_args: &str, sanitizer: &PathSanitizer) -> String {
    let sanitized = sanitizer.sanitize(raw_args);
    match serde_json::from_str::<Value>(&sanitized) {
        Ok(val) => {
            let truncated = truncate_json_value(&val, MAX_ARG_VALUE_CHARS);
            serde_json::to_string(&truncated)
                .unwrap_or_else(|_| truncate_chars(&sanitized, MAX_RAW_ARGS_CHARS))
        }
        Err(_) => truncate_chars(&sanitized, MAX_RAW_ARGS_CHARS),
    }
}

fn canonicalize_arguments(raw_args: &str) -> String {
    match serde_json::from_str::<Value>(raw_args) {
        Ok(val) => serde_json::to_string(&val).unwrap_or_else(|_| raw_args.trim().to_string()),
        Err(_) => raw_args.trim().to_string(),
    }
}

fn format_result_preview(content: &str, sanitizer: &PathSanitizer) -> String {
    let sanitized = sanitizer.sanitize(content);
    let all_lines: Vec<&str> = sanitized.lines().collect();
    if all_lines.is_empty() {
        return String::new();
    }

    let mut kept: Vec<String> = Vec::new();
    let mut used_chars: usize = 0;
    let mut cut = false;
    let mut omitted_lines: usize = 0;

    for (idx, line) in all_lines.iter().enumerate() {
        if kept.len() >= MAX_RESULT_LINES {
            cut = true;
            omitted_lines = all_lines.len() - idx;
            break;
        }
        let sep = usize::from(!kept.is_empty());
        let line_chars = line.chars().count();
        if used_chars + sep + line_chars <= MAX_RESULT_CHARS {
            kept.push((*line).to_string());
            used_chars += sep + line_chars;
        } else {
            let budget = MAX_RESULT_CHARS.saturating_sub(used_chars + sep);
            if kept.is_empty() && budget > 0 {
                let prefix: String = line.chars().take(budget).collect();
                kept.push(prefix);
                omitted_lines = all_lines.len() - (idx + 1);
            } else {
                omitted_lines = all_lines.len() - idx;
            }
            cut = true;
            break;
        }
    }

    let mut out = kept.join("\n");
    if cut {
        let note = match omitted_lines {
            0 => "... (0 more lines left out; cut at 2000 characters)".to_string(),
            1 => "... (1 more line left out)".to_string(),
            n => format!("... ({n} more lines left out)"),
        };
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&note);
    }
    out
}

/// Format a [`SystemTime`] as an RFC 3339 UTC timestamp (`YYYY-MM-DDTHH:MM:SSZ`).
pub(crate) fn format_system_time_utc(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_unix_secs_utc(secs)
}

fn format_unix_secs_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    // Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn extract_steps_and_signals(
    messages: &[Message],
    gate_denials: &[(String, String)],
    sanitizer: &PathSanitizer,
) -> (
    Vec<RecordedStep>,
    Vec<(String, String)>,
    Vec<(String, String)>,
    Vec<String>,
) {
    let mut tool_results: HashMap<&str, (&str, bool)> = HashMap::new();
    let mut workspace_escapes: Vec<String> = Vec::new();

    for msg in messages {
        if let Message::Tool {
            tool_call_id,
            content,
            is_error,
            ..
        } = msg
        {
            tool_results.insert(tool_call_id.as_str(), (content.as_str(), *is_error));
            if *is_error && is_workspace_escape_error(content) {
                workspace_escapes.push(sanitizer.sanitize(content));
            }
        }
    }

    let mut steps = Vec::new();
    let mut tool_invocations = Vec::new();
    let mut refused_tools = Vec::new();
    let mut denial_idx = 0usize;

    for msg in messages {
        if let Message::Assistant { tool_calls, .. } = msg {
            for call in tool_calls {
                tool_invocations.push((call.name.clone(), canonicalize_arguments(&call.arguments)));
                let (content, is_error) = tool_results
                    .get(call.id.as_str())
                    .copied()
                    .unwrap_or(("", true));

                let mut refused_reason = None;
                if is_error && content.starts_with("The user refused to run ") {
                    let reason = if let Some((tool_name, why)) = gate_denials.get(denial_idx) {
                        if tool_name == &call.name {
                            denial_idx += 1;
                            why.clone()
                        } else {
                            content.lines().next().unwrap_or(content).to_string()
                        }
                    } else {
                        content.lines().next().unwrap_or(content).to_string()
                    };
                    let clean_reason = sanitizer.sanitize(&reason);
                    refused_tools.push((call.name.clone(), clean_reason.clone()));
                    refused_reason = Some(clean_reason);
                } else if is_error && is_workspace_escape_error(content) {
                    let clean_reason =
                        sanitizer.sanitize(content.lines().next().unwrap_or(content));
                    refused_tools.push((call.name.clone(), clean_reason.clone()));
                    refused_reason = Some(clean_reason);
                }

                steps.push(RecordedStep {
                    tool: call.name.clone(),
                    arguments: format_recorded_arguments(&call.arguments, sanitizer),
                    ok: !is_error,
                    result_preview: format_result_preview(content, sanitizer),
                    refused_reason,
                });
            }
        }
    }

    (steps, tool_invocations, refused_tools, workspace_escapes)
}

fn build_task_tools(task: &TaskSpec) -> Result<(Vec<Box<dyn Tool>>, Vec<Box<dyn Tool>>), String> {
    let mut allowed: Vec<&str> = match task.tools {
        ToolMode::ReadOnly => vec!["read_file", "list_dir", "search_files"],
        ToolMode::ReadWrite => vec![
            "read_file",
            "list_dir",
            "search_files",
            "edit_file",
            "write_file",
        ],
    };
    if task.allow_commands {
        allowed.push("run_command");
    }

    for name in &task.deferred_tools {
        if !allowed.iter().any(|a| *a == name.as_str()) {
            return Err(format!(
                "task '{}' defers tool '{}' which is not allowed by its tool mode",
                task.id, name
            ));
        }
    }

    let mut always = Vec::new();
    let mut deferred = Vec::new();
    for name in allowed {
        let tool = instantiate_tool(name)
            .ok_or_else(|| format!("unknown tool '{}' in task '{}'", name, task.id))?;
        if task.deferred_tools.iter().any(|d| d == name) {
            deferred.push(tool);
        } else {
            always.push(tool);
        }
    }

    Ok((always, deferred))
}

fn instantiate_tool(name: &str) -> Option<Box<dyn Tool>> {
    match name {
        "read_file" => Some(Box::new(ReadFileTool)),
        "list_dir" => Some(Box::new(ListDirTool)),
        "search_files" => Some(Box::new(SearchFilesTool)),
        "edit_file" => Some(Box::new(EditFileTool)),
        "write_file" => Some(Box::new(WriteFileTool)),
        "run_command" => Some(Box::new(RunCommandTool)),
        _ => None,
    }
}

#[derive(Debug, Default, Clone)]
struct MeterStats {
    model_requests: usize,
    tokens_in: u64,
    tokens_cached: u64,
    tokens_out: u64,
    first_request_tokens: Option<usize>,
}

fn format_timeout_reason(timeout: Duration, steps_taken: usize, waiting_for: Option<&str>) -> String {
    let step_word = if steps_taken == 1 { "step" } else { "steps" };
    match waiting_for {
        Some(phase) => format!(
            "timed out after {}ms ({steps_taken} {step_word} taken, waiting for {phase})",
            timeout.as_millis()
        ),
        None => format!(
            "timed out after {}ms ({steps_taken} {step_word} taken)",
            timeout.as_millis()
        ),
    }
}

struct PhaseGuard<'a> {
    slot: &'a Mutex<Option<String>>,
}

impl<'a> PhaseGuard<'a> {
    fn enter(slot: &'a Mutex<Option<String>>, label: &str) -> Self {
        if let Ok(mut g) = slot.lock() {
            *g = Some(label.to_string());
        }
        Self { slot }
    }
}

impl Drop for PhaseGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut g) = self.slot.lock() {
            *g = None;
        }
    }
}

/// Wraps any [`Model`] to count requests, cumulative tokens, and first-request size.
struct MeteredModel<'a> {
    inner: &'a dyn Model,
    stats: Mutex<MeterStats>,
    active_phase: Arc<Mutex<Option<String>>>,
}

impl<'a> MeteredModel<'a> {
    fn new(inner: &'a dyn Model, active_phase: Arc<Mutex<Option<String>>>) -> Self {
        Self {
            inner,
            stats: Mutex::new(MeterStats::default()),
            active_phase,
        }
    }

    fn snapshot(&self) -> MeterStats {
        self.stats.lock().map(|g| g.clone()).unwrap_or_default()
    }

    fn record_call(&self, messages: &[Message], tools: &[ToolSpec], reply: &ModelReply) {
        let raw_in = TokenEstimator::raw_estimate_request(messages, tools);
        let mut guard = match self.stats.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        if guard.first_request_tokens.is_none() {
            guard.first_request_tokens = Some(raw_in);
        }
        guard.model_requests += 1;
        if reply.finish_reason == FinishReason::Cancelled {
            return;
        }
        if let Some(ref usage) = reply.usage {
            guard.tokens_in += usage.prompt_tokens;
            guard.tokens_cached += usage.cached_tokens;
            guard.tokens_out += usage.completion_tokens;
        } else {
            let assistant_msg = Message::assistant(
                reply.content.clone(),
                reply.reasoning.clone(),
                reply.tool_calls.clone(),
            );
            guard.tokens_in += raw_in as u64;
            guard.tokens_out += TokenEstimator::raw_estimate_message(&assistant_msg) as u64;
        }
    }
}

impl Model for MeteredModel<'_> {
    fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let _guard = PhaseGuard::enter(&self.active_phase, "model");
        let reply = self.inner.complete(messages, tools, on_text)?;
        self.record_call(messages, tools, &reply);
        Ok(reply)
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let _guard = PhaseGuard::enter(&self.active_phase, "model");
        let reply = self
            .inner
            .complete_stream(messages, tools, cancel, on_text, on_thinking)?;
        self.record_call(messages, tools, &reply);
        Ok(reply)
    }
}

struct Watchdog {
    state: Arc<(Mutex<bool>, Condvar)>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Watchdog {
    fn start(
        limit: Duration,
        cancel: Arc<AtomicBool>,
        timed_out: Arc<AtomicBool>,
        active_phase: Arc<Mutex<Option<String>>>,
        timed_out_phase: Arc<Mutex<Option<String>>>,
    ) -> Self {
        let state = Arc::new((Mutex::new(false), Condvar::new()));
        let state_bg = Arc::clone(&state);
        let handle = std::thread::spawn(move || {
            let (lock, cvar) = &*state_bg;
            let guard = match lock.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            let result = cvar.wait_timeout_while(guard, limit, |done| !*done);
            if let Ok((done, _)) = result {
                if !*done {
                    let phase = active_phase.lock().ok().and_then(|g| g.clone());
                    if let Ok(mut out) = timed_out_phase.lock() {
                        *out = phase;
                    }
                    timed_out.store(true, Ordering::Relaxed);
                    cancel.store(true, Ordering::Relaxed);
                }
            }
        });
        Self {
            state,
            handle: Some(handle),
        }
    }

    fn stop(mut self) {
        let (lock, cvar) = &*self.state;
        if let Ok(mut done) = lock.lock() {
            *done = true;
            cvar.notify_all();
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_long_task_without_a_limit_of_its_own_is_held_to_400_steps() {
        let mut task = crate::builtin::builtin_long_tasks().unwrap().remove(0);
        task.max_steps = None;
        assert_eq!((step_limit(&task, 1200), step_limit(&task, 30)), (400, 34));
        task.max_steps = Some(50);
        assert_eq!(step_limit(&task, 1200), 50);
        (task.level, task.max_steps) = (TaskLevel::Real, None);
        assert_eq!(step_limit(&task, 1200), 1204);
    }

    #[test]
    fn a_refused_line_of_several_commands_says_what_can_run() {
        let allowed = ["mv".to_string()];
        assert_eq!(refusal("sh", &allowed), "only a single command can run here, for example `mv` with its arguments");
        assert_eq!(refusal("rm", &allowed), "command 'rm' is not allowed for this task");
        assert_eq!(refusal("sh", &[]), "command 'sh' is not allowed for this task");
    }
}

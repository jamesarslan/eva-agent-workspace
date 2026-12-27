//! Side-by-side comparison of two saved evaluation reports.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::chance::SignTest;
use crate::report::per_solved;
use crate::runner::{EvalReport, SolvedCost, TaskResult};

/// Outcome change for one task between baseline `A` and candidate `B`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskChange {
    Improved,
    Regressed,
    StillPass,
    StillFail,
    AddedPass,
    AddedFail,
    Removed,
}

/// Spread-aware verdict for one task between two reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskVerdict {
    Better,
    Worse,
    NoClearChange,
}

impl TaskVerdict {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskVerdict::Better => "better",
            TaskVerdict::Worse => "worse",
            TaskVerdict::NoClearChange => "no clear change",
        }
    }
}

/// Task-level comparison row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDiff {
    pub id: String,
    pub change: TaskChange,
    pub verdict: TaskVerdict,
    pub before_passed_runs: usize,
    pub before_runs: usize,
    pub after_passed_runs: usize,
    pub after_runs: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spread_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_steps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_steps: Option<u64>,
    /// Tokens in and out of one run, the mean when there were several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_ms: Option<u64>,
}

impl TaskDiff {
    fn new(
        before: Option<&TaskResult>,
        after: Option<&TaskResult>,
        change: TaskChange,
        verdict: TaskVerdict,
        spread_note: Option<String>,
    ) -> Self {
        Self {
            id: before.or(after).map(|t| t.id.clone()).unwrap_or_default(),
            change,
            verdict,
            before_passed_runs: before.map_or(0, TaskResult::passed_runs_count),
            before_runs: before.map_or(0, TaskResult::runs_count),
            after_passed_runs: after.map_or(0, TaskResult::passed_runs_count),
            after_runs: after.map_or(0, TaskResult::runs_count),
            spread_note,
            before_reason: before.and_then(|t| t.failure_reason.clone()),
            after_reason: after.and_then(|t| t.failure_reason.clone()),
            before_steps: before.and_then(|t| t.tool_calls),
            after_steps: after.and_then(|t| t.tool_calls),
            before_tokens: before.and_then(TaskResult::tokens),
            after_tokens: after.and_then(TaskResult::tokens),
            before_ms: before.map(|t| t.wall_ms),
            after_ms: after.map(|t| t.wall_ms),
        }
    }
}

/// The tasks that both reports hold, and whether their differences are larger than chance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SharedTasks {
    pub tasks: usize,
    /// Runs that solved their task.
    pub before_solved_runs: usize,
    pub after_solved_runs: usize,
    /// What a solved task cost, with the tokens of failed tries. `None` when it is not known.
    pub before_cost: Option<SolvedCost>,
    pub after_cost: Option<SolvedCost>,
    /// Mean seconds of one run.
    pub before_seconds: f64,
    pub after_seconds: f64,
    /// Tasks that were solved more often or less often.
    pub solved: SignTest,
    /// Tokens and time in the tasks that both solved every time. Less is better.
    pub tokens: SignTest,
    pub seconds: SignTest,
}

impl SharedTasks {
    fn new(pairs: &[(&TaskResult, &TaskResult)]) -> Option<Self> {
        if pairs.is_empty() {
            return None;
        }
        let seconds = |total_ms: u64| total_ms as f64 / 1000.0 / pairs.len() as f64;
        let solved_by_both = || pairs.iter().filter(|(a, b)| a.passed && b.passed);
        Some(Self {
            tasks: pairs.len(),
            before_solved_runs: pairs.iter().map(|(a, _)| a.passed_runs_count()).sum(),
            after_solved_runs: pairs.iter().map(|(_, b)| b.passed_runs_count()).sum(),
            before_cost: SolvedCost::of(pairs.iter().map(|(a, _)| *a)),
            after_cost: SolvedCost::of(pairs.iter().map(|(_, b)| *b)),
            before_seconds: seconds(pairs.iter().map(|(a, _)| a.wall_ms).sum()),
            after_seconds: seconds(pairs.iter().map(|(_, b)| b.wall_ms).sum()),
            solved: SignTest::of(pairs.iter().map(|(a, b)| solved_more_often(a, b))),
            tokens: SignTest::of(solved_by_both().filter_map(|(a, b)| Some(a.tokens()?.cmp(&b.tokens()?)))),
            seconds: SignTest::of(solved_by_both().map(|(a, b)| a.wall_ms.cmp(&b.wall_ms))),
        })
    }
}

/// `Greater` when `after` passed a larger share of its runs than `before`.
fn solved_more_often(before: &TaskResult, after: &TaskResult) -> Ordering {
    let after_share = after.passed_runs_count() * before.runs_count();
    after_share.cmp(&(before.passed_runs_count() * after.runs_count()))
}

/// Complete comparison between two saved [`EvalReport`]s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComparisonReport {
    pub before_model: String,
    pub after_model: String,
    pub before_level: String,
    pub after_level: String,
    pub before_passed: usize,
    pub before_total: usize,
    pub after_passed: usize,
    pub after_total: usize,
    pub before_repeats: usize,
    pub after_repeats: usize,
    /// True when both reports only ran each task once (spread cannot be estimated).
    pub single_run_warning: bool,
    /// True when the two reports were counted with different pass/fail rules.
    #[serde(default)]
    pub scoring_mismatch: bool,
    pub improved: Vec<TaskDiff>,
    pub regressed: Vec<TaskDiff>,
    pub unchanged: Vec<TaskDiff>,
    pub added_or_removed: Vec<TaskDiff>,
    /// The next four are `None` when one of the reports does not know the number.
    pub delta_avg_requests: Option<f64>,
    pub delta_avg_tool_calls: Option<f64>,
    pub delta_avg_tokens_in: Option<f64>,
    pub delta_avg_tokens_out: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_avg_steps_per_passed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_avg_steps_per_passed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_avg_steps_per_passed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_avg_tokens_in_per_passed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_avg_tokens_in_per_passed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta_avg_tokens_in_per_passed: Option<f64>,
    /// `None` when the reports have no task in common.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedTasks>,
}

/// Compare baseline report `before` against candidate report `after`, refusing mixed levels unless `force` is true.
pub fn compare_reports_checked(
    before: &EvalReport,
    after: &EvalReport,
    force: bool,
) -> Result<ComparisonReport, String> {
    let before_level = before.level_label();
    let after_level = after.level_label();
    if !force && before_level != after_level {
        return Err(format!(
            "refusing to compare reports of different levels ('{before_level}' vs '{after_level}'): pass --force to compare anyway"
        ));
    }
    Ok(compare_reports(before, after))
}

/// Compare baseline report `before` against candidate report `after`.
pub fn compare_reports(before: &EvalReport, after: &EvalReport) -> ComparisonReport {
    let before_map: BTreeMap<&str, &TaskResult> =
        before.tasks.iter().map(|t| (t.id.as_str(), t)).collect();
    let after_map: BTreeMap<&str, &TaskResult> =
        after.tasks.iter().map(|t| (t.id.as_str(), t)).collect();

    let mut all_ids: BTreeSet<&str> = BTreeSet::new();
    all_ids.extend(before_map.keys().copied());
    all_ids.extend(after_map.keys().copied());

    let before_repeats = before.repeats.unwrap_or(1).max(1);
    let after_repeats = after.repeats.unwrap_or(1).max(1);
    let single_run_warning = before_repeats == 1 && after_repeats == 1;
    let scoring_mismatch = before.scoring_mode() != after.scoring_mode();

    let mut improved = Vec::new();
    let mut regressed = Vec::new();
    let mut unchanged = Vec::new();
    let mut added_or_removed = Vec::new();
    let mut shared = Vec::new();

    for id in all_ids {
        match (before_map.get(id), after_map.get(id)) {
            (Some(a), Some(b)) => {
                let n1 = a.runs_count();
                let k1 = a.passed_runs_count();
                let n2 = b.runs_count();
                let k2 = b.passed_runs_count();

                shared.push((*a, *b));
                if n1 == 1 && n2 == 1 {
                    let (list, change, verdict) = match (a.passed, b.passed) {
                        (false, true) => (&mut improved, TaskChange::Improved, TaskVerdict::Better),
                        (true, false) => (&mut regressed, TaskChange::Regressed, TaskVerdict::Worse),
                        (true, true) => (&mut unchanged, TaskChange::StillPass, TaskVerdict::NoClearChange),
                        (false, false) => (&mut unchanged, TaskChange::StillFail, TaskVerdict::NoClearChange),
                    };
                    list.push(TaskDiff::new(Some(a), Some(b), change, verdict, None));
                } else {
                    let (verdict, note) = evaluate_spread_verdict(k1, n1, k2, n2);
                    let (list, change) = match verdict {
                        TaskVerdict::Better => (&mut improved, TaskChange::Improved),
                        TaskVerdict::Worse => (&mut regressed, TaskChange::Regressed),
                        TaskVerdict::NoClearChange if k1 == n1 && k2 == n2 => {
                            (&mut unchanged, TaskChange::StillPass)
                        }
                        TaskVerdict::NoClearChange => (&mut unchanged, TaskChange::StillFail),
                    };
                    list.push(TaskDiff::new(Some(a), Some(b), change, verdict, Some(note)));
                }
            }
            (None, Some(b)) => {
                let change = if b.passed { TaskChange::AddedPass } else { TaskChange::AddedFail };
                added_or_removed.push(TaskDiff::new(None, Some(b), change, TaskVerdict::NoClearChange, None));
            }
            (Some(a), None) => added_or_removed.push(TaskDiff::new(
                Some(a),
                None,
                TaskChange::Removed,
                TaskVerdict::NoClearChange,
                None,
            )),
            (None, None) => {}
        }
    }

    let before_avg_steps_per_passed = before.steps_per_passed();
    let after_avg_steps_per_passed = after.steps_per_passed();
    let delta_avg_steps_per_passed = match (before_avg_steps_per_passed, after_avg_steps_per_passed)
    {
        (Some(a), Some(b)) => Some(b - a),
        _ => None,
    };

    let before_avg_tokens_in_per_passed = before.tokens_in_per_passed();
    let after_avg_tokens_in_per_passed = after.tokens_in_per_passed();
    let delta_avg_tokens_in_per_passed =
        match (before_avg_tokens_in_per_passed, after_avg_tokens_in_per_passed) {
            (Some(a), Some(b)) => Some(b - a),
            _ => None,
        };

    let delta = |a: Option<f64>, b: Option<f64>| Some(b? - a?);
    ComparisonReport {
        before_model: before.model.clone(),
        after_model: after.model.clone(),
        before_level: before.level_label().to_string(),
        after_level: after.level_label().to_string(),
        before_passed: before.passed,
        before_total: before.total,
        after_passed: after.passed,
        after_total: after.total,
        before_repeats,
        after_repeats,
        single_run_warning,
        scoring_mismatch,
        improved,
        regressed,
        unchanged,
        added_or_removed,
        delta_avg_requests: delta(before.avg_requests, after.avg_requests),
        delta_avg_tool_calls: delta(before.avg_tool_calls, after.avg_tool_calls),
        delta_avg_tokens_in: delta(before.avg_tokens_in, after.avg_tokens_in),
        delta_avg_tokens_out: delta(before.avg_tokens_out, after.avg_tokens_out),
        before_avg_steps_per_passed,
        after_avg_steps_per_passed,
        delta_avg_steps_per_passed,
        before_avg_tokens_in_per_passed,
        after_avg_tokens_in_per_passed,
        delta_avg_tokens_in_per_passed,
        shared: SharedTasks::new(&shared),
    }
}

/// Compare two binomial pass counts `(k1/n1)` and `(k2/n2)` against their combined standard error.
fn evaluate_spread_verdict(k1: usize, n1: usize, k2: usize, n2: usize) -> (TaskVerdict, String) {
    let p1 = k1 as f64 / n1.max(1) as f64;
    let p2 = k2 as f64 / n2.max(1) as f64;
    let delta = p2 - p1;
    let var1 = p1 * (1.0 - p1) / n1.max(1) as f64;
    let var2 = p2 * (1.0 - p2) / n2.max(1) as f64;
    let se = (var1 + var2).sqrt();
    let threshold = 1.96 * se;

    if delta > 0.0 && (se == 0.0 || delta > threshold) {
        (
            TaskVerdict::Better,
            format!("{k1} of {n1} -> {k2} of {n2}, larger than spread"),
        )
    } else if delta < 0.0 && (se == 0.0 || (-delta) > threshold) {
        (
            TaskVerdict::Worse,
            format!("{k1} of {n1} -> {k2} of {n2}, larger than spread"),
        )
    } else if delta.abs() < f64::EPSILON {
        (
            TaskVerdict::NoClearChange,
            format!("{k1} of {n1} -> {k2} of {n2}, unchanged"),
        )
    } else {
        (
            TaskVerdict::NoClearChange,
            format!("{k1} of {n1} -> {k2} of {n2}, within spread"),
        )
    }
}

/// Summarize a task outcome in a few words for compact `compare` lines.
fn short_reason(reason: Option<&str>, passed: bool) -> String {
    if passed {
        return "passed".to_string();
    }
    let Some(raw) = reason else {
        return "failed".to_string();
    };
    let line = raw.lines().next().unwrap_or(raw).trim();
    if line.is_empty() {
        return "failed".to_string();
    }
    if line.starts_with("timed out") {
        return "timed out".to_string();
    }
    if line.starts_with("ran out of steps") {
        return "ran out of steps".to_string();
    }
    const MAX_LEN: usize = 48;
    let mut chars = line.chars();
    let prefix: String = chars.by_ref().take(MAX_LEN).collect();
    if chars.next().is_some() {
        format!("{prefix}...")
    } else {
        prefix
    }
}

/// True when `after` differs from `before` by more than a third of `before`.
fn steps_changed_by_more_than_a_third(before: Option<u64>, after: Option<u64>) -> bool {
    let (Some(a), Some(b)) = (before, after) else {
        return false;
    };
    if a == 0 {
        b > 0
    } else {
        3 * a.abs_diff(b) > a
    }
}

/// Format a [`ComparisonReport`] in plain words.
pub fn format_comparison_plain(cmp: &ComparisonReport) -> String {
    let mut out = String::new();
    if cmp.before_level == cmp.after_level {
        let _ = writeln!(
            out,
            "Compare: {} -> {} (level: {})",
            cmp.before_model, cmp.after_model, cmp.before_level
        );
    } else {
        let _ = writeln!(
            out,
            "Compare: {} ({}) -> {} ({})",
            cmp.before_model, cmp.before_level, cmp.after_model, cmp.after_level
        );
    }

    if cmp.scoring_mismatch {
        let _ = writeln!(
            out,
            "Note: these two reports were counted differently (older reports failed tasks that hit a limit even when all checks passed)."
        );
    }

    let is_repeat = cmp.before_repeats > 1 || cmp.after_repeats > 1;

    let now_passing: Vec<&TaskDiff> = cmp
        .improved
        .iter()
        .filter(|r| !is_repeat || r.before_passed_runs != r.after_passed_runs)
        .collect();
    if !now_passing.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Now passing ({}):", now_passing.len());
        for row in now_passing {
            let old_r = short_reason(
                row.before_reason.as_deref(),
                row.before_passed_runs == row.before_runs && row.before_runs > 0,
            );
            let new_r = short_reason(
                row.after_reason.as_deref(),
                row.after_passed_runs == row.after_runs && row.after_runs > 0,
            );
            if let Some(ref note) = row.spread_note {
                let _ = writeln!(
                    out,
                    "  [+] {} ({} — {note}; {old_r} -> {new_r}){}",
                    row.id,
                    row.verdict.as_str(),
                    tokens_and_seconds(row)
                );
            } else {
                let _ = writeln!(out, "  [+] {} ({old_r} -> {new_r}){}", row.id, tokens_and_seconds(row));
            }
        }
    }

    let now_failing: Vec<&TaskDiff> = cmp
        .regressed
        .iter()
        .filter(|r| !is_repeat || r.before_passed_runs != r.after_passed_runs)
        .collect();
    if !now_failing.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Now failing ({}):", now_failing.len());
        for row in now_failing {
            let old_r = short_reason(
                row.before_reason.as_deref(),
                row.before_passed_runs == row.before_runs && row.before_runs > 0,
            );
            let new_r = short_reason(
                row.after_reason.as_deref(),
                row.after_passed_runs == row.after_runs && row.after_runs > 0,
            );
            if let Some(ref note) = row.spread_note {
                let _ = writeln!(
                    out,
                    "  [-] {} ({} — {note}; {old_r} -> {new_r}){}",
                    row.id,
                    row.verdict.as_str(),
                    tokens_and_seconds(row)
                );
            } else {
                let _ = writeln!(out, "  [-] {} ({old_r} -> {new_r}){}", row.id, tokens_and_seconds(row));
            }
        }
    }

    let noisy_rows: Vec<&TaskDiff> = cmp
        .unchanged
        .iter()
        .filter(|r| {
            r.before_passed_runs != r.after_passed_runs
                && r.spread_note
                    .as_deref()
                    .map(|n| n.contains("within spread"))
                    .unwrap_or(false)
        })
        .collect();
    if !noisy_rows.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "No clear change ({}):", noisy_rows.len());
        for row in noisy_rows {
            let note = row.spread_note.as_deref().unwrap_or("");
            let _ = writeln!(out, "  [~] {} ({} — {note}){}", row.id, row.verdict.as_str(), tokens_and_seconds(row));
        }
    }

    if !is_repeat {
        let step_changed_rows: Vec<&TaskDiff> = cmp
            .unchanged
            .iter()
            .filter(|r| {
                r.change == TaskChange::StillPass
                    && steps_changed_by_more_than_a_third(r.before_steps, r.after_steps)
            })
            .collect();
        if !step_changed_rows.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "Steps changed ({}):", step_changed_rows.len());
            for row in step_changed_rows {
                let a = row.before_steps.unwrap_or(0);
                let b = row.after_steps.unwrap_or(0);
                let _ = writeln!(out, "  [~] {} ({a} -> {b} steps){}", row.id, tokens_and_seconds(row));
            }
        }
    }

    if !cmp.added_or_removed.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "Only in one run ({}):", cmp.added_or_removed.len());
        for row in &cmp.added_or_removed {
            let tag = match row.change {
                TaskChange::AddedPass => "added, pass",
                TaskChange::AddedFail => "added, fail",
                TaskChange::Removed => "removed",
                _ => "changed",
            };
            let _ = writeln!(out, "  [*] {} ({tag})", row.id);
        }
    }

    let diff = cmp.after_passed as isize - cmp.before_passed as isize;
    let sign = if diff >= 0 { "+" } else { "" };
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "Passed: {}/{} -> {}/{} ({sign}{diff})",
        cmp.before_passed, cmp.before_total, cmp.after_passed, cmp.after_total
    );

    if cmp.single_run_warning {
        let _ = writeln!(
            out,
            "Note: one run each cannot show a small difference. Use --repeat N to measure spread."
        );
    }

    let still_pass = cmp
        .unchanged
        .iter()
        .filter(|r| r.change == TaskChange::StillPass)
        .count();
    let still_fail = cmp
        .unchanged
        .iter()
        .filter(|r| r.change == TaskChange::StillFail)
        .count();
    let _ = writeln!(
        out,
        "Unchanged: {still_pass} still passing, {still_fail} still failing"
    );
    let _ = writeln!(
        out,
        "Average deltas: {} requests, {} tool calls, {} tokens in, {} tokens out",
        change(cmp.delta_avg_requests, 2),
        change(cmp.delta_avg_tool_calls, 2),
        change(cmp.delta_avg_tokens_in, 1),
        change(cmp.delta_avg_tokens_out, 1)
    );
    let steps_str = match (
        cmp.before_avg_steps_per_passed,
        cmp.after_avg_steps_per_passed,
        cmp.delta_avg_steps_per_passed,
    ) {
        (Some(a), Some(b), Some(d)) => format!("{a:.2} -> {b:.2} ({d:+.2}) steps/passed"),
        (Some(a), None, _) => format!("{a:.2} -> n/a steps/passed"),
        (None, Some(b), _) => format!("n/a -> {b:.2} steps/passed"),
        _ => "n/a steps/passed".to_string(),
    };
    let tokens_str = match (
        cmp.before_avg_tokens_in_per_passed,
        cmp.after_avg_tokens_in_per_passed,
        cmp.delta_avg_tokens_in_per_passed,
    ) {
        (Some(a), Some(b), Some(d)) => format!("{a:.1} -> {b:.1} ({d:+.1}) tokens in/passed"),
        (Some(a), None, _) => format!("{a:.1} -> n/a tokens in/passed"),
        (None, Some(b), _) => format!("n/a -> {b:.1} tokens in/passed"),
        _ => "n/a tokens in/passed".to_string(),
    };
    let _ = writeln!(out, "Passed-task averages: {steps_str}, {tokens_str}");
    if let Some(shared) = &cmp.shared {
        out.push_str(&format_shared(shared));
    }

    out
}

fn change(number: Option<f64>, digits: usize) -> String {
    number.map_or("unknown".into(), |number| format!("{number:+.digits$}"))
}

/// What one changed task used before and after, for the end of its line.
fn tokens_and_seconds(row: &TaskDiff) -> String {
    let known = |tokens: Option<u64>| tokens.map_or("unknown".into(), |tokens| tokens.to_string());
    let seconds = |ms: Option<u64>| ms.unwrap_or(0) as f64 / 1000.0;
    format!(
        " {} -> {} tokens, {:.1} -> {:.1} s",
        known(row.before_tokens),
        known(row.after_tokens),
        seconds(row.before_ms),
        seconds(row.after_ms)
    )
}

fn format_shared(shared: &SharedTasks) -> String {
    let split = |test: &SignTest, better: &str, worse: &str| {
        if test.better + test.worse + test.same == 0 {
            return "unknown, because there is no such task with known numbers.".to_string();
        }
        format!("{} {better}, {} {worse}, {} the same. {}", test.better, test.worse, test.same, test.in_words())
    };
    format!(
        "\nIn the {} tasks of both reports:\n  \
           Tokens per solved task: {} -> {} (in and out, with those of failed tries)\n  \
           Seconds per task: {:.1} -> {:.1}\n\n\
         Larger than chance? Each changed task counts once, whether it changed a little or a lot.\n  \
           Solved: {}\n  \
           Tokens, in tasks both always solved: {}\n  \
           Time, in tasks both always solved: {}\n",
        shared.tasks,
        per_solved(shared.before_cost, shared.before_solved_runs),
        per_solved(shared.after_cost, shared.after_solved_runs),
        shared.before_seconds,
        shared.after_seconds,
        split(&shared.solved, "more often", "less often"),
        split(&shared.tokens, "with fewer", "with more"),
        split(&shared.seconds, "faster", "slower"),
    )
}

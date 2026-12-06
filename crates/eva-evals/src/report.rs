//! Plain-words and JSON formatting for evaluation reports.

use std::fmt::Write as _;

use crate::runner::{EvalReport, TaskResult, WindowSweepReport};

/// Format an [`EvalReport`] in plain words:
/// one line per task, totals overall and by group, top three failure reasons, and averages.
pub fn format_report_plain(report: &EvalReport) -> String {
    format_report_plain_with_failures(report, false)
}

/// Format an [`EvalReport`] in plain words, optionally appending full details for failed tasks.
pub fn format_report_plain_with_failures(report: &EvalReport, show_failures: bool) -> String {
    let mut out = String::new();
    let repeats = report.repeats.unwrap_or(1);
    let level = report.level_label();
    if repeats > 1 {
        let _ = writeln!(
            out,
            "Model: {} (level: {}, window: {} tokens, repeats: {})",
            report.model, level, report.window_tokens, repeats
        );
    } else {
        let _ = writeln!(
            out,
            "Model: {} (level: {}, window: {} tokens)",
            report.model, level, report.window_tokens
        );
    }
    let _ = writeln!(out);

    for task in &report.tasks {
        let status = if task.passed { "PASS" } else { "FAIL" };
        let repeat_col = if repeats > 1 {
            format!(" ({} of {})", task.passed_runs_count(), task.runs_count())
        } else {
            String::new()
        };
        let detail = if task.passed {
            if task.ran_out_of_time {
                " — ran out of time".to_string()
            } else if task.used_every_step {
                " — used every step".to_string()
            } else {
                String::new()
            }
        } else {
            match &task.failure_reason {
                Some(reason) => format!(" — {reason}"),
                None => String::new(),
            }
        };
        let _ = writeln!(
            out,
            "[{status}] {:<24} ({:<16}){} req={} tools={} in={} out={} first={} {}ms{}",
            task.id,
            task.group.as_str(),
            repeat_col,
            task.model_requests,
            task.tool_calls,
            task.tokens_in,
            task.tokens_out,
            task.first_request_tokens,
            task.wall_ms,
            detail
        );
    }

    let _ = writeln!(out);
    let wrong_failed = report.failed_wrong_count();
    let ran_out = report.ran_out_of_steps;
    let timed_out = report.timed_out;
    let passed_marks = format_passed_limit_marks(report.used_every_step, report.ran_out_of_time);
    let passed_eff = match (report.steps_per_passed(), report.tokens_in_per_passed()) {
        (Some(steps), Some(tok_in)) => {
            format!("{steps:.2} steps/passed, {tok_in:.1} tokens in/passed")
        }
        _ => "n/a steps/passed, n/a tokens in/passed".to_string(),
    };
    if repeats > 1 {
        let mean = report.mean_passed.unwrap_or(report.passed as f64);
        let min_p = report.min_passed.unwrap_or(report.passed);
        let max_p = report.max_passed.unwrap_or(report.passed);
        let _ = writeln!(
            out,
            "Total: {}/{} passed every repeat{}, {} failed, {} ran out of steps, {} timed out | {} | Mean: {:.1}/{} (lowest {}, highest {}) across {} repeats",
            report.passed,
            report.total,
            passed_marks,
            wrong_failed,
            ran_out,
            timed_out,
            passed_eff,
            mean,
            report.total,
            min_p,
            max_p,
            repeats
        );
    } else {
        let _ = writeln!(
            out,
            "Total: {}/{} passed{}, {} failed, {} ran out of steps, {} timed out | {}",
            report.passed, report.total, passed_marks, wrong_failed, ran_out, timed_out, passed_eff
        );
    }

    if !report.by_group.is_empty() {
        let _ = writeln!(out, "By group:");
        for g in &report.by_group {
            let mut notes = Vec::new();
            if g.ran_out_of_steps > 0 {
                notes.push(format!("{} ran out of steps", g.ran_out_of_steps));
            }
            if g.timed_out > 0 {
                notes.push(format!("{} timed out", g.timed_out));
            }
            if notes.is_empty() {
                let _ = writeln!(out, "  {:<18} {}/{}", g.group.as_str(), g.passed, g.total);
            } else {
                let _ = writeln!(
                    out,
                    "  {:<18} {}/{} ({})",
                    g.group.as_str(),
                    g.passed,
                    g.total,
                    notes.join(", ")
                );
            }
        }
    }

    if !report.top_failures.is_empty() {
        let _ = writeln!(out, "Commonest failure reasons:");
        for item in &report.top_failures {
            let _ = writeln!(out, "  ({}x) {}", item.count, item.reason);
        }
    }

    let _ = writeln!(
        out,
        "Averages per task: {:.2} requests, {:.2} tool calls, {:.1} tokens in, {:.1} tokens out",
        report.avg_requests, report.avg_tool_calls, report.avg_tokens_in, report.avg_tokens_out
    );

    if show_failures {
        let failed: Vec<&TaskResult> = report.tasks.iter().filter(|t| !t.passed).collect();
        if !failed.is_empty() {
            let _ = writeln!(out);
            let _ = writeln!(out, "Failed task details ({}):", failed.len());
            for task in failed {
                let _ = writeln!(out);
                out.push_str(&format_task_detail_plain(task));
            }
        }
    }

    out
}

/// Format one task's saved answer, ordered steps, and check outcomes in plain words.
pub fn format_task_detail_plain(task: &TaskResult) -> String {
    let mut out = String::new();
    let status = if task.passed { "PASS" } else { "FAIL" };
    let repeat_note = if task.runs_count() > 1 {
        format!(" ({} of {} passed)", task.passed_runs_count(), task.runs_count())
    } else {
        String::new()
    };
    let _ = writeln!(
        out,
        "=== {} [{}]{} ===",
        task.id, status, repeat_note
    );
    let _ = writeln!(out, "Group: {} | {}", task.group.as_str(), task.title);
    if task.passed {
        if task.ran_out_of_time {
            let _ = writeln!(out, "Note: passed, but ran out of time");
        } else if task.used_every_step {
            let _ = writeln!(out, "Note: passed, but used every step");
        }
    }
    if let Some(ref reason) = task.failure_reason {
        let _ = writeln!(out, "Failure: {reason}");
    }
    if task.timed_out {
        let step_word = if task.tool_calls == 1 { "step" } else { "steps" };
        match task.timed_out_waiting_for.as_deref() {
            Some(phase) => {
                let _ = writeln!(
                    out,
                    "Timed out: {} {} taken, waiting for {} when time ran out",
                    task.tool_calls, step_word, phase
                );
            }
            None => {
                let _ = writeln!(
                    out,
                    "Timed out: {} {} taken when time ran out",
                    task.tool_calls, step_word
                );
            }
        }
    }

    let _ = writeln!(out, "Final answer:");
    if task.answer.trim().is_empty() {
        let _ = writeln!(out, "  (empty)");
    } else {
        for line in task.answer.lines() {
            let _ = writeln!(out, "  {line}");
        }
    }

    let _ = writeln!(out, "Steps ({}):", task.steps.len());
    if task.steps.is_empty() {
        let _ = writeln!(out, "  (no tool calls)");
    } else {
        for (idx, step) in task.steps.iter().enumerate() {
            let outcome = if let Some(ref why) = step.refused_reason {
                format!("REFUSED: {why}")
            } else if step.ok {
                "ok".to_string()
            } else {
                "error".to_string()
            };
            let _ = writeln!(
                out,
                "  {}. {}({}) -> {}",
                idx + 1,
                step.tool,
                step.arguments,
                outcome
            );
            if !step.result_preview.is_empty() {
                for line in step.result_preview.lines() {
                    let _ = writeln!(out, "       | {line}");
                }
            }
        }
    }

    if !task.checks.is_empty() {
        let _ = writeln!(out, "Checks:");
        for check in &task.checks {
            if check.passed {
                let _ = writeln!(out, "  [ok]   {}", check.label);
            } else {
                let why = check.reason.as_deref().unwrap_or("failed");
                let _ = writeln!(out, "  [FAIL] {} — {why}", check.label);
            }
        }
    }

    out
}

/// Format a multi-window sweep as one column per window size so failure cliffs are plain.
pub fn format_window_sweep_plain(sweep: &WindowSweepReport, show_failures: bool) -> String {
    let mut out = String::new();
    let repeats = sweep
        .windows
        .first()
        .and_then(|r| r.repeats)
        .unwrap_or(1);
    let level = sweep.level_label();
    if repeats > 1 {
        let _ = writeln!(
            out,
            "Model: {} (level: {}, repeats: {})",
            sweep.model, level, repeats
        );
    } else {
        let _ = writeln!(out, "Model: {} (level: {})", sweep.model, level);
    }
    let _ = writeln!(out);

    let _ = write!(out, "{:<26} {:<16}", "Task", "Group");
    for report in &sweep.windows {
        let _ = write!(out, " | {:>9}", format!("{} tok", report.window_tokens));
    }
    let _ = writeln!(out);

    let _ = write!(out, "{:-<26} {:-<16}", "", "");
    for _ in &sweep.windows {
        let _ = write!(out, "-+-{:-<9}", "");
    }
    let _ = writeln!(out);

    if let Some(first) = sweep.windows.first() {
        for (idx, task) in first.tasks.iter().enumerate() {
            let _ = write!(out, "{:<26} {:<16}", task.id, task.group.as_str());
            for report in &sweep.windows {
                let cell = match report.tasks.get(idx) {
                    Some(t) if repeats > 1 => {
                        format!("{} of {}", t.passed_runs_count(), t.runs_count())
                    }
                    Some(t) => {
                        if t.passed {
                            "PASS".to_string()
                        } else {
                            "FAIL".to_string()
                        }
                    }
                    None => "-".to_string(),
                };
                let _ = write!(out, " | {:>9}", cell);
            }
            let _ = writeln!(out);
        }
    }

    let _ = write!(out, "{:-<26} {:-<16}", "", "");
    for _ in &sweep.windows {
        let _ = write!(out, "-+-{:-<9}", "");
    }
    let _ = writeln!(out);

    let _ = write!(out, "{:<26} {:<16}", "Total passed", "");
    for report in &sweep.windows {
        let cell = if repeats > 1 {
            format!(
                "{:.1}/{}",
                report.mean_passed.unwrap_or(report.passed as f64),
                report.total
            )
        } else {
            format!("{}/{}", report.passed, report.total)
        };
        let _ = write!(out, " | {:>9}", cell);
    }
    let _ = writeln!(out);

    if repeats > 1 {
        let _ = write!(out, "{:<26} {:<16}", "Range (low..high)", "");
        for report in &sweep.windows {
            let cell = format!(
                "{}..{}",
                report.min_passed.unwrap_or(report.passed),
                report.max_passed.unwrap_or(report.passed)
            );
            let _ = write!(out, " | {:>9}", cell);
        }
        let _ = writeln!(out);
    }

    if show_failures {
        for report in &sweep.windows {
            let failed: Vec<&TaskResult> = report.tasks.iter().filter(|t| !t.passed).collect();
            if !failed.is_empty() {
                let _ = writeln!(out);
                let _ = writeln!(
                    out,
                    "Failures at window {} tokens ({}):",
                    report.window_tokens,
                    failed.len()
                );
                for task in failed {
                    let _ = writeln!(out);
                    out.push_str(&format_task_detail_plain(task));
                }
            }
        }
    }

    out
}

/// Serialize an [`EvalReport`] as pretty-printed JSON.
pub fn format_report_json(report: &EvalReport) -> Result<String, String> {
    serde_json::to_string_pretty(report).map_err(|e| format!("failed to format JSON report: {e}"))
}

/// Serialize a [`WindowSweepReport`] as pretty-printed JSON.
pub fn format_window_sweep_json(sweep: &WindowSweepReport) -> Result<String, String> {
    serde_json::to_string_pretty(sweep).map_err(|e| format!("failed to format JSON report: {e}"))
}

fn format_passed_limit_marks(used_every_step: usize, ran_out_of_time: usize) -> String {
    let mut parts = Vec::new();
    if used_every_step > 0 {
        parts.push(format!("{used_every_step} used every step"));
    }
    if ran_out_of_time > 0 {
        parts.push(format!("{ran_out_of_time} ran out of time"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!(" ({})", parts.join(", "))
    }
}

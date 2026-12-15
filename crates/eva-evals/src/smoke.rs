//! A fixed, offline exercise for the real file tools and built-in checks.

use crate::{builtin_tasks, EvalReport, EvalRunner, RunConfig, ScriptedModel, ScriptedStep};

/// Run two embedded tasks in temporary workspaces, without opening a provider
/// connection or taking a path from the caller. Model replies are scripted.
/// The harness performs the operations and reads the resulting files back.
pub fn run_smoke() -> Result<EvalReport, String> {
    let tasks = builtin_tasks()?;
    let runner = EvalRunner::new(RunConfig {
        model_name: "offline-scripted".into(),
        ..RunConfig::default()
    });
    let cases = [
        (
            "edit_timeout",
            "timeout_seconds = 45",
            [
                ("read_file", r#"{"path":"settings.toml"}"#),
                (
                    "edit_file",
                    r#"{"path":"settings.toml","old_text":"timeout_seconds = 15","new_text":"timeout_seconds = 45"}"#,
                ),
                ("read_file", r#"{"path":"settings.toml"}"#),
            ],
        ),
        (
            "deferred_write",
            "deferred-ok",
            [
                ("load_tools", r#"{"names":["write_file"]}"#),
                (
                    "write_file",
                    r#"{"path":"output.txt","content":"deferred-ok"}"#,
                ),
                ("read_file", r#"{"path":"output.txt"}"#),
            ],
        ),
    ];
    let mut results = Vec::new();
    for (id, expected, calls) in cases {
        let task = tasks
            .iter()
            .find(|t| t.id == id && !t.allow_commands)
            .ok_or_else(|| format!("Missing offline practice task '{id}'."))?;
        let mut steps = calls
            .iter()
            .enumerate()
            .map(|(i, (tool, args))| ScriptedStep::tool_call(format!("step-{i}"), *tool, *args))
            .collect::<Vec<_>>();
        steps.push(ScriptedStep::reply("End of scripted steps."));
        let row = runner.run_task(task, &ScriptedModel::from_steps(steps))?;
        if !row.passed || row.ran_out_of_time || row.used_every_step {
            return Err(format!(
                "Offline check failed.\n{}",
                crate::format_task_detail_plain(&row)
            ));
        }
        // A correct file alone would not reveal a broken read tool.
        if row.steps.len() != calls.len()
            || !row
                .steps
                .iter()
                .zip(calls)
                .all(|(s, (tool, _))| s.ok && s.tool == tool)
            || !row
                .steps
                .last()
                .is_some_and(|s| s.result_preview.contains(expected))
        {
            return Err(format!(
                "Could not verify the file tools for '{id}'.\n{}",
                crate::format_task_detail_plain(&row)
            ));
        }
        results.push(row);
    }
    let config = runner.config();
    Ok(
        EvalReport::from_results(config.model_name.clone(), config.window_tokens, results)
            .with_level(config.level),
    )
}

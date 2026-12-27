//! What `eva-evals compare` says about two reports: tasks, tokens, seconds and chance.
#![forbid(unsafe_code)]

use eva_evals::{
    compare_reports, format_comparison_plain, AgentsReport, EvalReport, LevelFilter, TaskGroup, TaskResult,
};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn task(id: &str, passed: bool, tokens: Option<u64>, seconds: u64) -> TaskResult {
    TaskResult {
        id: id.into(),
        group: TaskGroup::FixBug,
        title: id.into(),
        passed,
        ran_out_of_steps: false,
        timed_out: false,
        server_error: false,
        used_every_step: false,
        ran_out_of_time: false,
        timed_out_waiting_for: None,
        failure_reason: (!passed).then(|| "the total is wrong".into()),
        answer: String::new(),
        steps: Vec::new(),
        notes: Vec::new(),
        checks: Vec::new(),
        runs: None,
        passed_runs: None,
        model_requests: tokens.map(|_| 3),
        tool_calls: tokens.map(|_| 5),
        tokens_in: tokens,
        tokens_out: tokens.map(|_| 100),
        tokens_cached: None,
        runs_without_tokens: usize::from(tokens.is_none()),
        wall_ms: seconds * 1000,
        first_request_tokens: 0,
    }
}

fn report(name: &str, rounds: Vec<Vec<TaskResult>>) -> EvalReport {
    EvalReport::from_repeated_rounds(name.into(), 0, rounds).with_level(LevelFilter::Real)
}

/// `count` tasks, of which the first `solved` pass.
fn tasks(count: usize, solved: usize, tokens: Option<u64>, seconds: u64) -> Vec<TaskResult> {
    (0..count).map(|n| task(&format!("task_{n:02}"), n < solved, tokens, seconds)).collect()
}

fn line<'a>(text: &'a str, start: &str) -> &'a str {
    text.lines().map(str::trim).find(|l| l.starts_with(start)).unwrap_or_else(|| panic!("no '{start}' in\n{text}"))
}

#[test]
fn a_large_split_is_called_larger_than_chance_and_a_small_one_is_not() {
    let before = report("old", vec![tasks(10, 2, Some(900), 60)]);
    let after = report("new", vec![tasks(10, 10, Some(400), 30)]);
    let cmp = compare_reports(&before, &after);
    let shared = cmp.shared.as_ref().unwrap();
    assert_eq!((shared.tasks, shared.solved.better, shared.solved.worse, shared.solved.same), (10, 8, 0, 2));
    assert!(shared.solved.larger_than_chance());
    // Ten runs of 1,000 tokens for two solved tasks, then ten of 500 for ten.
    assert_eq!((shared.before_cost.unwrap().tokens, shared.after_cost.unwrap().tokens), (5000.0, 500.0));

    let text = format_comparison_plain(&cmp);
    assert_eq!(line(&text, "[+] task_05"), "[+] task_05 (the total is wrong -> passed) 1000 -> 500 tokens, 60.0 -> 30.0 s");
    assert_eq!(
        line(&text, "Tokens per solved task"),
        "Tokens per solved task: 5000 -> 500 (in and out, with those of failed tries)"
    );
    assert_eq!(line(&text, "Seconds per task"), "Seconds per task: 60.0 -> 30.0");
    let solved = line(&text, "Solved:");
    assert!(solved.starts_with("Solved: 8 more often, 0 less often, 2 the same."), "{solved}");
    assert!(solved.ends_with("The difference is larger than chance."), "{solved}");
    // Only two tasks were solved by both, so their tokens and time say nothing yet.
    for start in ["Tokens, in tasks", "Time, in tasks"] {
        assert!(line(&text, start).contains("cannot be told from chance"), "{text}");
    }

    let close = compare_reports(&before, &report("new", vec![tasks(10, 5, Some(900), 60)]));
    let text = format_comparison_plain(&close);
    assert!(line(&text, "Solved: 3 more often").contains("cannot be told from chance"), "{text}");
}

#[test]
fn repeats_count_by_how_often_a_task_was_solved() {
    let before = report("old", vec![tasks(8, 0, Some(900), 60), tasks(8, 8, Some(900), 60)]);
    let after = report("new", vec![tasks(8, 8, Some(900), 60), tasks(8, 8, Some(900), 60)]);
    let cmp = compare_reports(&before, &after);
    // One of two against two of two proves nothing for one task, but it does for all eight.
    assert!(cmp.improved.is_empty());
    let shared = cmp.shared.as_ref().unwrap();
    assert_eq!((shared.solved.better, shared.solved.worse), (8, 0));
    assert!(shared.solved.larger_than_chance());
    // More tries do not look like a better result by themselves.
    let once = compare_reports(&report("old", vec![tasks(8, 8, Some(900), 60)]), &after);
    assert_eq!(once.shared.unwrap().solved.same, 8);
}

#[test]
fn unknown_tokens_stay_unknown_in_the_comparison() {
    let known = report("known", vec![tasks(7, 6, Some(900), 60)]);
    let silent = report("silent", vec![tasks(7, 7, None, 50)]);
    let text = format_comparison_plain(&compare_reports(&known, &silent));
    assert!(line(&text, "[+] task_06").ends_with("1000 -> unknown tokens, 60.0 -> 50.0 s"), "{text}");
    assert!(line(&text, "Tokens per solved task").contains("1167 -> unknown"), "{text}");
    assert_eq!(
        line(&text, "Average deltas"),
        "Average deltas: unknown requests, unknown tool calls, unknown tokens in, unknown tokens out"
    );
    assert_eq!(
        line(&text, "Tokens, in tasks"),
        "Tokens, in tasks both always solved: unknown, because there is no such task with known numbers."
    );
    assert!(line(&text, "Time, in tasks").contains("6 faster, 0 slower"), "{text}");

    let none = report("none", vec![tasks(7, 0, Some(900), 60)]);
    let text = format_comparison_plain(&compare_reports(&none, &known));
    assert!(line(&text, "Tokens per solved task").contains("none solved -> 1167"), "{text}");
    assert!(line(&text, "Time, in tasks").ends_with("unknown, because there is no such task with known numbers."), "{text}");
}

#[test]
fn an_older_report_with_0_for_not_counted_is_read_as_unknown() {
    let mut old = serde_json::to_value(report("old", vec![tasks(2, 2, Some(900), 60)])).unwrap();
    for name in ["avg_requests", "avg_tool_calls", "avg_steps_per_passed", "avg_tokens_in", "avg_tokens_out", "avg_tokens_in_per_passed"] {
        old[name] = 0.0.into();
    }
    for task in old["tasks"].as_array_mut().unwrap() {
        for name in ["model_requests", "tool_calls", "tokens_in", "tokens_out"] {
            task[name] = 0.into();
        }
        task.as_object_mut().unwrap().remove("tokens_cached");
    }
    let old: EvalReport = serde_json::from_value(old).unwrap();
    assert_eq!((old.tasks[0].model_requests, old.tasks[0].tokens(), old.tasks[0].tokens_cached), (None, None, None));
    let cmp = compare_reports(&old, &report("new", vec![tasks(2, 2, Some(900), 60)]));
    assert_eq!((cmp.delta_avg_requests, cmp.delta_avg_tokens_in, cmp.delta_avg_tokens_in_per_passed), (None, None, None));

    // The command does the same for the tool calls, of which a real report can have 0.
    let dir = tempfile::tempdir().unwrap();
    let new = report("new", vec![tasks(2, 2, Some(900), 60)]);
    let (old, new) = (save(dir.path(), "old.json", &old), save(dir.path(), "new.json", &new));
    let text = String::from_utf8(compare(&old, &new, &[]).stdout).unwrap();
    assert!(!text.contains("Steps changed"), "{text}");
    assert_eq!(
        line(&text, "Average deltas"),
        "Average deltas: unknown requests, unknown tool calls, unknown tokens in, unknown tokens out"
    );
    assert!(line(&text, "Passed-task averages").contains("n/a -> 5.00 steps/passed"), "{text}");
    let mut counted = report("counted", vec![tasks(1, 1, Some(900), 60)]);
    counted.tasks[0].tool_calls = Some(0);
    counted.forget_uncounted_tool_calls();
    assert_eq!(counted.tasks[0].tool_calls, Some(0));
}

#[test]
fn reports_without_a_common_task_have_nothing_to_judge() {
    let cmp = compare_reports(
        &report("a", vec![vec![task("one", true, Some(900), 60)]]),
        &report("b", vec![vec![task("two", true, Some(900), 60)]]),
    );
    assert_eq!((cmp.shared.clone(), cmp.added_or_removed.len()), (None, 2));
    assert!(!format_comparison_plain(&cmp).contains("chance"));
}

fn save(folder: &Path, name: &str, report: &impl serde::Serialize) -> PathBuf {
    let path = folder.join(name);
    std::fs::write(&path, serde_json::to_string(report).unwrap()).unwrap();
    path
}

fn compare(before: &Path, after: &Path, options: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_eva-evals")).env_remove("EVA_STARTED_BY_EVA").arg("compare").args([before, after]).args(options).output().unwrap()
}

#[test]
fn compare_takes_one_agent_from_a_report_of_several() {
    let dir = tempfile::tempdir().unwrap();
    let both = AgentsReport {
        agents: vec![
            report("eva", vec![tasks(3, 3, Some(900), 60)]),
            report("other", vec![tasks(3, 2, Some(400), 60)]),
        ],
        left_out: Vec::new(),
    };
    let one = AgentsReport { agents: both.agents[..1].to_vec(), left_out: Vec::new() };
    let both = save(dir.path(), "both.json", &both);
    let one = save(dir.path(), "one.json", &one);
    let plain = save(dir.path(), "plain.json", &report("demo-model", vec![tasks(3, 1, Some(900), 60)]));

    let ok = compare(&both, &both, &["--before-agent", "eva", "--after-agent", "other"]);
    let text = String::from_utf8(ok.stdout).unwrap();
    assert!(ok.status.success() && text.starts_with("Compare: eva -> other (level: real)"), "{text}");
    assert!(text.contains("[-] task_02"), "{text}");

    let ok = compare(&plain, &one, &["--json"]);
    let json: serde_json::Value = serde_json::from_slice(&ok.stdout).unwrap();
    assert_eq!((json["before_model"].as_str(), json["after_model"].as_str()), (Some("demo-model"), Some("eva")));
    assert_eq!(json["shared"]["solved"]["better"], 2);

    for (files, options, message) in [
        ((&one, &both), &[][..], "with --after-agent: eva, other"),
        ((&both, &one), &["--before-agent", "nobody"][..], "with --before-agent: eva, other"),
        ((&plain, &one), &["--before-agent", "eva"][..], "leave out --before-agent"),
    ] {
        let refused = compare(files.0, files.1, options);
        let error = String::from_utf8(refused.stderr).unwrap();
        assert!(!refused.status.success() && error.contains(message), "{error}");
    }
}

//! Every realistic task, of the real and of the long set, can be failed and can be passed.
#![cfg(unix)]

use eva_evals::{builtin_tasks_for_level, run_agents, Agent, AgentsRun, LevelFilter, TaskResult};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn agent(dir: &Path, name: &str, body: &str) -> Agent {
    let program = dir.join(name);
    std::fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    format!("{name}={}", program.display()).parse().unwrap()
}

fn names(results: &[TaskResult], passed: bool) -> Vec<String> {
    let chosen = results.iter().filter(|t| t.passed == passed);
    chosen.map(|t| format!("{}: {}", t.id, t.failure_reason.as_deref().unwrap_or("passed"))).collect()
}

/// Run every task of `level` once without any work and once with its worked solution.
fn check_solutions(level: LevelFilter, folder: &str) {
    let dir = tempfile::tempdir().unwrap();
    let solutions = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(folder);
    let agents = [
        agent(dir.path(), "idle", "echo 'All done.'"),
        agent(dir.path(), "solution", &format!("exec sh '{}'/\"$EVAL_TASK\".sh", solutions.display())),
    ];
    let tasks = builtin_tasks_for_level(level).unwrap();
    assert!(!tasks.is_empty());
    // Checks wait a lot. A small computer still gets 4 jobs, and more than 8 save no time.
    let jobs = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(4, 8));
    let run = AgentsRun { level, repeats: 1, jobs, time_factor: 1.0 };
    let report = run_agents(&agents, &tasks, &run).unwrap();
    assert_eq!(report.left_out, Vec::<String>::new(), "cannot be judged from the folder and the answer");
    assert_eq!(names(&report.agents[0].tasks, true), Vec::<String>::new(), "passed without any work");
    assert_eq!(names(&report.agents[1].tasks, false), Vec::<String>::new(), "the solution fails");
}

#[test]
fn an_untouched_folder_fails_every_real_task_and_its_solution_passes() {
    assert!(builtin_tasks_for_level(LevelFilter::Real).unwrap().len() >= 30);
    check_solutions(LevelFilter::Real, "real_solutions");
}

#[test]
fn an_untouched_folder_fails_every_long_task_and_its_solution_passes() {
    check_solutions(LevelFilter::Long, "long_solutions");
}

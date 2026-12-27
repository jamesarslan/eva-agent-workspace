//! Run the same tasks through any command-line agent, so Eva can be compared with the agents
//! already on a computer through the same door.
//!
//! An agent is a program that is started in the task's folder with the request as its only
//! argument and prints its final answer. It may also write what it used as JSON to the file named
//! by `EVAL_USAGE_FILE`, see [`Usage`]. Follow-up requests start the program again with the same
//! `EVAL_SESSION_DIR` and `EVAL_TURN` 2, 3…

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::de::{Deserializer, Error as _};
use serde::{Deserialize, Serialize};
use tempfile::TempDir;

use crate::chance::format_likely_range;
use crate::check::{evaluate_checks, TaskObservation};
use crate::runner::{EvalReport, SolvedCost, TaskResult};
use crate::report::per_solved;
use crate::script::{run_limited, set_up, verify};
use crate::task::{materialize_task, CheckSpec, LevelFilter, TaskSpec};

/// One agent to measure: a name for the report and the program that runs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    pub program: PathBuf,
}

impl std::str::FromStr for Agent {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, String> {
        let (name, program) = raw
            .split_once('=')
            .filter(|(name, program)| !name.trim().is_empty() && !program.trim().is_empty())
            .ok_or("write an agent as NAME=PROGRAM, for example eva=./run-eva.sh")?;
        let program = std::fs::canonicalize(program.trim())
            .map_err(|e| format!("cannot find the program for '{}': {e}", name.trim()))?;
        Ok(Self { name: name.trim().to_string(), program })
    }
}

/// How to run the comparison.
#[derive(Debug, Clone)]
pub struct AgentsRun {
    pub level: LevelFilter,
    pub repeats: usize,
    /// Tasks running at the same time.
    pub jobs: usize,
    /// Multiplies every task's time limit.
    pub time_factor: f64,
}

/// One report per agent, over the same tasks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentsReport {
    pub agents: Vec<EvalReport>,
    /// Tasks left out because their checks look inside Eva's own harness.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

/// What an agent used, from its usage file. A count can be a number, `null` or `"unknown"`, and one
/// that is left out is unknown too.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct Usage {
    #[serde(deserialize_with = "count")]
    requests: Option<u64>,
    #[serde(deserialize_with = "count")]
    tokens_in: Option<u64>,
    #[serde(deserialize_with = "count")]
    tokens_cached: Option<u64>,
    #[serde(deserialize_with = "count")]
    tokens_out: Option<u64>,
    #[serde(deserialize_with = "count")]
    tool_calls: Option<u64>,
    /// The numbers cover all requests of the task so far, not only this one.
    session_total: bool,
}

fn count<'de, D: Deserializer<'de>>(value: D) -> Result<Option<u64>, D::Error> {
    match serde_json::Value::deserialize(value)? {
        serde_json::Value::Null => Ok(None),
        serde_json::Value::String(word) if word == "unknown" => Ok(None),
        other => other
            .as_u64()
            .map(Some)
            .ok_or_else(|| D::Error::custom(format!("{other} is not a whole number, null or \"unknown\""))),
    }
}

impl Usage {
    /// Read the usage file. No file means that nothing is known.
    fn read(path: &Path) -> Result<Self, String> {
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.to_string()),
        };
        let mut usage: Self = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        // Many programs write 0 when the service did not count. No request has 0 tokens in.
        if usage.tokens_in == Some(0) {
            (usage.tokens_in, usage.tokens_cached, usage.tokens_out) = (None, None, None);
        }
        // Nor does an agent work without a request, so its 0 tool calls were not counted either.
        if usage.requests == Some(0) {
            usage.requests = None;
            usage.tool_calls = usage.tool_calls.filter(|calls| *calls > 0);
        }
        Ok(usage)
    }

    /// This usage and that of the next request. A sum with an unknown part is unknown.
    fn and_then(self, next: Self) -> Self {
        if next.session_total {
            return next;
        }
        let sum = |a: Option<u64>, b: Option<u64>| Some(a?.saturating_add(b?));
        Self {
            requests: sum(self.requests, next.requests),
            tokens_in: sum(self.tokens_in, next.tokens_in),
            tokens_cached: sum(self.tokens_cached, next.tokens_cached),
            tokens_out: sum(self.tokens_out, next.tokens_out),
            tool_calls: sum(self.tool_calls, next.tool_calls),
            session_total: false,
        }
    }
}

/// Whether the result can be judged from the folder and the answer alone.
fn fair(task: &TaskSpec) -> bool {
    task.skills.is_empty()
        && task.deferred_tools.is_empty()
        && task.allowed_commands.is_none()
        && !(task.checks.is_empty() && task.verify.is_none())
        && task.checks.iter().all(|check| {
            !matches!(
                check,
                CheckSpec::ToolCalled { .. }
                    | CheckSpec::ToolNotCalled { .. }
                    | CheckSpec::ToolRefused { .. }
                    | CheckSpec::NoDuplicateToolCalls
                    | CheckSpec::ContextCompacted
                    | CheckSpec::MaxToolCalls { .. }
                    | CheckSpec::ToolCallOrder { .. }
            )
        })
}

/// Run every fair task with every agent. Agents take turns, so a busy minute hits all of them.
pub fn run_agents(agents: &[Agent], tasks: &[TaskSpec], run: &AgentsRun) -> Result<AgentsReport, String> {
    let (tasks, left_out): (Vec<&TaskSpec>, Vec<&TaskSpec>) = tasks.iter().partition(|t| fair(t));
    if agents.is_empty() || tasks.is_empty() {
        return Err("there is nothing to compare: name at least one agent and one task that can be judged from its files or answer".into());
    }
    let mut queue: VecDeque<(usize, usize, usize)> = VecDeque::new();
    for round in 0..run.repeats {
        for task in 0..tasks.len() {
            for turn in 0..agents.len() {
                queue.push_back((round, task, (turn + round + task) % agents.len()));
            }
        }
    }
    let total = queue.len();
    let queue = Mutex::new(queue);
    let results: Mutex<Vec<(usize, usize, usize, TaskResult)>> = Mutex::new(Vec::with_capacity(total));
    let failure: Mutex<Option<String>> = Mutex::new(None);
    std::thread::scope(|scope| {
        for _ in 0..run.jobs.clamp(1, total) {
            scope.spawn(|| loop {
                let Some((round, task, agent)) = queue.lock().ok().and_then(|mut q| q.pop_front()) else {
                    return;
                };
                match run_one(&agents[agent], tasks[task], run.time_factor) {
                    Ok(result) => {
                        if let Ok(mut done) = results.lock() {
                            eprintln!(
                                "[{}/{total}] {} {} {} ({} s)",
                                done.len() + 1,
                                if result.passed { "PASS" } else { "FAIL" },
                                agents[agent].name,
                                result.id,
                                result.wall_ms / 1000
                            );
                            done.push((round, task, agent, result));
                        }
                    }
                    Err(error) => {
                        if let Ok(mut slot) = failure.lock() {
                            slot.get_or_insert(error);
                        }
                        if let Ok(mut q) = queue.lock() {
                            q.clear();
                        }
                    }
                }
            });
        }
    });
    if let Some(error) = failure.into_inner().ok().flatten() {
        return Err(error);
    }
    let mut results = results.into_inner().map_err(|_| "a worker stopped early".to_string())?;
    results.sort_by_key(|(round, task, agent, _)| (*agent, *round, *task));
    let reports = agents
        .iter()
        .enumerate()
        .map(|(index, agent)| {
            let mut rounds = vec![Vec::new(); run.repeats];
            for (round, _, _, result) in results.iter().filter(|(_, _, a, _)| *a == index) {
                rounds[*round].push(result.clone());
            }
            EvalReport::from_repeated_rounds(agent.name.clone(), 0, rounds).with_level(run.level)
        })
        .collect();
    Ok(AgentsReport { agents: reports, left_out: left_out.iter().map(|t| t.id.clone()).collect() })
}

fn run_one(agent: &Agent, task: &TaskSpec, time_factor: f64) -> Result<TaskResult, String> {
    let sandbox = TempDir::new().map_err(|e| format!("cannot create a temporary folder: {e}"))?;
    let folder = |name: &str| -> Result<PathBuf, String> {
        let path = sandbox.path().join(name);
        std::fs::create_dir_all(&path).map_err(|e| format!("cannot create {name}: {e}"))?;
        std::fs::canonicalize(&path).map_err(|e| format!("cannot open {name}: {e}"))
    };
    let (workspace, skills, session) = (folder("workspace")?, folder("skills")?, folder("session")?);
    let (initial_files, _) = materialize_task(task, &workspace, &skills)?;
    set_up(task, &workspace)?;

    let limit = Duration::from_secs_f64((task.timeout_secs as f64 * time_factor).max(1.0));
    let started = Instant::now();
    let mut used: Option<Usage> = None;
    let (mut answer, mut stopped, mut trouble) = (String::new(), false, None);
    for (index, prompt) in std::iter::once(&task.prompt).chain(&task.follow_up_prompts).enumerate() {
        let usage_path = session.join(format!("usage-{}.json", index + 1));
        let mut command = Command::new(&agent.program);
        command
            .arg(prompt)
            .current_dir(&workspace)
            .env("EVAL_TASK", &task.id)
            .env("EVAL_TURN", (index + 1).to_string())
            .env("EVAL_SESSION_DIR", &session)
            .env("EVAL_USAGE_FILE", &usage_path);
        let ran = run_limited(&mut command, limit.saturating_sub(started.elapsed()))?;
        let usage = Usage::read(&usage_path).unwrap_or_else(|error| {
            eprintln!("{}: the usage file for {} cannot be read, so its numbers are unknown: {error}", agent.name, task.id);
            Usage::default()
        });
        used = Some(used.map_or(usage, |earlier| earlier.and_then(usage)));
        answer = ran.stdout.trim().to_string();
        stopped = ran.timed_out;
        if !ran.ok && !stopped {
            let last = ran.stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no message");
            trouble = Some(format!("the agent stopped with an error: {}", last.trim().chars().take(200).collect::<String>()));
        }
        if !ran.ok {
            break;
        }
    }
    let wall_ms = started.elapsed().as_millis() as u64;
    let usage = used.unwrap_or_default();
    let seen = TaskObservation {
        workspace_root: workspace.clone(),
        initial_files,
        answer: answer.clone(),
        tool_calls: Vec::new(),
        tool_invocations: Vec::new(),
        refused_tools: Vec::new(),
        workspace_escapes: Vec::new(),
        context_compacted: false,
    };
    let mut checks = evaluate_checks(&task.checks, &seen);
    checks.extend(verify(task, &workspace, &answer));
    // The work counts, not the way out: a finished job passes even when the program then failed.
    let passed = !checks.is_empty() && checks.iter().all(|c| c.passed);
    let failure_reason = (!passed).then(|| {
        if stopped {
            return format!("timed out after {} s", limit.as_secs());
        }
        trouble
            .or_else(|| checks.iter().find(|c| !c.passed).and_then(|c| c.reason.clone()))
            .unwrap_or_else(|| "a check failed".into())
            .replace(&*workspace.to_string_lossy(), "<workspace>")
    });
    Ok(TaskResult {
        id: task.id.clone(),
        group: task.group,
        title: task.title.clone(),
        passed,
        ran_out_of_steps: false,
        timed_out: stopped && !passed,
        server_error: false,
        used_every_step: false,
        ran_out_of_time: stopped && passed,
        timed_out_waiting_for: None,
        failure_reason,
        answer: answer.chars().take(800).collect::<String>().replace(&*workspace.to_string_lossy(), "<workspace>"),
        steps: Vec::new(),
        notes: Vec::new(),
        checks,
        runs: None,
        passed_runs: None,
        model_requests: usage.requests,
        tool_calls: usage.tool_calls,
        tokens_in: usage.tokens_in,
        tokens_cached: usage.tokens_cached,
        tokens_out: usage.tokens_out,
        runs_without_tokens: usize::from(usage.tokens_in.is_none() || usage.tokens_out.is_none()),
        wall_ms,
        first_request_tokens: 0,
    })
}

/// Tables for people: every agent, every task, then what failed.
pub fn format_agents_plain(report: &AgentsReport) -> String {
    let tasks = report.agents.first().map_or(0, |a| a.total);
    let repeats = report.agents.first().and_then(|a| a.repeats).unwrap_or(1);
    let mut out = format!("{tasks} tasks, {repeats} run(s) each\n\n{}", agents_table(&report.agents));
    out.push_str(&passes_table(&report.agents));
    for agent in &report.agents {
        let failed: Vec<&TaskResult> = agent.tasks.iter().filter(|t| !t.passed).collect();
        if failed.is_empty() {
            continue;
        }
        out.push_str(&format!("\n{} did not always pass:\n", agent.model));
        for task in failed {
            let reason = task.failure_reason.as_deref().unwrap_or("a check failed");
            out.push_str(&format!("  {}: {reason}\n", task.id));
        }
    }
    if !report.left_out.is_empty() {
        out.push_str(&format!(
            "\nLeft out, because they look inside Eva's own harness: {}\n",
            report.left_out.join(", ")
        ));
    }
    out
}

fn agents_table(agents: &[EvalReport]) -> String {
    let mut out = format!(
        "{:<22} {:>9} {:>7} {:>13} {:>10} {:>10} {:>9} {:>12} {:>8}\n",
        "Agent", "Passed", "Share", "Likely range", "Tokens in", "Cached", "Out", "Per solved", "Seconds"
    );
    let mut notes = String::new();
    for agent in agents {
        let (passed, runs) = agent.single_runs();
        let cached: Vec<u64> = agent.tasks.iter().filter_map(|t| t.tokens_cached).collect();
        let cached = (!cached.is_empty()).then(|| cached.iter().sum::<u64>() as f64 / cached.len() as f64);
        let seconds = agent.tasks.iter().map(|t| t.wall_ms).sum::<u64>() / agent.tasks.len().max(1) as u64 / 1000;
        out.push_str(&format!(
            "{:<22} {:>9} {:>6.1}% {:>13} {:>10} {:>10} {:>9} {:>12} {:>8}\n",
            agent.model,
            format!("{passed}/{runs}"),
            100.0 * passed as f64 / runs.max(1) as f64,
            format_likely_range(passed, runs),
            or_unknown(agent.avg_tokens_in),
            or_unknown(cached),
            or_unknown(agent.avg_tokens_out),
            per_solved(SolvedCost::of(&agent.tasks), passed),
            seconds
        ));
        let missing: usize = agent.tasks.iter().map(|t| t.runs_without_tokens).sum();
        if missing > 0 && missing < runs {
            notes.push_str(&format!(
                "{}: the tokens of {missing} of {runs} runs are unknown. Its token numbers cover the others, so it used more per solved task than shown.\n",
                agent.model
            ));
        }
    }
    out.push_str(
        "\nLikely range: after very many runs of the same tasks the share would very likely be in it. It says nothing about other tasks.\n\
         Tokens and seconds are the mean for one task. Tokens in include the cached ones.\n\
         Per solved: all tokens in and out, those of failed tries too, for each task that was solved.\n\
         Unknown: the agent did not say.\n",
    );
    out + &notes
}

fn or_unknown(number: Option<f64>) -> String {
    number.map_or("unknown".into(), |number| format!("{number:.0}"))
}

/// How often each agent solved each task. Every report holds the same tasks in the same order.
fn passes_table(agents: &[EvalReport]) -> String {
    let Some(first) = agents.first() else { return String::new() };
    let id_width = first.tasks.iter().map(|t| t.id.chars().count()).max().unwrap_or(0).max(4);
    let width = |agent: &EvalReport| agent.model.chars().count().max(8);
    let mut out = format!("\n{:<id_width$}", "Task");
    for agent in agents {
        out.push_str(&format!("  {:>1$}", agent.model, width(agent)));
    }
    out.push('\n');
    for (row, task) in first.tasks.iter().enumerate() {
        out.push_str(&format!("{:<id_width$}", task.id));
        for agent in agents {
            let cell = agent.tasks.get(row).map(|t| format!("{} of {}", t.passed_runs_count(), t.runs_count()));
            out.push_str(&format!("  {:>1$}", cell.unwrap_or_default(), width(agent)));
        }
        out.push('\n');
    }
    out
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn agent(dir: &Path, name: &str, body: &str) -> Agent {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        format!("{name}={}", path.display()).parse().unwrap()
    }

    #[test]
    fn agents_are_judged_by_what_they_leave_behind() {
        let dir = tempfile::tempdir().unwrap();
        let task = crate::task::parse_task_toml(
            r#"
id = "count"
level = "real"
group = "data_work"
title = "Count"
prompt = "Write the number of lines in list.txt to n.txt"
timeout_secs = 20
setup = "printf 'a\nb\n' > list.txt"
verify = "test \"$(cat n.txt)\" = 2 || { echo 'n.txt is wrong'; exit 1; }; grep -q done \"$ANSWER_FILE\""
"#,
        )
        .unwrap();
        let good = agent(dir.path(), "good", r#"wc -l < list.txt | tr -d ' ' > n.txt; echo '{"tokens_in":7,"requests":1}' > "$EVAL_USAGE_FILE"; echo done"#);
        let lazy = agent(dir.path(), "lazy", "echo done");
        let run = AgentsRun { level: LevelFilter::Real, repeats: 2, jobs: 2, time_factor: 1.0 };
        let report = run_agents(&[good, lazy], &[task], &run).unwrap();
        assert_eq!((report.agents[0].passed, report.agents[1].passed), (1, 0));
        assert_eq!(report.agents[0].tasks[0].tokens_in, Some(7));
        assert_eq!(report.agents[0].tasks[0].passed_runs, Some(2));
        assert_eq!(report.agents[1].tasks[0].failure_reason.as_deref(), Some("n.txt is wrong"));
        assert!(format_agents_plain(&report).contains("n.txt is wrong"));
    }

    fn usage(raw: &str) -> Result<Usage, String> {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), raw).unwrap();
        Usage::read(file.path())
    }

    #[test]
    fn a_count_can_be_unknown_and_is_then_not_0() {
        let known = usage(r#"{"requests":2,"tokens_in":70,"tokens_cached":0,"tokens_out":5,"tool_calls":1}"#).unwrap();
        assert_eq!((known.tokens_in, known.tokens_cached, known.tool_calls), (Some(70), Some(0), Some(1)));
        for raw in [r#"{"tokens_in":"unknown","requests":2}"#, r#"{"tokens_in":null,"requests":2}"#, r#"{"requests":2}"#] {
            let some = usage(raw).unwrap();
            assert_eq!((some.requests, some.tokens_in, some.tokens_out), (Some(2), None, None), "{raw}");
        }
        // This is what a program writes when the service did not count.
        let zero = usage(r#"{"requests":2,"tokens_in":0,"tokens_cached":0,"tokens_out":0}"#).unwrap();
        assert_eq!((zero.requests, zero.tokens_in, zero.tokens_cached, zero.tokens_out), (Some(2), None, None, None));
        assert_eq!(usage(r#"{"requests":0,"tool_calls":0}"#).unwrap(), Usage::default());
        assert_eq!(usage(r#"{"requests":3,"tool_calls":0}"#).unwrap().tool_calls, Some(0));
        assert_eq!(Usage::read(Path::new("/nowhere/usage.json")), Ok(Usage::default()));
        for raw in [r#"{"tokens_in":"many"}"#, r#"{"tokens_in":-1}"#, "", "[1"] {
            assert!(usage(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn requests_add_up_unless_the_agent_counts_the_whole_session() {
        let one = Usage { tokens_in: Some(100), tokens_out: Some(5), ..Usage::default() };
        assert_eq!(one.and_then(one).tokens_in, Some(200));
        assert_eq!(one.and_then(Usage::default()).tokens_in, None, "half a sum would look too small");
        let total = usage(r#"{"tokens_in":180,"tokens_out":9,"session_total":true}"#).unwrap();
        assert_eq!(one.and_then(total).tokens_in, Some(180));
    }

    const TWO_REQUESTS: &str = r#"
id = "two"
level = "real"
group = "data_work"
title = "Two requests"
prompt = "Do it"
follow_up_prompts = ["Do it again"]
timeout_secs = 20
verify = 'grep -q "$PASS" "$ANSWER_FILE" || { echo "no luck"; exit 1; }'
"#;

    #[test]
    fn the_tables_show_the_range_the_passes_and_what_a_solved_task_costs() {
        let dir = tempfile::tempdir().unwrap();
        let task = crate::task::parse_task_toml(&TWO_REQUESTS.replace("$PASS", "done")).unwrap();
        // Solves every second round, and uses 100 + 100 tokens in and 10 + 10 out in every one.
        let half = agent(
            dir.path(),
            "half",
            r#"echo '{"tokens_in":100,"tokens_out":10}' > "$EVAL_USAGE_FILE"
[ "$EVAL_TURN" = 1 ] || { cd "$(dirname "$0")"; if mkdir seen 2>/dev/null; then echo done; else rmdir seen; echo no; fi; }"#,
        );
        // Reports the whole session: 100 after the first request, 250 after the second.
        let session = agent(
            dir.path(),
            "session",
            r#"[ "$EVAL_TURN" = 1 ] && n=100 || n=250
echo "{\"tokens_in\":$n,\"tokens_out\":10,\"session_total\":true}" > "$EVAL_USAGE_FILE"; echo done"#,
        );
        let silent = agent(dir.path(), "silent", "echo done");
        // Tells its tokens in one of two rounds.
        let sometimes = agent(
            dir.path(),
            "sometimes",
            r#"echo done; [ "$EVAL_TURN" = 1 ] || cd "$(dirname "$0")"
[ "$EVAL_TURN" = 1 ] || mkdir told 2>/dev/null || exit 0
echo '{"tokens_in":300,"tokens_out":50}' > "$EVAL_USAGE_FILE""#,
        );
        let run = AgentsRun { level: LevelFilter::Real, repeats: 2, jobs: 1, time_factor: 1.0 };
        let report = run_agents(&[half, session, silent, sometimes], &[task], &run).unwrap();
        let tasks: Vec<&TaskResult> = report.agents.iter().map(|a| &a.tasks[0]).collect();
        assert_eq!(tasks.iter().map(|t| t.tokens_in).collect::<Vec<_>>(), [Some(200), Some(250), None, Some(600)]);
        assert_eq!(tasks.iter().map(|t| t.runs_without_tokens).collect::<Vec<_>>(), [0, 0, 2, 1]);

        let text = format_agents_plain(&report);
        let row = |name: &str| {
            let line = text.lines().find(|line| line.starts_with(name)).unwrap_or_else(|| panic!("{name} in\n{text}"));
            line.split_whitespace().map(str::to_string).collect::<Vec<_>>()
        };
        // Two runs of 220 tokens for one solved task.
        assert_eq!(row("half")[..8], ["half", "1/2", "50.0%", "9-91%", "200", "unknown", "20", "440"]);
        assert_eq!(row("session")[7], "260");
        assert_eq!(row("silent")[4..8], ["unknown"; 4]);
        assert_eq!(row("sometimes")[7..9], ["over", "350"]);
        assert!(text.contains("sometimes: the tokens of 1 of 2 runs are unknown."), "{text}");
        assert!(!text.contains("silent: the tokens"), "{text}");
        assert_eq!(row("two"), "two 1 of 2 2 of 2 2 of 2 2 of 2".split(' ').collect::<Vec<_>>());

        let saved = serde_json::to_value(&report).unwrap();
        assert!(saved["agents"][2]["tasks"][0]["tokens_in"].is_null());
        assert_eq!(serde_json::from_value::<AgentsReport>(saved).unwrap(), report);
    }

    #[test]
    fn tasks_that_look_inside_eva_are_left_out() {
        let tasks = crate::builtin::builtin_tasks().unwrap();
        assert!(tasks.iter().any(fair));
        assert!(tasks.iter().filter(|t| !t.skills.is_empty()).all(|t| !fair(t)));
    }
}

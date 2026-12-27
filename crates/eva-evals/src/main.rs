//! Command-line runner for `eva-evals`.
#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use eva_endpoints::{is_loopback, normalise_address};
use eva_evals::{
    builtin_tasks_for_level, compare_reports_checked, format_comparison_plain,
    format_history_json, format_history_plain, format_report_json,
    format_report_plain_with_failures, format_task_detail_plain, format_window_sweep_json,
    format_window_sweep_plain, load_history_from_dir, load_tasks_from_dir, many, AgentsReport, EvalReport,
    EvalRunner, LevelFilter, RunConfig, TaskSpec, WindowSweepReport,
};
use eva_harness::{Model, OpenAiClient, OpenAiConfig, DEFAULT_WINDOW_TOKENS};
use eva_model_vertex::{ThinkingLevel, VertexClient, VertexConfig};
use eva_router::{Lane, LaneKind, LaneLimits};

#[derive(Debug, Parser)]
#[command(
    name = "eva-evals",
    version,
    about = "Run and compare repeatable evaluation tasks against Eva's harness."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Check the harness offline using scripted tasks in temporary folders.
    Smoke {
        /// Print the evaluation report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Run a task set through Eva's harness against an OpenAI-compatible server.
    Run {
        /// OpenAI-style server base URL (e.g. http://127.0.0.1:1234/v1).
        #[arg(long, required_unless_present = "vertex_project", conflicts_with = "vertex_project")]
        base_url: Option<String>,
        /// Use a Gemini model on Vertex AI in this Google Cloud project, through the Google
        /// sign-in on this computer. The project is never written to a report.
        #[arg(long)]
        vertex_project: Option<String>,
        /// Vertex AI location.
        #[arg(long, default_value = "global")]
        location: String,
        /// How hard the model thinks: low, medium, high, xhigh, max, or default for the model's own
        /// level. Without it a model on your own server gets the same level as in Eva.
        #[arg(long)]
        thinking: Option<String>,
        /// How many tasks to run at the same time.
        #[arg(long, default_value_t = 1)]
        jobs: usize,
        /// Model name sent to the server.
        #[arg(long)]
        model: String,
        /// Environment variable holding an optional API key (never printed).
        #[arg(long)]
        key_env: Option<String>,
        /// Assumed context window in tokens (comma-separated list runs several sizes in one go).
        #[arg(long, value_delimiter = ',', default_values_t = [DEFAULT_WINDOW_TOKENS])]
        window: Vec<usize>,
        /// Harness ideas to turn on (or off with no_ before the name), separated by commas.
        #[arg(long, value_delimiter = ',')]
        tuning: Vec<String>,
        /// Run every task this many times and report per-task pass counts and spread.
        #[arg(long, default_value_t = 1)]
        repeat: usize,
        /// Print saved answers, steps, and check failures for failed tasks after totals.
        #[arg(long)]
        show_failures: bool,
        /// Task set to run: basic, hard, all (both of those), real or long (these two need sh, git
        /// and python3; a long task may take half an hour).
        #[arg(long, default_value = "basic")]
        level: LevelFilter,
        /// Folder of TOML task files (defaults to the built-in tasks).
        #[arg(long)]
        tasks: Option<PathBuf>,
        /// Run only the tasks with these IDs, separated by commas.
        #[arg(long)]
        only: Option<String>,
        /// Allow connecting to a server that is not on this computer.
        #[arg(long)]
        allow_remote: bool,
        /// Output the report as JSON instead of plain words.
        #[arg(long)]
        json: bool,
        /// Save the JSON report to this file.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Run the same tasks through several command-line agents and compare the results.
    ///
    /// Each agent is a program that is started in the task's folder with the request as its only
    /// argument and prints its answer. Agents can change files and run commands: use programs you
    /// trust, and wrap them in a sandbox if they have none.
    Agents {
        /// An agent, written NAME=PROGRAM. Repeat it for every agent.
        #[arg(long = "agent", required = true)]
        agents: Vec<eva_evals::Agent>,
        /// Task set to run: basic, hard, all, real or long.
        #[arg(long, default_value = "real")]
        level: LevelFilter,
        /// Folder of TOML task files (defaults to the built-in tasks).
        #[arg(long)]
        tasks: Option<PathBuf>,
        /// Run only the tasks with these IDs, separated by commas.
        #[arg(long)]
        only: Option<String>,
        /// Run every task this many times with every agent.
        #[arg(long, default_value_t = 1)]
        repeat: usize,
        /// How many tasks to run at the same time.
        #[arg(long, default_value_t = 1)]
        jobs: usize,
        /// Multiply every time limit, for a slow model.
        #[arg(long, default_value_t = 1.0)]
        time_factor: f64,
        /// Output the report as JSON instead of plain words.
        #[arg(long)]
        json: bool,
        /// Save the JSON report to this file.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Measure the memory and threads of many agents that work at the same time.
    ///
    /// A scripted server on this computer gives every agent a long conversation and then answers
    /// slowly. No model and no account is used. Eva runs in temporary folders.
    Memory {
        /// The `eva-d` program to measure, with Work sessions and with helpers.
        #[arg(long, value_name = "PROGRAM", required_unless_present = "agents")]
        eva_d: Option<PathBuf>,
        /// Another agent to measure, written NAME=PROGRAM. It is started in a folder with the
        /// request as its only argument and finds the server's address in EVAL_SERVER.
        #[arg(long = "agent")]
        agents: Vec<eva_evals::Agent>,
        /// How many agents work at the same time (several numbers separated by commas).
        #[arg(long, value_delimiter = ',', default_values_t = [0, 1, 8, 32])]
        counts: Vec<usize>,
        /// Tokens in the conversation of each agent.
        #[arg(long, default_value_t = 100_000)]
        tokens: u64,
        /// How many requests the server answers at once. Without it, all of them.
        #[arg(long)]
        places: Option<usize>,
        /// Output the report as JSON instead of plain words.
        #[arg(long)]
        json: bool,
        /// Save the JSON report to this file.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// The scripted server of `memory`.
    #[command(hide = true)]
    SlowServer {
        #[arg(long)]
        tokens: u64,
        #[arg(long)]
        places: usize,
    },
    /// Compare two saved JSON evaluation reports task by task.
    ///
    /// Shows which tasks changed, what they used, and whether the difference is larger than chance.
    /// It also reads the reports of `eva-evals agents`.
    Compare {
        /// Baseline report JSON file.
        before: PathBuf,
        /// Candidate report JSON file.
        after: PathBuf,
        /// Which agent to take from the baseline report, when it holds several.
        #[arg(long, value_name = "NAME")]
        before_agent: Option<String>,
        /// Which agent to take from the candidate report, when it holds several.
        #[arg(long, value_name = "NAME")]
        after_agent: Option<String>,
        /// Compare reports even if they were run at different levels.
        #[arg(long)]
        force: bool,
        /// Output the comparison as JSON instead of plain words.
        #[arg(long)]
        json: bool,
    },
    /// Show the saved answer, ordered steps, and check details for one task in a report.
    Show {
        /// Saved JSON report file.
        report: PathBuf,
        /// Task ID to inspect (can also be passed with `--only`).
        id: Option<String>,
        /// Task ID to inspect.
        #[arg(long)]
        only: Option<String>,
        /// Output the task record as JSON instead of plain words.
        #[arg(long)]
        json: bool,
    },
    /// Show a chronological summary of every saved evaluation report in a folder.
    History {
        /// Folder containing saved JSON evaluation reports.
        folder: PathBuf,
        /// Output the history as JSON instead of plain words.
        #[arg(long)]
        json: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run_cli(cli) {
        Ok(output) => {
            print!("{output}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_cli(cli: Cli) -> Result<String, String> {
    match cli.command {
        Command::Smoke { json } => {
            let report = eva_evals::run_smoke()?;
            if json {
                return Ok(format!("{}\n", format_report_json(&report)?));
            }
            let details = report
                .tasks
                .iter()
                .map(|task| {
                    let status = if task.passed { "PASS" } else { "FAIL" };
                    format!("[{status}] {} ({} checks)", task.title, task.checks.len())
                })
                .collect::<Vec<_>>()
                .join("\n");
            Ok(format!(
                "Offline harness check · scripted practice tasks\n\
                 {details}\n\
                 {}/{} passed in temporary folders. No model server was contacted.\n",
                report.passed, report.total
            ))
        }
        Command::Run {
            base_url,
            vertex_project,
            location,
            thinking,
            jobs,
            model,
            key_env,
            window,
            tuning,
            repeat,
            show_failures,
            level,
            tasks,
            only,
            allow_remote,
            json,
            out,
        } => {
            if repeat == 0 {
                return Err("--repeat must be at least 1".to_string());
            }
            if window.is_empty() || window.iter().any(|&w| w == 0) {
                return Err("--window sizes must be positive integers".to_string());
            }

            let api_key = match key_env {
                Some(var_name) => {
                    let val = std::env::var(&var_name).map_err(|_| {
                        format!("environment variable '{var_name}' is not set")
                    })?;
                    let trimmed = val.trim().to_string();
                    if trimmed.is_empty() {
                        return Err(format!("environment variable '{var_name}' is empty"));
                    }
                    Some(trimmed)
                }
                None => None,
            };

            // What `eva run` starts from.
            let gone = eva_harness::HarnessTuning::gone(tuning.iter().map(String::as_str));
            let tuning = eva_harness::HarnessTuning::in_a_folder().with_all(tuning.iter().map(String::as_str))?;
            for notice in gone {
                eprintln!("{notice}");
            }
            let task_list = choose_tasks(level, tasks.as_deref(), only.as_deref())?;
            let (client, thinking) = connect(base_url, vertex_project, &location, &model, thinking, api_key, allow_remote)?;
            let client = client.as_ref();

            if window.len() == 1 {
                let runner = EvalRunner::new(RunConfig {
                    model_name: model,
                    level,
                    window_tokens: window[0],
                    jobs,
                    tuning,
                    thinking,
                    ..RunConfig::default()
                });
                let report = runner.run_tasks_repeated(&task_list, client, repeat)?;
                let json_text = format_report_json(&report)?;
                write_out_file(out.as_ref(), &json_text)?;

                if json {
                    Ok(format!("{json_text}\n"))
                } else {
                    Ok(format_report_plain_with_failures(&report, show_failures))
                }
            } else {
                let runner = EvalRunner::new(RunConfig {
                    model_name: model,
                    level,
                    window_tokens: window[0],
                    jobs,
                    tuning,
                    thinking,
                    ..RunConfig::default()
                });
                let sweep = runner.run_window_sweep(&task_list, client, &window, repeat)?;
                let json_text = format_window_sweep_json(&sweep)?;
                write_out_file(out.as_ref(), &json_text)?;

                if json {
                    Ok(format!("{json_text}\n"))
                } else {
                    Ok(format_window_sweep_plain(&sweep, show_failures))
                }
            }
        }
        Command::Agents { agents, level, tasks, only, repeat, jobs, time_factor, json, out } => {
            if repeat == 0 || !time_factor.is_finite() || time_factor <= 0.0 {
                return Err("--repeat and --time-factor must be more than 0".to_string());
            }
            let task_list = choose_tasks(level, tasks.as_deref(), only.as_deref())?;
            let run = eva_evals::AgentsRun { level, repeats: repeat, jobs, time_factor };
            let report = eva_evals::run_agents(&agents, &task_list, &run)?;
            let text = serde_json::to_string_pretty(&report)
                .map_err(|e| format!("could not write the report: {e}"))?;
            write_out_file(out.as_ref(), &text)?;
            Ok(if json { format!("{text}\n") } else { eva_evals::agents::format_agents_plain(&report) })
        }
        Command::Compare {
            before,
            after,
            before_agent,
            after_agent,
            force,
            json,
        } => {
            let before_report = read_report(&before, before_agent.as_deref(), "--before-agent")?;
            let after_report = read_report(&after, after_agent.as_deref(), "--after-agent")?;

            let cmp = compare_reports_checked(&before_report, &after_report, force)?;
            if json {
                let text = serde_json::to_string_pretty(&cmp)
                    .map_err(|e| format!("failed to format comparison JSON: {e}"))?;
                Ok(format!("{text}\n"))
            } else {
                Ok(format_comparison_plain(&cmp))
            }
        }
        Command::Show {
            report,
            id,
            only,
            json,
        } => {
            let target_id = match (only, id) {
                (Some(o), None) => o,
                (None, Some(i)) => i,
                (Some(o), Some(i)) if o == i => o,
                (Some(_), Some(_)) => {
                    return Err(
                        "specify the task id either positionally or with --only, not both"
                            .to_string(),
                    );
                }
                (None, None) => {
                    return Err(
                        "missing task id: pass `--only <task id>` (or `<task id>`)".to_string(),
                    );
                }
            };
            let raw = std::fs::read_to_string(&report)
                .map_err(|e| format!("cannot read '{}': {e}", report.display()))?;
            if let Ok(single) = serde_json::from_str::<EvalReport>(&raw) {
                let task = single.tasks.iter().find(|t| t.id == target_id).ok_or_else(|| {
                    let available: Vec<&str> = single.tasks.iter().map(|t| t.id.as_str()).collect();
                    let list = if available.is_empty() {
                        "(none)".to_string()
                    } else {
                        available.join(", ")
                    };
                    format!(
                        "no task with id '{target_id}' in '{}'; available task ids: {list}",
                        report.display()
                    )
                })?;
                if json {
                    let text = serde_json::to_string_pretty(task)
                        .map_err(|e| format!("failed to format task JSON: {e}"))?;
                    Ok(format!("{text}\n"))
                } else {
                    Ok(format_task_detail_plain(task))
                }
            } else if let Ok(sweep) = serde_json::from_str::<WindowSweepReport>(&raw) {
                let mut matches = Vec::new();
                for win in &sweep.windows {
                    if let Some(task) = win.tasks.iter().find(|t| t.id == target_id) {
                        matches.push((win.window_tokens, task));
                    }
                }
                if matches.is_empty() {
                    let mut available: Vec<&str> = Vec::new();
                    for win in &sweep.windows {
                        for t in &win.tasks {
                            if !available.contains(&t.id.as_str()) {
                                available.push(t.id.as_str());
                            }
                        }
                    }
                    let list = if available.is_empty() {
                        "(none)".to_string()
                    } else {
                        available.join(", ")
                    };
                    return Err(format!(
                        "no task with id '{target_id}' in '{}'; available task ids: {list}",
                        report.display()
                    ));
                }
                if json {
                    let payload: Vec<serde_json::Value> = matches
                        .into_iter()
                        .map(|(w, t)| serde_json::json!({ "window_tokens": w, "task": t }))
                        .collect();
                    let text = serde_json::to_string_pretty(&payload)
                        .map_err(|e| format!("failed to format task JSON: {e}"))?;
                    Ok(format!("{text}\n"))
                } else {
                    let mut out = String::new();
                    for (idx, (w, task)) in matches.into_iter().enumerate() {
                        if idx > 0 {
                            out.push('\n');
                        }
                        out.push_str(&format!("Window: {w} tokens\n"));
                        out.push_str(&format_task_detail_plain(task));
                    }
                    Ok(out)
                }
            } else {
                Err(format!(
                    "invalid report JSON in '{}': expected an evaluation report",
                    report.display()
                ))
            }
        }
        Command::Memory { eva_d, agents, counts, tokens, places, json, out } => {
            let measurer = std::env::current_exe().map_err(|e| format!("cannot find this program: {e}"))?;
            ctrlc::set_handler(many::stop).map_err(|e| format!("cannot listen for Ctrl-C: {e}"))?;
            if !json {
                print!("{}", many::format_heading());
            }
            let run = many::ManyRun { eva_d, agents, counts, tokens, places, measurer };
            let report = many::run_many(&run, |row| {
                if !json {
                    print!("{}", many::format_row(row));
                }
            })?;
            let text = serde_json::to_string_pretty(&report).map_err(|e| format!("failed to format the report: {e}"))?;
            write_out_file(out.as_ref(), &text)?;
            Ok(if json { format!("{text}\n") } else { many::format_costs(&report) })
        }
        Command::SlowServer { tokens, places } => many::slow_server(tokens, places).map(|()| String::new()),
        Command::History { folder, json } => {
            let history = load_history_from_dir(&folder)?;
            if json {
                let text = format_history_json(&history)?;
                Ok(format!("{text}\n"))
            } else {
                Ok(format_history_plain(&history))
            }
        }
    }
}

/// Read a report of `run`, or the report of one agent from a file of `agents`.
fn read_report(path: &Path, agent: Option<&str>, option: &str) -> Result<EvalReport, String> {
    let file = path.display();
    let raw = std::fs::read_to_string(path).map_err(|e| format!("cannot read '{file}': {e}"))?;
    let mut report = match serde_json::from_str(&raw) {
        Ok(AgentsReport { agents, .. }) => choose_agent(agents, agent)
            .map_err(|names| format!("choose one agent of '{file}' with {option}: {names}"))?,
        Err(_) if agent.is_some() => {
            return Err(format!("'{file}' is not a report of `eva-evals agents`: leave out {option}"));
        }
        Err(_) => serde_json::from_str(&raw).map_err(|e| format!("invalid report JSON in '{file}': {e}"))?,
    };
    report.forget_uncounted_tool_calls();
    Ok(report)
}

/// The agent with this name, or the only one. Otherwise the names there are.
fn choose_agent(mut agents: Vec<EvalReport>, name: Option<&str>) -> Result<EvalReport, String> {
    let found = match name {
        Some(name) => agents.iter().position(|a| a.model == name),
        None => (agents.len() == 1).then_some(0),
    };
    found
        .map(|index| agents.swap_remove(index))
        .ok_or_else(|| agents.iter().map(|a| a.model.as_str()).collect::<Vec<_>>().join(", "))
}

fn write_out_file(out: Option<&PathBuf>, contents: &str) -> Result<(), String> {
    if let Some(out_path) = out {
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    format!("cannot create folder for '{}': {e}", out_path.display())
                })?;
            }
        }
        std::fs::write(out_path, contents)
            .map_err(|e| format!("cannot write report to '{}': {e}", out_path.display()))?;
    }
    Ok(())
}

/// Normalize `raw` and refuse non-loopback hosts unless `allow_remote` is true.
fn choose_tasks(level: LevelFilter, folder: Option<&Path>, only: Option<&str>) -> Result<Vec<TaskSpec>, String> {
    let mut tasks = match folder {
        Some(dir) => {
            let loaded: Vec<_> =
                load_tasks_from_dir(dir)?.into_iter().filter(|t| level.matches(t.level)).collect();
            if loaded.is_empty() {
                return Err(format!("no tasks in '{}' match level '{level}'", dir.display()));
            }
            loaded
        }
        None => builtin_tasks_for_level(level)?,
    };
    if let Some(only) = only {
        let wanted: Vec<&str> = only.split(',').map(str::trim).filter(|id| !id.is_empty()).collect();
        if let Some(missing) = wanted.iter().find(|id| !tasks.iter().any(|t| t.id == **id)) {
            return Err(format!("no task found with id '{missing}'"));
        }
        tasks.retain(|t| wanted.contains(&t.id.as_str()));
    }
    Ok(tasks)
}

/// The model to measure, and how hard it thinks in words for the report.
fn connect(
    base_url: Option<String>,
    vertex_project: Option<String>,
    location: &str,
    model: &str,
    thinking: Option<String>,
    api_key: Option<String>,
    allow_remote: bool,
) -> Result<(Box<dyn Model>, String), String> {
    if let Some(base_url) = base_url {
        let base_url = validate_base_url(&base_url, allow_remote)?;
        let mut config = OpenAiConfig::new(&base_url, model);
        let (level, least, words) = level_for(&base_url, model, api_key.as_deref(), thinking);
        if let Some(key) = api_key {
            config = config.with_api_key(key);
        }
        if !level.is_empty() {
            config = config.with_reasoning_effort(level);
        }
        if let Some(least) = least {
            config = config.with_least_effort(least);
        }
        return Ok((Box::new(OpenAiClient::new(config)), words));
    }
    let project = vertex_project.ok_or("name a server with --base-url or a project with --vertex-project")?;
    let mut config = VertexConfig::new(project, model).with_location(location);
    let words = thinking.clone().unwrap_or_default();
    if let Some(level) = thinking {
        config = config.with_thinking_level(ThinkingLevel::parse(&level).map_err(|e| e.to_string())?);
    }
    VertexClient::with_default_gcloud(config).map(|c| (Box::new(c) as Box<dyn Model>, words)).map_err(|e| e.to_string())
}

/// The level to ask an OpenAI-compatible server for, the lowest one it lists, and words for the
/// report. A person's own server gets what Eva would ask it for.
fn level_for(base_url: &str, model: &str, key: Option<&str>, wanted: Option<String>) -> (String, Option<String>, String) {
    let wanted = wanted.unwrap_or_default();
    let lane = Lane {
        id: String::new(),
        label: String::new(),
        enabled: true,
        kind: LaneKind::OpenAi {
            base_url: base_url.into(),
            model: model.into(),
            api_key: key.unwrap_or_default().into(),
            service: String::new(),
        },
        purposes: Vec::new(),
        limits: LaneLimits { thinking_level: wanted.clone(), ..Default::default() },
        read_only: false,
    };
    match eva_turns::effort_on_own_server(&lane) {
        Some((effort, least)) => (effort.level.clone(), least, effort.to_string()),
        None if matches!(wanted.as_str(), "auto" | "default") => (String::new(), None, "The model's own".into()),
        None => (wanted.clone(), None, wanted),
    }
}

fn validate_base_url(raw: &str, allow_remote: bool) -> Result<String, String> {
    let normalized = normalise_address(raw).map_err(|e| e.to_string())?;
    let host = extract_host(&normalized)
        .ok_or_else(|| format!("could not determine host in address '{normalized}'"))?;
    if !is_loopback(&host) && !allow_remote {
        return Err(format!(
            "refusing remote address '{normalized}': pass --allow-remote to allow servers not on this computer"
        ));
    }
    Ok(normalized)
}

fn extract_host(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split('/').next()?;
    if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, _) = bracketed.split_once(']')?;
        return Some(host.to_string());
    }
    if let Some((host, _)) = authority.rsplit_once(':') {
        if !host.contains(':') {
            return Some(host.to_string());
        }
    }
    Some(authority.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_report_names_the_level_a_server_is_asked_for() {
        // Nothing listens there, so only what was chosen is known.
        let own = "http://127.0.0.1:9/v1";
        let level = |url, wanted: Option<&str>| level_for(url, "demo", None, wanted.map(String::from));
        assert_eq!(level(own, Some("high")), ("high".into(), None, "High, as chosen".into()));
        assert_eq!(level(own, Some("default")), (String::new(), None, "The model's own".into()));
        assert_eq!(level(own, None), (String::new(), None, "The model's own".into()));
        assert_eq!(level("https://openrouter.ai/api/v1", Some("max")), ("max".into(), None, "max".into()));
        assert_eq!(level("https://openrouter.ai/api/v1", Some("default")), (String::new(), None, "The model's own".into()));
        assert_eq!(level("https://openrouter.ai/api/v1", None), (String::new(), None, String::new()));
    }

    #[test]
    fn rejects_remote_address_without_flag() {
        let err = validate_base_url("https://api.example.com/v1", false).unwrap_err();
        assert!(err.contains("--allow-remote"), "unexpected error: {err}");
    }

    #[test]
    fn allows_loopback_addresses_without_flag() {
        assert_eq!(
            validate_base_url("http://127.0.0.1:1234/v1", false).unwrap(),
            "http://127.0.0.1:1234/v1"
        );
        assert_eq!(
            validate_base_url("http://localhost:11434/v1", false).unwrap(),
            "http://localhost:11434/v1"
        );
        assert_eq!(
            validate_base_url("http://[::1]:8080/v1", false).unwrap(),
            "http://[::1]:8080/v1"
        );
    }

    #[test]
    fn allows_remote_https_with_flag() {
        assert_eq!(
            validate_base_url("https://api.example.com/v1", true).unwrap(),
            "https://api.example.com/v1"
        );
    }

    #[test]
    fn rejects_remote_plain_http_even_with_flag() {
        let err = validate_base_url("http://api.example.com/v1", true).unwrap_err();
        assert!(
            err.to_ascii_lowercase().contains("plain http"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn cli_parses_run_compare_and_show_arguments() {
        let parsed = Cli::try_parse_from([
            "eva-evals",
            "run",
            "--base-url",
            "http://127.0.0.1:8080/v1",
            "--model",
            "demo-model",
            "--key-env",
            "DEMO_API_KEY",
            "--window",
            "8000,16000,32000",
            "--repeat",
            "5",
            "--show-failures",
            "--only",
            "find_port",
            "--json",
            "--out",
            "report.json",
        ])
        .unwrap();

        match parsed.command {
            Command::Run {
                base_url,
                model,
                key_env,
                window,
                repeat,
                show_failures,
                only,
                allow_remote,
                json,
                out,
                ..
            } => {
                assert_eq!(base_url.as_deref(), Some("http://127.0.0.1:8080/v1"));
                assert_eq!(model, "demo-model");
                assert_eq!(key_env.as_deref(), Some("DEMO_API_KEY"));
                assert_eq!(window, vec![8000, 16000, 32000]);
                assert_eq!(repeat, 5);
                assert!(show_failures);
                assert_eq!(only.as_deref(), Some("find_port"));
                assert!(!allow_remote);
                assert!(json);
                assert_eq!(out, Some(PathBuf::from("report.json")));
            }
            _ => panic!("expected Run subcommand"),
        }

        let cmp = Cli::try_parse_from(["eva-evals", "compare", "a.json", "b.json"]).unwrap();
        match cmp.command {
            Command::Compare {
                before,
                after,
                force,
                json,
                ..
            } => {
                assert_eq!(before, PathBuf::from("a.json"));
                assert_eq!(after, PathBuf::from("b.json"));
                assert!(!force);
                assert!(!json);
            }
            _ => panic!("expected Compare subcommand"),
        }

        let cmp_forced =
            Cli::try_parse_from(["eva-evals", "compare", "--force", "a.json", "b.json"]).unwrap();
        match cmp_forced.command {
            Command::Compare { force, .. } => assert!(force),
            _ => panic!("expected Compare subcommand"),
        }

        let run_hard = Cli::try_parse_from([
            "eva-evals",
            "run",
            "--base-url",
            "http://127.0.0.1:8080/v1",
            "--model",
            "demo-model",
            "--level",
            "hard",
        ])
        .unwrap();
        match run_hard.command {
            Command::Run { level, .. } => assert_eq!(level, LevelFilter::Hard),
            _ => panic!("expected Run subcommand"),
        }

        let show = Cli::try_parse_from(["eva-evals", "show", "report.json", "find_port"]).unwrap();
        match show.command {
            Command::Show {
                report,
                id,
                only,
                json,
            } => {
                assert_eq!(report, PathBuf::from("report.json"));
                assert_eq!(id.as_deref(), Some("find_port"));
                assert_eq!(only, None);
                assert!(!json);
            }
            _ => panic!("expected Show subcommand"),
        }

        let show_only =
            Cli::try_parse_from(["eva-evals", "show", "report.json", "--only", "find_port"])
                .unwrap();
        match show_only.command {
            Command::Show {
                report,
                id,
                only,
                json,
            } => {
                assert_eq!(report, PathBuf::from("report.json"));
                assert_eq!(id, None);
                assert_eq!(only.as_deref(), Some("find_port"));
                assert!(!json);
            }
            _ => panic!("expected Show subcommand"),
        }

        let hist = Cli::try_parse_from(["eva-evals", "history", "reports", "--json"]).unwrap();
        match hist.command {
            Command::History { folder, json } => {
                assert_eq!(folder, PathBuf::from("reports"));
                assert!(json);
            }
            _ => panic!("expected History subcommand"),
        }
    }

    #[test]
    fn missing_key_env_error_never_prints_secrets() {
        let cli = Cli::try_parse_from([
            "eva-evals",
            "run",
            "--base-url",
            "http://127.0.0.1:8080/v1",
            "--model",
            "demo-model",
            "--key-env",
            "EVA_EVALS_DEFINITELY_UNSET_KEY_12345",
        ])
        .unwrap();
        let err = run_cli(cli).unwrap_err();
        assert!(err.contains("EVA_EVALS_DEFINITELY_UNSET_KEY_12345"));
    }
}

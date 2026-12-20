//! Command-line runner for `eva-evals`.
#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use eva_endpoints::{is_loopback, normalise_address};
use eva_evals::{
    builtin_tasks_for_level, compare_reports_checked, format_comparison_plain,
    format_history_json, format_history_plain, format_report_json,
    format_report_plain_with_failures, format_task_detail_plain, format_window_sweep_json,
    format_window_sweep_plain, load_history_from_dir, load_tasks_from_dir, EvalReport, EvalRunner,
    LevelFilter, RunConfig, WindowSweepReport,
};
use eva_harness::{OpenAiClient, OpenAiConfig, DEFAULT_WINDOW_TOKENS};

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
        #[arg(long)]
        base_url: String,
        /// Model name sent to the server.
        #[arg(long)]
        model: String,
        /// Environment variable holding an optional API key (never printed).
        #[arg(long)]
        key_env: Option<String>,
        /// Assumed context window in tokens (comma-separated list runs several sizes in one go).
        #[arg(long, value_delimiter = ',', default_values_t = [DEFAULT_WINDOW_TOKENS])]
        window: Vec<usize>,
        /// Run every task this many times and report per-task pass counts and spread.
        #[arg(long, default_value_t = 1)]
        repeat: usize,
        /// Print saved answers, steps, and check failures for failed tasks after totals.
        #[arg(long)]
        show_failures: bool,
        /// Task difficulty level to run: basic, hard, or all (default: basic).
        #[arg(long, default_value = "basic")]
        level: LevelFilter,
        /// Folder of TOML task files (defaults to the built-in tasks).
        #[arg(long)]
        tasks: Option<PathBuf>,
        /// Run only the task with this ID.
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
    /// Compare two saved JSON evaluation reports task by task.
    Compare {
        /// Baseline report JSON file.
        before: PathBuf,
        /// Candidate report JSON file.
        after: PathBuf,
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
            model,
            key_env,
            window,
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

            let normalized_url = validate_base_url(&base_url, allow_remote)?;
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

            let mut task_list = match tasks {
                Some(dir) => {
                    let loaded: Vec<_> = load_tasks_from_dir(&dir)?
                        .into_iter()
                        .filter(|t| level.matches(t.level))
                        .collect();
                    if loaded.is_empty() {
                        return Err(format!(
                            "no tasks in '{}' match level '{level}'",
                            dir.display()
                        ));
                    }
                    loaded
                }
                None => builtin_tasks_for_level(level)?,
            };
            if let Some(ref only_id) = only {
                task_list.retain(|t| t.id == *only_id);
                if task_list.is_empty() {
                    return Err(format!("no task found with id '{only_id}'"));
                }
            }

            let mut client_cfg = OpenAiConfig::new(normalized_url, model.clone());
            if let Some(key) = api_key {
                client_cfg = client_cfg.with_api_key(key);
            }
            let client = OpenAiClient::new(client_cfg);

            if window.len() == 1 {
                let runner = EvalRunner::new(RunConfig {
                    model_name: model,
                    level,
                    window_tokens: window[0],
                    ..RunConfig::default()
                });
                let report = runner.run_tasks_repeated(&task_list, &client, repeat)?;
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
                    ..RunConfig::default()
                });
                let sweep = runner.run_window_sweep(&task_list, &client, &window, repeat)?;
                let json_text = format_window_sweep_json(&sweep)?;
                write_out_file(out.as_ref(), &json_text)?;

                if json {
                    Ok(format!("{json_text}\n"))
                } else {
                    Ok(format_window_sweep_plain(&sweep, show_failures))
                }
            }
        }
        Command::Compare {
            before,
            after,
            force,
            json,
        } => {
            let before_raw = std::fs::read_to_string(&before)
                .map_err(|e| format!("cannot read '{}': {e}", before.display()))?;
            let after_raw = std::fs::read_to_string(&after)
                .map_err(|e| format!("cannot read '{}': {e}", after.display()))?;

            let before_report: EvalReport = serde_json::from_str(&before_raw)
                .map_err(|e| format!("invalid report JSON in '{}': {e}", before.display()))?;
            let after_report: EvalReport = serde_json::from_str(&after_raw)
                .map_err(|e| format!("invalid report JSON in '{}': {e}", after.display()))?;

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
                assert_eq!(base_url, "http://127.0.0.1:8080/v1");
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

//! What `eva run --help` tells a script or another agent: an example, who is asked, the exit codes
//! and the fields of `--json`. A test holds it against the code and docs/commands.md.

use super::run::{EXIT_BAD_ARGUMENTS, EXIT_CHECK_FAILED, EXIT_ERROR, EXIT_LIMIT, EXIT_NOT_ALLOWED, EXIT_STOPPED};
use super::EXIT_AUTH_ERROR;

const EXITS: [(u8, &str); 8] = [
    (0, "Finished. With --check: the check passed"),
    (EXIT_ERROR, "Something went wrong. `error` says what"),
    (EXIT_BAD_ARGUMENTS, "A wrong option (then there is no JSON), no task, or a file that cannot go along"),
    (EXIT_AUTH_ERROR, "The key or the sign-in of the model service is missing, expired or refused"),
    (EXIT_LIMIT, "Stopped at a limit. The work until then is kept"),
    (EXIT_NOT_ALLOWED, "Finished, but a step was not allowed. `refused` names it. Never with --check"),
    (EXIT_CHECK_FAILED, "Finished, but the check still fails"),
    (EXIT_STOPPED, "Stopped with Ctrl+C or TERM"),
];

const FIELDS: [(&str, &str); 17] = [
    ("type", "`result`"),
    ("answer", "The last answer of the model"),
    ("stop_reason", "completed, max_steps, no_progress, length_limit, cancelled or error"),
    ("steps", "Replies of the model"),
    ("tool_calls", "Tools it started"),
    ("helpers_started", "Helpers that started across all check rounds"),
    ("verification", "With --verify-with, the test and its results before and after the edit"),
    ("planning_decision", "With --auto-plan, solo, plan or fallback_solo"),
    ("usage", "requests, tokens_in, tokens_cached, tokens_out"),
    ("refused", "Steps that were not allowed, [] when there were none"),
    ("session_id", "For --session. null when the chat could not be saved"),
    ("session", "Short ID for eva resume and --session"),
    ("resume", "Command to continue this conversation"),
    ("model", "The model that answered"),
    ("checks", "Every run of --check: passed, exit_code, timed_out, output"),
    ("thinking", "The thinking level, for a model on your own server"),
    ("error", "What went wrong, only when the run failed"),
];

const ENVIRONMENT: &str = "Environment:\n  EVA_ENDPOINT_KEY  API key sent when contacting a model server that requires one.";

/// The end of `eva run -h`.
pub(crate) fn short() -> String {
    format!("{ENVIRONMENT}\n\nAn example for scripts, the exit codes and the fields of --json: eva run --help")
}

/// The end of `eva run --help`.
pub(crate) fn long() -> String {
    let rows = |rows: Vec<(String, &str)>, wide: usize| rows.iter().map(|(name, what)| format!("\n  {name:<wide$}  {what}")).collect::<String>();
    let exits = rows(EXITS.iter().map(|(code, what)| (code.to_string(), *what)).collect(), 3);
    let fields = rows(FIELDS.iter().map(|(name, what)| (name.to_string(), *what)).collect(), 11);
    format!(
        "{ENVIRONMENT}

For a script or another agent:
  eva run --json --check \"cargo test\" \"Repair the date parser\"
  eva run --json --session ID \"Which line did you change, and why?\"
  Take ID from `session_id` in the first answer. Standard output holds the JSON and nothing else.

A step that needs a yes:
  With --json, or without a terminal, Eva asks nobody and never waits for a yes. The step is
  refused, she goes on without it, and `refused` names it. Look there after exit code 0 too.
  A person decides what she may do: eva level, --ask, --allow.

Exit codes:{exits}

Fields of --json:{fields}

eva -p \"TASK\" does the same as eva run \"TASK\", with the same output and exit codes, but takes only
the options that eva help all lists for eva alone. Use --ask to choose when Eva asks and -r ID
for --session ID. To use --lane, start with eva run."
    )
}

#[cfg(test)]
mod tests {
    use super::super::run::filled_report;
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_help_the_code_and_the_docs_say_the_same() {
        let mut command = crate::Cli::command();
        command.build();
        let run = command.find_subcommand("run").unwrap();
        let help = run.clone().render_long_help().to_string();
        let brief = run.clone().render_help().to_string();
        assert!(help.ends_with(&format!("{}\n", long())) && brief.contains("eva run --help"), "{brief}");
        assert!(long().lines().all(|line| line.chars().count() <= 100), "a line is too long for a window");

        let report = filled_report();
        let given: Vec<&str> = report.as_object().unwrap().keys().map(String::as_str).collect();
        let mut told: Vec<&str> = FIELDS.iter().map(|(name, _)| *name).collect();
        told.sort_unstable();
        assert_eq!(given, told);
        for part in ["usage", "checks"] {
            let given = if part == "checks" { &report[part][0] } else { &report[part] };
            let (_, what) = FIELDS.iter().find(|(name, _)| *name == part).unwrap();
            assert!(given.as_object().unwrap().keys().all(|name| what.contains(name.as_str())), "{part}: {what}");
        }
        for option in ["--json", "--check", "--session", "--ask", "--allow", "--lane"] {
            assert!(help.contains(&format!("      {option}")), "{option}");
        }
    }

    #[cfg(feature = "full")]
    /// The agent alone comes without this file.
    #[test]
    fn the_docs_have_the_same_codes_and_fields() {
        let docs = include_str!("../../../../docs/commands.md");
        let part = docs.split("### `eva run`").nth(1).unwrap().split("\n### ").next().unwrap();
        let table = |head: &str| -> Vec<&str> {
            let rows = part.split(head).nth(1).unwrap().lines().skip(2).take_while(|line| line.starts_with('|'));
            rows.flat_map(|row| row.split('|').nth(1).unwrap().split('`').skip(1).step_by(2)).collect()
        };
        let codes: Vec<String> = EXITS.iter().map(|(code, _)| code.to_string()).collect();
        assert_eq!(table("| Code | Meaning |"), codes);
        let fields: Vec<&str> = FIELDS.iter().map(|(name, _)| *name).collect();
        assert_eq!(table("| Field | Meaning |"), fields);
    }
}

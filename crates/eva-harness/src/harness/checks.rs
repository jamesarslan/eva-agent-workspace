//! Whether a command or a file read counts as checking a change.

use serde_json::Value;

/// Text for people. Nothing runs it, so there is nothing to check.
const PROSE: &[&str] = &["md", "markdown", "mdx", "rst", "adoc", "txt", "log", "csv", "tsv"];
/// Settings and markup, where reading the change again is a check.
const READ_TO_CHECK: &[&str] =
    &["json", "toml", "yaml", "yml", "ini", "cfg", "conf", "env", "xml", "svg", "html", "css"];

/// Programs that show or move things. Whether they work or fail says nothing about a change.
const NO_CHECK: &[&str] = &[
    "awk", "cat", "chmod", "cmp", "cp", "date", "diff", "echo", "egrep", "file", "find", "git", "grep", "head", "ls",
    "mkdir", "mktemp", "mv", "nl", "pwd", "rg", "rm", "sed", "sleep", "stat", "tail", "test", "touch", "tree", "wc", "which",
];

/// Whether a call of `run_command` can show that something works. Programs that only show or move
/// things cannot.
pub fn can_check(args: &Value) -> bool {
    !checks_nothing(args)
}

/// Whether reading a changed file again is enough of a check, because nothing runs it.
pub fn reading_checks(file: &str) -> bool {
    has_ending(file, PROSE) || has_ending(file, READ_TO_CHECK)
}

fn checks_nothing(args: &Value) -> bool {
    let program = args.get("program").and_then(Value::as_str).unwrap_or_default();
    match (program, args.get("args").and_then(Value::as_array).map(Vec::as_slice)) {
        ("sh" | "bash", Some([flag, line])) if flag == "-c" => line_checks_nothing(line.as_str().unwrap_or_default()),
        _ => program_checks_nothing(program),
    }
}

/// Whether every program on a line for a shell checks nothing. A sign inside quotes can only
/// make this say that one does.
fn line_checks_nothing(line: &str) -> bool {
    let line = line.replace("2>&1", "");
    let mut commands = line.split(['\n', ';', '|', '&']).map(str::trim).filter(|command| !command.is_empty());
    commands.all(|command| command == "cd" || command.starts_with("cd ") || program_checks_nothing(command))
}

fn program_checks_nothing(command: &str) -> bool {
    // In `log=$(mktemp)` the program is inside.
    let inside = command.split_once("=$(").filter(|(name, _)| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    let command = inside.map_or(command, |(_, inside)| inside);
    let program = command.split_whitespace().next().unwrap_or_default().trim_end_matches(')');
    NO_CHECK.contains(&program.rsplit(['/', '\\']).next().unwrap_or(program))
}

fn has_ending(file: &str, endings: &[&str]) -> bool {
    file.rsplit_once('.').is_some_and(|(_, ending)| endings.contains(&ending.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_line_for_a_shell_checks_something_when_one_of_its_programs_does() {
        for (line, nothing) in [
            ("ls -la", true),
            ("cd sub && cat a.rs | head -5 2>&1; echo ok", true),
            ("/bin/ls\ngit status &", true),
            ("cd sub && cargo test 2>&1 | tail -5", false),
            ("ls; ./check.sh", false),
            ("echo 'a; b'", false),
            ("log=$(mktemp); ls > \"$log\"; tail \"$log\"", true),
            ("log=$(mktemp); cargo test > \"$log\"; tail \"$log\"", false),
            ("lines=$(./count.sh); echo \"$lines\"", false),
        ] {
            assert_eq!(checks_nothing(&json!({ "program": "sh", "args": ["-c", line] })), nothing, "{line}");
        }
        assert!(!checks_nothing(&json!({ "program": "sh", "args": ["ls"] })), "a script of that name");
        assert!(checks_nothing(&json!({ "program": "ls", "args": ["-c", "cargo test"] })));
    }
}

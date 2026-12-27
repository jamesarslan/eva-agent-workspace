//! A command as a person reads it in the line of a step: the part that says what it does.

use serde_json::Value;

use crate::phrases::clip_phrase;
use crate::tools::command::is_shell_program;

/// The screen cuts it to its own width.
const MOST_CHARS: usize = 120;
/// A longer path is shown by its end.
const LONGEST_PATH: usize = 30;

/// The command of a `run_command` call without the shell around it, the steps that only prepare
/// it, and the start of long paths.
pub fn shown_command(args: &Value) -> String {
    let program = args["program"].as_str().map(str::trim).filter(|program| !program.is_empty());
    let words = args["args"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|word| !word.is_empty());
    let words: Vec<&str> = words.collect();
    let line = match (program, words.as_slice()) {
        // `cmd` takes all that follows as one line.
        (Some(shell), [flags, line @ ..]) if is_shell_program(shell) && flags.eq_ignore_ascii_case("/c") && !line.is_empty() => {
            part_that_matters(&line.join(" ")).to_string()
        }
        (Some(shell), [flags, line, ..]) if is_shell_program(shell) && takes_a_line(flags) => part_that_matters(line).to_string(),
        (program, words) => [&[program.unwrap_or("a command")], words].concat().join(" "),
    };
    let line: Vec<String> = line.split_whitespace().map(with_short_path).collect();
    clip_phrase(&line.join(" "), MOST_CHARS)
}

/// `-c`, `-lc` and `/C`.
fn takes_a_line(flags: &str) -> bool {
    flags.strip_prefix(['-', '/']).is_some_and(|flags| flags.ends_with(['c', 'C']) && !flags.starts_with('-'))
}

/// A line for a shell without what comes before its first real command.
fn part_that_matters(line: &str) -> &str {
    let mut rest = line.trim();
    loop {
        let word = rest.split_whitespace().next().unwrap_or_default();
        let end = match word {
            _ if word.starts_with('#') => rest.find('\n'),
            "cd" | "set" | "export" | "unset" | "source" | "." => end_of_command(rest),
            _ if is_assignment(word) => Some(word.len()).filter(|end| *end < rest.len()),
            _ => None,
        };
        let next = end.map_or("", |end| rest[end..].trim_start_matches(|c: char| c.is_whitespace() || "&|;".contains(c)));
        if next.is_empty() {
            break;
        }
        rest = next;
    }
    inside_another_shell(rest).map_or_else(|| without_log(rest), part_that_matters)
}

/// `log=$(mktemp); make > "$log" 2>&1; tail "$log"` is `make`: the rest only keeps and shows what it
/// said. A line that does anything else is left as it is.
fn without_log(line: &str) -> &str {
    let parts = || {
        let (name, rest) = line.split_once("=$(mktemp")?;
        let (_, rest) = rest.split_once(')')?;
        let command = rest.trim_start().strip_prefix(';').or_else(|| rest.trim_start().strip_prefix("&&"))?.trim_start();
        let files = [format!("\"${name}\""), format!("\"${{{name}}}\""), format!("${name}")];
        let at = command.find('>')?;
        let behind = command[at + 1..].trim_start();
        let after = files.iter().find_map(|file| behind.strip_prefix(file.as_str()))?.trim_start();
        let after = after.strip_prefix("2>&1").unwrap_or(after);
        let shows = |part: &str| {
            let word = part.split_whitespace().next().unwrap_or_default();
            let quiet = !part.contains(['>', '|', '`', '&']) && !part.contains("$(");
            word.is_empty() || (quiet && (word == "echo" || word.starts_with("code=$?") || (matches!(word, "tail" | "head" | "cat" | "grep" | "rm") && files.iter().any(|file| part.ends_with(file.as_str())))))
        };
        let shown = command[..at].trim_end_matches(|c: char| c.is_whitespace() || c == '&');
        (!shown.is_empty() && !shown.contains([';', '\n']) && after.split([';', '\n']).all(|part| shows(part.trim()))).then_some(shown)
    };
    parts().unwrap_or(line)
}

fn end_of_command(line: &str) -> Option<usize> {
    [line.find("&&"), line.find("||"), line.find(';'), line.find('\n')].into_iter().flatten().min()
}

/// `NAME=value` with a value that ends with the word.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, value)| {
        !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !value.contains(['"', '\'', '(', '`'])
    })
}

/// The line that `bash -c '…'` gets when nothing comes after it.
fn inside_another_shell(line: &str) -> Option<&str> {
    let (shell, rest) = line.split_once(' ')?;
    let (flags, rest) = rest.trim_start().split_once(' ')?;
    let quote = rest.chars().next().filter(|c| ['"', '\''].contains(c))?;
    let inside = rest.trim().strip_prefix(quote)?.strip_suffix(quote)?;
    (is_shell_program(shell) && takes_a_line(flags) && !inside.contains(quote)).then_some(inside)
}

/// `word` with only the last two names of a long path in it.
fn with_short_path(word: &str) -> String {
    let begins = |(at, _): &(usize, &str)| *at == 0 || word[..*at].ends_with(['=', '"', '\'', '(', ':', '>', '<']);
    let Some((start, _)) = word.match_indices('/').find(begins) else { return word.to_string() };
    let end = word[start..].find(['"', '\'', ')', ';', ',', ':']).map_or(word.len(), |len| start + len);
    let path = word[start..end].trim_end_matches('/');
    let names: Vec<&str> = path.split('/').collect();
    if path.chars().count() <= LONGEST_PATH || names.len() < 4 {
        return word.to_string();
    }
    format!("{}…/{}{}", &word[..start], names[names.len() - 2..].join("/"), &word[start + path.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_part_that_matters_is_shown() {
        let sh = |line: &str| shown_command(&json!({"program": "sh", "args": ["-c", line]}));
        for (line, shown) in [
            ("cargo test -p demo 2>&1 | tail -5", "cargo test -p demo 2>&1 | tail -5"),
            ("cd /home/user/work/demo-repo/crates/demo && cargo test", "cargo test"),
            ("set -euo pipefail\n# look first\nexport A=1; EVA_HOME=/tmp/x B=2 make demo\nmake more", "make demo make more"),
            ("/home/user/work/demo-repo/target/debug/demo --out=/home/user/work/demo-repo/target/out.txt", "…/debug/demo --out=…/target/out.txt"),
            ("/bin/bash -c ' cat << \"EOF\" > /tmp/a.sh\nsleep 1\nEOF'", "cat << \"EOF\" > /tmp/a.sh sleep 1 EOF"),
            ("log=$(mktemp); python3 -m unittest discover -v > \"$log\" 2>&1; echo \"exit=$? log=$log\"; tail -n 40 \"$log\"", "python3 -m unittest discover -v"),
            ("cd demo && L=$(mktemp) && make >$L 2>&1; cat $L", "make"),
            // Nothing that does more is hidden.
            ("log=$(mktemp); make > \"$log\" 2>&1; rm -rf notes", "log=$(mktemp); make > \"$log\" 2>&1; rm -rf notes"),
            ("log=$(mktemp); make > \"$log\"; tail \"$log\" | sh", "log=$(mktemp); make > \"$log\"; tail \"$log\" | sh"),
            ("log=$(mktemp); rm a; make > \"$log\"", "log=$(mktemp); rm a; make > \"$log\""),
            ("cd /tmp", "cd /tmp"),
            ("A=1", "A=1"),
            ("A=\"b c\" make", "A=\"b c\" make"),
            ("git diff -- /etc/hosts", "git diff -- /etc/hosts"),
        ] {
            assert_eq!(sh(line), shown, "{line}");
        }
        let bash = json!({"program": "/bin/bash", "args": ["-lc", "npm test"]});
        assert_eq!(shown_command(&bash), "npm test");
        let cmd = json!({"program": "cmd", "args": ["/C", "echo", "a", "b"]});
        assert_eq!(shown_command(&cmd), "echo a b");
        let plain = json!({"program": "/home/user/work/demo-repo/tools/run.sh", "args": ["a", "b", "c", "d"]});
        assert_eq!(shown_command(&plain), "…/tools/run.sh a b c d");
        assert_eq!(shown_command(&json!({"program": "sh", "args": ["install.sh", "-c"]})), "sh install.sh -c");
        assert_eq!(shown_command(&json!({})), "a command");
        assert_eq!(sh(&"é🦊 ".repeat(90)).chars().count(), MOST_CHARS);
    }
}

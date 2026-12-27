//! Benign exit code 1 for `find` (some folders could not be opened) and `grep` (nothing found).
//! Real errors (bad flags, missing paths, syntax errors, other exit codes) stay errors.

fn is_shell_program(program: &str) -> bool {
    matches!(bare(program), "sh" | "bash" | "zsh" | "dash" | "ksh")
}

pub(crate) const FIND_SOME_CLOSED: &str = "some folders could not be opened";
pub(crate) const GREP_NOTHING: &str = "nothing found";

/// When a command ended with exit code 1 only because `find` could not open some folders or
/// `grep` found no matches, returns the dim note to show instead of a red failure.
pub(crate) fn benign_exit_one(program: &str, args: &[String], stdout: &str, stderr: &str) -> Option<&'static str> {
    match final_program(program, args)? {
        Kind::Find => is_find_permission_only(stdout, stderr).then_some(FIND_SOME_CLOSED),
        Kind::Grep => (stdout.trim().is_empty() && stderr.trim().is_empty()).then_some(GREP_NOTHING),
    }
}

/// Whether `summary` is one of the benign exit-1 notes set by [`RunCommandTool`].
pub(crate) fn benign_note(summary: &str) -> Option<&'static str> {
    match summary.trim() {
        FIND_SOME_CLOSED => Some(FIND_SOME_CLOSED),
        GREP_NOTHING => Some(GREP_NOTHING),
        _ => None,
    }
}

/// Splits `"Ran <cmd> · <benign note>"` back into `(label, note)` for [`crate::step_words`].
pub(crate) fn split_benign_note(summary: &str) -> Option<(String, &'static str)> {
    if !summary.starts_with("Ran ") {
        return None;
    }
    let (core, extra) = summary.find(" (also read the rules in ").map_or((summary, ""), |at| (&summary[..at], &summary[at..]));
    [FIND_SOME_CLOSED, GREP_NOTHING]
        .into_iter()
        .find_map(|note| core.strip_suffix(&format!(" · {note}")).map(|label| (format!("{label}{extra}"), note)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Find,
    Grep,
}

fn bare(program: &str) -> &str {
    program.rsplit(['/', '\\']).next().unwrap_or(program)
}

fn classify_name(name: &str) -> Option<Kind> {
    match bare(name) {
        "find" | "gfind" => Some(Kind::Find),
        "grep" | "egrep" | "fgrep" | "ggrep" | "rg" => Some(Kind::Grep),
        _ => None,
    }
}

/// Identifies `find` (as the sole command) or `grep`/`rg` (as the sole command or the final stage
/// of a pipeline) when invoked directly or through `sh -c` / `bash -lc`.
fn final_program(program: &str, args: &[String]) -> Option<Kind> {
    if let Some(kind) = classify_name(program) {
        return Some(kind);
    }
    if !is_shell_program(program) {
        return None;
    }
    let line = args
        .iter()
        .skip_while(|a| !(a.starts_with('-') && a.ends_with('c')))
        .nth(1)?;
    shell_final_program(line)
}

fn shell_final_program(line: &str) -> Option<Kind> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Commands chained with `;`, `&&`, `||`, `&`, or newlines may fail in another part.
    let stages = split_top_level_pipes(trimmed)?;
    let last = stages.last()?.trim();
    let kind = first_word_program(last)?;
    // `find` piped into another command doesn't determine the exit code; only a standalone `find`
    // (possibly with redirects like `2>/dev/null`) qualifies. For `grep`, the final stage of a
    // pipeline sets the exit code.
    if kind == Kind::Find && stages.len() > 1 {
        return None;
    }
    Some(kind)
}

/// Splits `line` on top-level `|` pipes. Returns `None` if `line` contains top-level `;`, `&&`,
/// `||`, `&`, or `\n` (chained commands).
fn split_top_level_pipes(line: &str) -> Option<Vec<&str>> {
    let bytes = line.as_bytes();
    let mut stages = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && q == b'"' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\\' if i + 1 < bytes.len() => i += 2,
            b'\'' | b'"' => {
                quote = Some(b);
                i += 1;
            }
            b';' | b'\n' => return None,
            b'&' => {
                // `2>&1` or `>&2` is a redirect, not a background operator.
                let is_redirect = i > 0 && bytes[i - 1] == b'>';
                if !is_redirect {
                    return None;
                }
                i += 1;
            }
            b'|' => {
                if bytes.get(i + 1) == Some(&b'|') {
                    return None;
                }
                stages.push(&line[start..i]);
                i += 1;
                start = i;
            }
            _ => i += 1,
        }
    }
    stages.push(&line[start..]);
    Some(stages)
}

fn first_word_program(stage: &str) -> Option<Kind> {
    let mut words = stage.split_whitespace();
    while let Some(word) = words.next() {
        // Skip leading env assignments like `LC_ALL=C grep ...`.
        if word.contains('=') && !word.starts_with(['-', '/']) && word.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) {
            continue;
        }
        if matches!(bare(word), "env" | "command") {
            continue;
        }
        return classify_name(word);
    }
    None
}

fn is_find_permission_only(stdout: &str, stderr: &str) -> bool {
    let err_lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !is_collapsed_marker(l))
        .collect();
    if err_lines.is_empty() {
        // e.g. `find ~ -name foo 2>/dev/null` printed matches and exited 1 on hidden permission errors.
        return !stdout.trim().is_empty();
    }
    err_lines.iter().all(|line| {
        let lower = line.to_ascii_lowercase();
        lower.contains("permission denied") || lower.contains("operation not permitted")
    })
}

fn is_collapsed_marker(line: &str) -> bool {
    line.starts_with('[') && line.ends_with(']') && line.contains("omitted") || line.starts_with("... ") && line.ends_with(" identical lines")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_exit_one_with_permission_errors_is_benign_and_real_errors_stay_failed() {
        let args = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        // Permission denied with matches.
        assert_eq!(
            benign_exit_one(
                "find",
                &args(&["/Users/user", "-maxdepth", "5", "-name", "*.jsonl"]),
                "/Users/user/.omp/agent/sessions/chat.jsonl\n",
                "find: /Users/user/Library/Messages: Operation not permitted\nfind: /Users/user/.Trash: Permission denied\n",
            ),
            Some(FIND_SOME_CLOSED)
        );
        // Permission denied with no matches printed.
        assert_eq!(
            benign_exit_one(
                "bash",
                &args(&["-lc", "find ~ -name '*missing*'"]),
                "",
                "find: /home/user/private: Permission denied\n",
            ),
            Some(FIND_SOME_CLOSED)
        );
        // Redirected stderr with results on stdout.
        assert_eq!(
            benign_exit_one(
                "sh",
                &args(&["-c", "find ~ -name '*.rs' 2>/dev/null"]),
                "/home/user/demo/main.rs\n",
                "",
            ),
            Some(FIND_SOME_CLOSED)
        );
        // Real errors stay failed.
        assert_eq!(
            benign_exit_one("find", &args(&["/nope"]), "", "find: /nope: No such file or directory\n"),
            None
        );
        assert_eq!(
            benign_exit_one("find", &args(&["-unknown"]), "", "find: -unknown: unknown primary or operator\n"),
            None
        );
        assert_eq!(
            benign_exit_one(
                "find",
                &args(&["."]),
                "",
                "find: ./secret: Permission denied\nfind: ./gone: No such file or directory\n",
            ),
            None
        );
        assert_eq!(benign_exit_one("find", &args(&["."]), "", ""), None);
    }

    #[test]
    fn grep_exit_one_with_no_matches_is_benign_and_real_errors_stay_failed() {
        let args = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(benign_exit_one("grep", &args(&["needle", "a.txt"]), "", ""), Some(GREP_NOTHING));
        assert_eq!(benign_exit_one("rg", &args(&["needle", "src"]), "", ""), Some(GREP_NOTHING));
        assert_eq!(
            benign_exit_one("bash", &args(&["-lc", "strings /bin/demo | grep -i 'missing'"]), "", ""),
            Some(GREP_NOTHING)
        );
        // Real errors with stderr stay failed.
        assert_eq!(
            benign_exit_one("grep", &args(&["needle", "missing.txt"]), "", "grep: missing.txt: No such file or directory\n"),
            None
        );
        // Chained commands do not qualify.
        assert_eq!(
            benign_exit_one("bash", &args(&["-lc", "grep needle a.txt; false"]), "", ""),
            None
        );
    }

    #[test]
    fn split_benign_note_round_trips() {
        assert_eq!(
            split_benign_note("Ran find ~ -name foo · some folders could not be opened"),
            Some(("Ran find ~ -name foo".into(), FIND_SOME_CLOSED))
        );
        assert_eq!(
            split_benign_note("Ran grep needle a.txt · nothing found"),
            Some(("Ran grep needle a.txt".into(), GREP_NOTHING))
        );
        assert_eq!(
            split_benign_note("Ran grep needle a.txt · nothing found (also read the rules in src/AGENTS.md)"),
            Some(("Ran grep needle a.txt (also read the rules in src/AGENTS.md)".into(), GREP_NOTHING))
        );
        assert_eq!(split_benign_note("Ran cargo test"), None);
    }
}

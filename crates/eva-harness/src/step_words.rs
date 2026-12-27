//! A step that is over, in the words of one row: what it was, and a short note behind it.

use crate::kept::Change;
use crate::tools::command::STOPPED;

/// How a step ended, as a row tells it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StepWords {
    /// `done`, `failed` or `refused`.
    pub state: &'static str,
    /// "Ran cargo test", "Changed src/sum.rs", "Not done: git push".
    pub label: String,
    /// "ended with 101", "you said no". Often empty.
    pub note: String,
}

/// What stands between a step that was not done and why it was not.
const REASONS: [(&str, &str); 6] = [
    (": you already said no to this", "you said no"),
    (": not asked, because you said no", "you said no"),
    (": nobody answered (", "nobody answered"),
    (": nobody answered", "nobody answered"),
    (": not allowed here (", ""),
    (": not allowed here", "not allowed here"),
];

/// A batch of helpers or workers of which none finished is not done, even when one was stopped on
/// purpose.
fn none_finished(summary: &str) -> bool {
    summary.starts_with("0 of ")
        && (summary.ends_with(" helper finished")
            || summary.ends_with(" helpers finished")
            || summary.ends_with(" worker finished")
            || summary.ends_with(" workers finished"))
}

/// The row of a step that is over. `summary` is what [`HarnessEvent::ToolFinished`] says, or what
/// Eva wrote in its place after a no. `code` is what a command ended with.
///
/// [`HarnessEvent::ToolFinished`]: crate::HarnessEvent::ToolFinished
pub fn step_words(ok: bool, summary: &str, change: Option<&Change>, code: Option<i32>) -> StepWords {
    let summary = summary.trim();
    if ok && !none_finished(summary) {
        if change.is_none() {
            if let Some((label, note)) = crate::tools::command_exit::split_benign_note(summary) {
                return StepWords { state: "done", label, note: note.to_string() };
            }
        }
        let label = match change {
            Some(change) if change.new_file => format!("Wrote {}", change.path),
            Some(change) if !change.path.is_empty() => format!("Changed {}", change.path),
            _ => summary.to_string(),
        };
        return StepWords { state: "done", label, note: String::new() };
    }
    let failed = |label: String, note: String| StepWords { state: "failed", label, note };
    if let Some(command) = summary.strip_prefix("Command failed: ") {
        return failed(format!("Ran {command}"), code.map_or_else(|| "did not work".into(), |code| format!("ended with {code}")));
    }
    if let Some((stopped, command)) = summary.strip_prefix(STOPPED).and_then(|rest| rest.split_once(": ")) {
        return failed(format!("Ran {command}"), format!("stopped{stopped}"));
    }
    let refused = |step: &str, note: String| {
        let step = step.strip_prefix("running ").or_else(|| step.strip_prefix("Running ")).unwrap_or(step);
        StepWords { state: "refused", label: format!("Not done: {step}"), note }
    };
    if let Some(rest) = summary.strip_prefix("Skipped ") {
        // The step itself can hold such words, so the last ones count.
        let found = REASONS.iter().filter_map(|(words, note)| rest.rfind(words).map(|at| (at, *words, *note)));
        if let Some((at, words, note)) = found.max_by_key(|(at, words, _)| (*at, words.len())) {
            let why = rest[at + words.len()..].trim_end_matches(')').trim();
            let note = if note.is_empty() && !why.is_empty() { format!("not allowed here: {why}") } else { note.to_string() };
            return refused(&rest[..at], note);
        }
    }
    if let Some(step) = summary.strip_prefix("Nobody answered in time: ") {
        return refused(step, "nobody answered".into());
    }
    if let Some(step) = summary.strip_prefix("You said no to: ").or_else(|| summary.strip_prefix("Declined ")) {
        let step = step.rsplit_once(&format!(": {}", crate::SAID_NO_AND)).map_or(step, |(before, _)| before);
        return refused(step, "you said no".into());
    }
    failed(summary.to_string(), String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phrases::{tool_finish_phrase, tool_refusal_phrase, RefusalKind};
    use crate::{ApprovalRequest, ToolKind, ToolOutput};
    use serde_json::json;

    fn row(ok: bool, summary: &str, code: Option<i32>) -> (&'static str, String, String) {
        let words = step_words(ok, summary, None, code);
        (words.state, words.label, words.note)
    }

    #[test]
    fn a_step_says_what_came_of_it() {
        let args = json!({"program": "cargo", "args": ["test", "-p", "demo"]});
        let failed = tool_finish_phrase("run_command", &args, &ToolOutput::err("exit 101"));
        assert_eq!(row(false, &failed, Some(101)), ("failed", "Ran cargo test -p demo".into(), "ended with 101".into()));
        let slow = tool_finish_phrase("run_command", &args, &ToolOutput::err("Stopped after 30 seconds"));
        assert_eq!(row(false, &slow, None), ("failed", "Ran cargo test -p demo".into(), "stopped after 30 seconds".into()));
        assert_eq!(row(true, "Read src/sum.rs", None), ("done", "Read src/sum.rs".into(), String::new()));
        assert_eq!(row(false, "Could not read notes.md", None), ("failed", "Could not read notes.md".into(), String::new()));
        let change = |new_file| Change { path: "src/sum.rs".into(), new_file, ..Change::default() };
        assert_eq!(step_words(true, "Edited src/sum.rs", Some(&change(false)), None).label, "Changed src/sum.rs");
        assert_eq!(step_words(true, "Wrote src/sum.rs", Some(&change(true)), None).label, "Wrote src/sum.rs");
        let find_args = json!({"program": "find", "args": ["~", "-name", "foo"]});
        let find_ok = tool_finish_phrase("run_command", &find_args, &ToolOutput::ok("", "some folders could not be opened"));
        assert_eq!(
            row(true, &find_ok, None),
            ("done", "Ran find ~ -name foo".into(), "some folders could not be opened".into())
        );
        let grep_args = json!({"program": "grep", "args": ["needle", "a.txt"]});
        let grep_ok = tool_finish_phrase("run_command", &grep_args, &ToolOutput::ok("", "nothing found"));
        assert_eq!(row(true, &grep_ok, None), ("done", "Ran grep needle a.txt".into(), "nothing found".into()));
    }

    #[test]
    fn a_step_that_was_not_done_says_why() {
        let args = json!({"program": "git", "args": ["push", "origin", "main"]});
        let words = |kind| row(false, &tool_refusal_phrase("run_command", &args, kind), None);
        let not_done = |note: &str| ("refused", "Not done: git push origin main".to_string(), note.to_string());
        assert_eq!(words(RefusalKind::Declined(None)), not_done("you said no"));
        assert_eq!(words(RefusalKind::AlreadyDeclined), not_done("you said no"));
        assert_eq!(words(RefusalKind::NotAskedAfterDeclines(2)), not_done("you said no"));
        assert_eq!(words(RefusalKind::NoAnswer(None)), not_done("nobody answered"));
        assert_eq!(words(RefusalKind::NoAnswer(Some("too late"))), not_done("nobody answered"));
        assert_eq!(words(RefusalKind::RefusedByRule(None)), not_done("not allowed here"));
        assert_eq!(words(RefusalKind::RefusedByRule(Some("only reading"))), not_done("not allowed here: only reading"));
        assert_eq!(row(false, "You said no to: git push origin main", None), not_done("you said no"));
        assert_eq!(row(false, "Nobody answered in time: git push origin main", None), not_done("nobody answered"));
        // Words of the step itself are not a reason.
        let tricky = tool_refusal_phrase("run_command", &json!({"program": "echo", "args": ["a: nobody answered"]}), RefusalKind::RefusedByRule(None));
        assert_eq!(row(false, &tricky, None), ("refused", "Not done: echo a: nobody answered".into(), "not allowed here".into()));
    }

    #[test]
    fn declined_with_instead_words_does_not_repeat_them_in_step_row() {
        let args = json!({"program": "git", "args": ["push", "origin", "main"]});
        let summary = tool_refusal_phrase("run_command", &args, RefusalKind::Declined(Some("The person said no and says: use git status")));
        assert_eq!(row(false, &summary, None), ("refused", "Not done: git push origin main".into(), "you said no".into()));
        let request = ApprovalRequest { tool_name: "run_command".into(), kind: ToolKind::Command, summary: "Running git push".into(), arguments: args };
        let told = crate::approval::denial_message(&request, Some(&format!("{}use git status", crate::SAID_NO_AND)));
        assert!(told.contains("says: use git status\n") && !told.contains("Go on without it"), "{told}");
    }

    #[test]
    fn a_batch_of_helpers_with_none_finished_is_not_done() {
        assert_eq!(row(true, "0 of 1 helper finished", None).0, "failed");
        assert_eq!(row(true, "0 of 2 helpers finished", None).0, "failed");
        assert_eq!(row(true, "0 of 1 worker finished", None).0, "failed");
        assert_eq!(row(true, "1 of 2 helpers finished", None).0, "done");
        assert_eq!(row(true, "1 helper finished, 1 still working", None).0, "done");
        assert_eq!(row(false, "0 of 1 helper finished", None).0, "failed");
    }
}

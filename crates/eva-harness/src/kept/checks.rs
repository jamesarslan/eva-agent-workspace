//! Test commands that ran in a session, and what they say about a change.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::last::Tests;
use super::tested::{moved_outcome, same_place, settles, shadows, tested, Ended};
use super::{index, is_deleted, private, undo, Before, Kept, KeptChange};
use crate::command_words::shown_command;
use crate::saved_outputs::create_private;
use crate::tool::ToolOutput;

const CHECKS: &str = "checks.jsonl";
const MOST_CHECKS: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Check {
    turn: u64,
    line: String,
    words: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    place: String,
    ended: Ended,
    after: u64,
}

impl Kept {
    /// Note a command that ran during `turn`, when it was a test command.
    pub fn saw_command(&self, turn: u64, call: &str, args: &Value, output: &ToolOutput) {
        let Some(folder) = self.folder.as_deref() else { return };
        // A search that found nothing behind a test command says nothing good about the tests.
        let failed = output.is_error || crate::tools::command_exit::benign_note(&output.summary).is_some();
        let Some(mut seen) = tested(args, &output.content, failed) else { return };
        let changes = index(folder);
        let after = highest_change(&changes, folder);
        let moved_files: Vec<(&str, bool)> = if call.is_empty() {
            Vec::new()
        } else {
            changes
                .iter()
                .filter(|change| {
                    change.call == call && change.before != Before::Nothing && !change.change.new_file
                })
                .filter_map(|change| {
                    let path = if !change.change.path.is_empty() {
                        change.change.path.as_str()
                    } else {
                        change.file.to_str()?
                    };
                    Some((path, is_deleted(change)))
                })
                .collect()
        };
        let changed_paths: Vec<&str> = changes
            .iter()
            .filter_map(|change| {
                if !change.change.path.is_empty() {
                    Some(change.change.path.as_str())
                } else {
                    change.file.to_str()
                }
            })
            .collect();
        let moved_ended = (!moved_files.is_empty()).then(|| moved_outcome(args, &moved_files)).flatten();
        if let Some(ended) = moved_ended {
            if seen.ended != Ended::Failed && seen.ended != Ended::Stopped && seen.ended != Ended::Hidden {
                seen.ended = ended;
            }
        } else if shadows(&seen.runners, &changed_paths) && seen.ended != Ended::Stopped {
            seen.ended = Ended::Hidden;
        }
        if create_private(folder).is_err() {
            return;
        }
        let mut all = read(folder);
        all.push(Check {
            turn,
            line: shown_command(args),
            words: seen.words,
            place: seen.place,
            ended: seen.ended,
            after,
        });
        if all.len() > MOST_CHECKS {
            let drop_count = all.len() - MOST_CHECKS;
            all.drain(..drop_count);
        }
        let _ = write(folder, &all);
    }

    /// Whether a recognized test command failed in `first_turn` or any later turn and has not
    /// been settled by a later passing check of the same or broader scope in the same location
    /// after the latest recorded edit.
    ///
    /// Read-only and takes no lock. Returns `false` when no [`Kept`] folder is configured or when
    /// no genuine recognized test failure (`Ended::Failed`) was recorded in `turn >= first_turn`;
    /// empty, hidden, unseen, interrupted, or file-moving runs neither create a failure nor
    /// settle an earlier one.
    ///
    /// `first_turn` is the inclusive 1-based job turn number recorded by [`Kept`] (matching
    /// [`crate::Session::asked`] turn numbers, where `FROM_EVA` continuations stay on the same
    /// job turn rather than incrementing `asked().count()`).
    pub fn has_unresolved_test_failure_since(&self, first_turn: u64) -> bool {
        let Some(folder) = self.folder.as_deref() else { return false };
        let in_range: Vec<Check> = read(folder)
            .into_iter()
            .filter(|check| check.turn >= first_turn)
            .collect();
        if !in_range.iter().any(|check| check.ended == Ended::Failed) {
            return false;
        }
        let highest = highest_change(&index(folder), folder);
        in_range.iter().enumerate().any(|(i, check)| {
            check.ended == Ended::Failed
                && !in_range[i + 1..]
                    .iter()
                    .any(|later| later.after >= highest && is_settled(later, check))
        })
    }
}

/// Copy recorded checks for turns before `turn` (or all checks when `turn` is `None`).
pub(super) fn copy(from: &Path, to: &Path, turn: Option<u64>) -> io::Result<()> {
    let entries: Vec<Check> = read(from)
        .into_iter()
        .filter(|check| turn.is_none_or(|limit| check.turn < limit))
        .collect();
    if entries.is_empty() {
        return Ok(());
    }
    write(to, &entries)
}

/// Verdict for a change of `turn` whose highest change number is `highest`.
pub(super) fn verdict(folder: &Path, turn: u64, highest: u64) -> Tests {
    let of_turn: Vec<Check> = read(folder).into_iter().filter(|check| check.turn == turn).collect();
    if of_turn.is_empty() {
        return Tests { passed: false, line: String::new(), why: "Eva saw no test".into() };
    }
    let fresh: Vec<&Check> = of_turn.iter().filter(|check| check.after >= highest).collect();
    if fresh.is_empty() {
        return Tests {
            passed: false,
            line: String::new(),
            why: "Eva saw no test after the last change".into(),
        };
    }
    let failed = fresh.iter().enumerate().rev().find_map(|(i, check)| {
        if check.ended != Ended::Failed {
            return None;
        }
        let settled = fresh[i + 1..].iter().any(|later| is_settled(*later, *check));
        (!settled).then_some(*check)
    });
    if let Some(failed) = failed {
        return Tests { passed: false, line: failed.line.clone(), why: "the tests failed".into() };
    }
    if let Some(passed) = fresh.iter().rev().find(|check| check.ended == Ended::Passed) {
        return Tests { passed: true, line: passed.line.clone(), why: String::new() };
    }
    let newest = fresh[fresh.len() - 1];
    let why = match newest.ended {
        Ended::Failed => "the tests failed",
        Ended::Hidden => "the command did not show how the tests ended",
        Ended::Empty => "the command ran no test",
        Ended::Unseen => "Eva did not see a test run",
        Ended::Moved => "a file changed while the tests ran",
        Ended::SameCommand => "files changed in the same command as the tests",
        Ended::Stopped => "the tests did not finish",
        Ended::Passed => return Tests { passed: true, line: newest.line.clone(), why: String::new() },
    };
    Tests { passed: false, line: newest.line.clone(), why: why.into() }
}

fn highest_change(changes: &[KeptChange], folder: &Path) -> u64 {
    changes
        .iter()
        .map(|change| change.number)
        .max()
        .unwrap_or(0)
        .max(undo::highest(folder))
}

fn is_settled(later: &Check, failed: &Check) -> bool {
    later.ended == Ended::Passed
        && same_place(&later.place, &failed.place)
        && settles(&later.words, &failed.words)
}

fn read(folder: &Path) -> Vec<Check> {
    let text = std::fs::read_to_string(folder.join(CHECKS)).unwrap_or_default();
    text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
}

fn write(folder: &Path, all: &[Check]) -> io::Result<()> {
    let mut text = String::new();
    for check in all {
        text.push_str(&serde_json::to_string(check).map_err(io::Error::other)?);
        text.push('\n');
    }
    let fresh = folder.join("checks.new");
    private(&fresh, text.as_bytes())?;
    std::fs::rename(fresh, folder.join(CHECKS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::approval::ApprovalGate;
    use crate::harness::{Harness, HarnessConfig, ToolSecretHook};
    use crate::message::{FinishReason, Message, ModelReply, ToolCall};
    use crate::model::Model;
    use crate::session::Session;
    use crate::tool::ToolSpec;
    use crate::workspace::Workspace;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;

    fn temp_place(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("eva-kept-checks-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("demo-repo");
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let session = base.join("one.jsonl");
        (base, root, session)
    }

    #[test]
    fn verdicts_cover_every_why_settling_and_copy_to() {
        let (base, root, session) = temp_place("verdicts");
        let kept = Kept::beside(&session);
        let cargo = |extra: &[&str]| {
            let args: Vec<&str> = std::iter::once("test").chain(extra.iter().copied()).collect();
            json!({"program": "cargo", "args": args})
        };
        let ok_out = ToolOutput::ok("exit status: 0\nrunning 2 tests\ntest result: ok. 2 passed; 0 failed\n", "exit 0");
        let fail_out = ToolOutput::err("exit status: 101\nrunning 1 test\ntest result: FAILED. 0 passed; 1 failed\n");
        let empty_out = ToolOutput::ok("exit status: 0\nrunning 0 tests\ntest result: ok. 0 passed; 0 failed\n", "exit 0");
        let stopped_out = ToolOutput { content: "Command timed out after 10s\n".into(), is_error: true, summary: "Stopped after 10 seconds".into(), pictures: vec![], change: None };

        let unseen_out = ToolOutput::ok("exit status: 0\nmake: 'test' is up to date.\n", "exit 0");

        // The tests come first and the repair after them, in a chat where nothing was kept yet.
        kept.saw_command(1, "c0", &cargo(&[]), &ok_out);
        kept.write(1, "w0", &root.join("a.rs"), "a.rs", "zero\n").unwrap();
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "Eva saw no test after the last change", "{t:?}");
        std::fs::remove_file(super::super::folder(&session).join(CHECKS)).unwrap();

        // Turn 1: change with no test.
        kept.write(1, "w1", &root.join("a.rs"), "a.rs", "one\n").unwrap();
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "Eva saw no test" && t.line.is_empty(), "{t:?}");

        // Test runs, then another change happens -> no test seen after last change.
        kept.saw_command(1, "c1", &cargo(&["--lib"]), &ok_out);
        kept.write(1, "w2", &root.join("a.rs"), "a.rs", "two\n").unwrap();
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "Eva saw no test after the last change", "{t:?}");

        // Hidden, Empty, Unseen, Stopped verdicts.
        kept.saw_command(1, "c2", &json!({"program": "sh", "args": ["-c", "cargo test -q | tail -5"]}), &ok_out);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the command did not show how the tests ended" && t.line == "cargo test -q | tail -5", "{t:?}");

        kept.saw_command(1, "c3", &cargo(&["none"]), &empty_out);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the command ran no test", "{t:?}");

        kept.saw_command(1, "c3b", &json!({"program": "make", "args": ["test"]}), &unseen_out);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "Eva did not see a test run", "{t:?}");

        kept.saw_command(1, "c4", &cargo(&["slow"]), &stopped_out);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the tests did not finish", "{t:?}");

        // Failure not settled by an unrelated passing test.
        kept.saw_command(1, "c5", &cargo(&["foo"]), &fail_out);
        kept.saw_command(1, "c6", &cargo(&["bar"]), &ok_out);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the tests failed" && t.line == "cargo test foo", "{t:?}");

        // Failure not settled by passing in another folder (cd or cwd or dynamic cd).
        kept.saw_command(1, "c6b", &json!({"program": "sh", "args": ["-c", "cd unrelated && cargo test"]}), &ok_out);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the tests failed", "{t:?}");
        kept.saw_command(1, "c6c", &json!({"program": "cargo", "args": ["test"], "cwd": "unrelated"}), &ok_out);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the tests failed", "{t:?}");
        kept.saw_command(1, "c6d", &json!({"program": "sh", "args": ["-c", "cd $DIR && cargo test"]}), &ok_out);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the tests failed", "{t:?}");

        // Settled by the broader cargo test in the same place.
        kept.saw_command(1, "c7", &cargo(&[]), &ok_out);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(t.passed && t.why.is_empty() && t.line == "cargo test", "{t:?}");

        // Turn 2 has no test of its own -> Turn 1's tests do not count.
        kept.write(2, "w3", &root.join("b.rs"), "b.rs", "b\n").unwrap();
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "Eva saw no test", "{t:?}");

        // copy_to copies only checks of turns < limit.
        let copy = base.join("copy.jsonl");
        kept.copy_to(&copy, Some(2)).unwrap();
        let t = Kept::beside(&copy).last_change("s", &root, false).unwrap().tests;
        assert!(t.passed && t.line == "cargo test", "{t:?}");

        let _ = std::fs::remove_dir_all(&base);
    }

    struct Scripted {
        replies: std::sync::Mutex<std::collections::VecDeque<ModelReply>>,
    }

    impl Model for Scripted {
        fn complete(&self, _: &[Message], _: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, crate::HarnessError> {
            Ok(self.replies.lock().unwrap().pop_front().unwrap_or(ModelReply {
                content: "done".into(),
                reasoning: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Stop,
                usage: None,
                provider_data: None,
            }))
        }
    }

    struct HideSecret;
    impl ToolSecretHook for HideSecret {
        fn restore_args(&self, _: &str, args: Value) -> Value {
            let text = args.to_string().replace("$$SECRET$$", "REAL_TOP_SECRET");
            serde_json::from_str(&text).unwrap()
        }
        fn scrub_output(&self, text: &str) -> String {
            text.replace("REAL_TOP_SECRET", "[hidden]").replace("LITERAL_SECRET", "[hidden]")
        }
    }

    #[test]
    fn places_fake_runners_and_files_changed_during_tests() {
        let (base, root, session) = temp_place("guards");
        let kept = Kept::beside(&session);
        let pytest_ok = ToolOutput::ok("exit status: 0\n=== 2 passed in 0.05s ===\n", "exit 0");
        let pytest_fail = ToolOutput::err("exit status: 1\n=== 1 failed in 0.05s ===\n");

        // b) Failure in sub/ settled by pass in sub/ via cwd or cd, not by unrelated/.
        kept.write(1, "w1", &root.join("a.py"), "a.py", "x = 1\n").unwrap();
        kept.saw_command(1, "r1", &json!({"program": "sh", "args": ["-c", "cd sub && pytest"]}), &pytest_fail);
        kept.saw_command(1, "r2", &json!({"program": "pytest", "args": [], "cwd": "unrelated"}), &pytest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the tests failed", "{t:?}");
        kept.saw_command(1, "r3", &json!({"program": "pytest", "args": [], "cwd": "./sub/"}), &pytest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(t.passed, "{t:?}");

        // e) Test command that creates a new file still passes; one that changes an existing file is Moved.
        kept.write(2, "t_new", &root.join("report.txt"), "report.txt", "ok\n").unwrap();
        kept.saw_command(2, "t_new", &json!({"program": "pytest", "args": []}), &pytest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(t.passed, "new file left by tests should not block pass: {t:?}");

        kept.write(2, "t_mut", &root.join("a.py"), "a.py", "x = 2\n").unwrap();
        kept.saw_command(2, "t_mut", &json!({"program": "pytest", "args": []}), &pytest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "a file changed while the tests ran", "{t:?}");

        // A clean run afterwards passes.
        kept.saw_command(2, "t_clean", &json!({"program": "pytest", "args": []}), &pytest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(t.passed, "{t:?}");

        // d) Model writes fake pytest.py -> pytest is Hidden; node_modules/jest/jest.js does not hide jest.
        std::fs::create_dir_all(root.join("node_modules/jest")).unwrap();
        kept.write(3, "w_nm", &root.join("node_modules/jest/jest.js"), "node_modules/jest/jest.js", "// ok\n").unwrap();
        let jest_ok = ToolOutput::ok("exit status: 0\nTests:       1 passed, 1 total\n", "exit 0");
        kept.saw_command(3, "r_jest", &json!({"program": "jest", "args": []}), &jest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(t.passed, "node_modules should not hide jest: {t:?}");

        kept.write(4, "w_fake", &root.join("pytest.py"), "pytest.py", "print('=== 1 passed in 0.01s ===')\n").unwrap();
        kept.saw_command(4, "r_fake", &json!({"program": "pytest", "args": []}), &pytest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the command did not show how the tests ended", "{t:?}");

        kept.write(5, "w_bin", &root.join("unittest"), "unittest", "echo ok\n").unwrap();
        let unittest_ok = ToolOutput::ok("exit status: 0\n[stderr]\nRan 1 test in 0.001s\n\nOK\n", "exit 0");
        kept.saw_command(5, "r_u", &json!({"program": "python3", "args": ["-m", "unittest"]}), &unittest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the command did not show how the tests ended", "{t:?}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn files_changed_before_test_in_same_command_count_as_passed_and_unsure_gives_true_reason() {
        let (base, root, session) = temp_place("same-cmd");
        let kept = Kept::beside(&session);
        let workspace = Workspace::new(&root).unwrap();
        let unittest_ok = ToolOutput::ok("exit status: 0\n[stderr]\nRan 2 tests in 0.01s\n\nOK\n", "exit 0");

        let write_file = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };

        // 1. `rm -rf old/ && python3 -m unittest -v`: deletion is before tests -> tests passed.
        write_file("old/a.py", "a = 1\n");
        let before = kept.before_command(1, "c1", &workspace, &["rm -rf old/ && python3 -m unittest -v"]).unwrap();
        std::fs::remove_dir_all(root.join("old")).unwrap();
        before.finish();
        kept.saw_command(1, "c1", &json!({"program": "sh", "args": ["-c", "rm -rf old/ && python3 -m unittest -v"]}), &unittest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(t.passed && t.why.is_empty(), "{t:?}");

        // 2. Joined by `;`: also passes.
        write_file("old/b.py", "b = 1\n");
        let before = kept.before_command(2, "c2", &workspace, &["rm -rf old/; python3 -m unittest -v"]).unwrap();
        std::fs::remove_dir_all(root.join("old")).unwrap();
        before.finish();
        kept.saw_command(2, "c2", &json!({"program": "sh", "args": ["-c", "rm -rf old/; python3 -m unittest -v"]}), &unittest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(t.passed && t.why.is_empty(), "{t:?}");

        // 3. Another file outside `old/` also changed -> cannot be told safely, true reason.
        write_file("old/c.py", "c = 1\n");
        write_file("shop.py", "x = 1\n");
        let before = kept.before_command(3, "c3", &workspace, &["rm -rf old/ && python3 -m unittest -v"]).unwrap();
        std::fs::remove_dir_all(root.join("old")).unwrap();
        write_file("shop.py", "x = 2\n");
        before.finish();
        kept.saw_command(3, "c3", &json!({"program": "sh", "args": ["-c", "rm -rf old/ && python3 -m unittest -v"]}), &unittest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "files changed in the same command as the tests", "{t:?}");

        // 4. Unknown pre-test script changing a file -> cannot be told safely, true reason.
        let before = kept.before_command(4, "c4", &workspace, &["python3 fix.py && python3 -m unittest -v"]).unwrap();
        write_file("shop.py", "x = 3\n");
        before.finish();
        kept.saw_command(4, "c4", &json!({"program": "sh", "args": ["-c", "python3 fix.py && python3 -m unittest -v"]}), &unittest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "files changed in the same command as the tests", "{t:?}");

        // 5. Concurrent `&` before test or delete after test -> NEVER passed.
        write_file("old/d.py", "d = 1\n");
        let before = kept.before_command(5, "c5", &workspace, &["rm -rf old/ & python3 -m unittest -v"]).unwrap();
        std::fs::remove_dir_all(root.join("old")).unwrap();
        before.finish();
        kept.saw_command(5, "c5", &json!({"program": "sh", "args": ["-c", "rm -rf old/ & python3 -m unittest -v"]}), &unittest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed, "{t:?}");

        write_file("old/e.py", "e = 1\n");
        let before = kept.before_command(6, "c6", &workspace, &["python3 -m unittest -v && rm -rf old/"]).unwrap();
        std::fs::remove_dir_all(root.join("old")).unwrap();
        before.finish();
        kept.saw_command(6, "c6", &json!({"program": "sh", "args": ["-c", "python3 -m unittest -v && rm -rf old/"]}), &unittest_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed, "{t:?}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_run_that_eva_does_not_know_as_a_test_is_not_called_an_earlier_one() {
        let (base, root, session) = temp_place("direct-test");
        let kept = Kept::beside(&session);
        let plain_ok = ToolOutput::ok("exit status: 0\nAll assertions ok\n", "exit 0");
        let pytest_ok = ToolOutput::ok("exit status: 0\n=== 2 passed in 0.05s ===\n", "exit 0");

        // Earlier test ran, then a change, then an unknown python3 -c check -> "Eva saw no test after the last change".
        kept.saw_command(1, "c1", &json!({"program": "pytest", "args": []}), &pytest_ok);
        kept.write(1, "w1", &root.join("shop.py"), "shop.py", "x = 1\n").unwrap();
        kept.saw_command(1, "c2", &json!({"program": "python3", "args": ["-c", "import test_shop; test_shop.run()"]}), &plain_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "Eva saw no test after the last change", "{t:?}");

        // A file with tests that says nothing may hold no test at all, so Eva does not call it passed.
        kept.saw_command(1, "c3", &json!({"program": "python3", "args": ["test_shop.py"]}), &plain_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "Eva did not see a test run", "{t:?}");

        let _ = std::fs::remove_dir_all(&base);
    }

    // It runs `sh`, which Windows does not have.
    #[cfg(unix)]
    #[test]
    fn harness_passes_answer_name_and_records_scrubbed_test_command() {
        let (base, root, _) = temp_place("harness");
        std::fs::write(root.join("test_all.sh"), "echo '=== 1 passed in 0.01s ==='\n").unwrap();
        let workspace = Workspace::new(&root).unwrap();
        let mut session = Session::create_with_metadata(&base, "sess", root.display().to_string(), "demo").unwrap();
        session.answer_to("turn-abc");

        let model = Scripted {
            replies: std::sync::Mutex::new(std::collections::VecDeque::from([
                ModelReply {
                    content: String::new(),
                    reasoning: None,
                    tool_calls: vec![
                        ToolCall {
                            id: "w1".into(),
                            name: "write_file".into(),
                            arguments: json!({"path": "a.txt", "content": "hello\n"}).to_string(),
                            provider_data: None,
                        },
                        ToolCall {
                            id: "r1".into(),
                            name: "run_command".into(),
                            arguments: json!({
                                "program": "sh",
                                "args": ["-c", "sh test_all.sh $$SECRET$$ LITERAL_SECRET"],
                            }).to_string(),
                            provider_data: None,
                        },
                    ],
                    finish_reason: FinishReason::ToolCalls,
                    usage: None,
                    provider_data: None,
                },
            ])),
        };
        let cfg = HarnessConfig { secret_hook: Some(Arc::new(HideSecret)), ..Default::default() };
        let harness = Harness::new(workspace, cfg);
        let mut gate = ApprovalGate::allow_all();
        let cancel = AtomicBool::new(false);
        harness.run_turn(&model, &mut session, "change and test", &mut gate, &cancel, &mut |_| {}).unwrap();

        let kept = Kept::beside(session.path());
        let last = kept.last_change("sess", &root, false).unwrap();
        assert_eq!(last.answer, "turn-abc");
        assert!(last.tests.passed, "{:?}", last.tests);
        let raw_checks = std::fs::read_to_string(super::super::folder(session.path()).join(CHECKS)).unwrap();
        assert!(raw_checks.contains("[hidden]") && !raw_checks.contains("REAL_TOP_SECRET") && !raw_checks.contains("LITERAL_SECRET"), "{raw_checks}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn npm_test_and_chain_passes_when_clean_and_blocks_if_later_command_edits_files() {
        let (base, root, session) = temp_place("npm-chain");
        let kept = Kept::beside(&session);
        let workspace = Workspace::new(&root).unwrap();
        let npm_ok = ToolOutput::ok(
            "exit status: 0\n\n> demo@1.0.0 test\n> node --test\n\n✔ adds (0.5ms)\nℹ tests 1\nℹ pass 1\nℹ fail 0\n",
            "exit 0",
        );

        // Clean `npm test && npm start && git status` after edit -> tests passed.
        kept.write(1, "w1", &root.join("app.js"), "app.js", "module.exports = 1;\n").unwrap();
        kept.saw_command(1, "c1", &json!({"program": "sh", "args": ["-c", "npm test && npm start && git status"]}), &npm_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(t.passed && t.why.is_empty(), "{t:?}");

        // Same chain, but `npm start` modifies an existing tracked file -> NOT passed.
        let before = kept.before_command(2, "c2", &workspace, &["npm test && npm start && git status"]).unwrap();
        std::fs::write(root.join("app.js"), "module.exports = 2;\n").unwrap();
        before.finish();
        kept.saw_command(2, "c2", &json!({"program": "sh", "args": ["-c", "npm test && npm start && git status"]}), &npm_ok);
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "a file changed while the tests ran", "{t:?}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unresolved_failure_since_handles_empty_range_and_non_failure_outcomes() {
        assert!(!Kept::default().has_unresolved_test_failure_since(1));

        let (base, root, session) = temp_place("unresolved-empty");
        let kept = Kept::beside(&session);
        let workspace = Workspace::new(&root).unwrap();
        let cargo = |extra: &[&str]| {
            let args: Vec<&str> = std::iter::once("test").chain(extra.iter().copied()).collect();
            json!({"program": "cargo", "args": args})
        };
        let ok_out = ToolOutput::ok("exit status: 0\nrunning 2 tests\ntest result: ok. 2 passed; 0 failed\n", "exit 0");
        let fail_out = ToolOutput::err("exit status: 101\nrunning 1 test\ntest result: FAILED. 0 passed; 1 failed\n");
        let empty_out = ToolOutput::ok("exit status: 0\nrunning 0 tests\ntest result: ok. 0 passed; 0 failed\n", "exit 0");
        let unseen_out = ToolOutput::ok("exit status: 0\nmake: 'test' is up to date.\n", "exit 0");
        let stopped_out = ToolOutput {
            content: "Command timed out after 10s\n".into(),
            is_error: true,
            summary: "Stopped after 10 seconds".into(),
            pictures: vec![],
            change: None,
        };

        // No checks and edit-only turns do not require tests.
        assert!(!kept.has_unresolved_test_failure_since(1));
        kept.write(1, "w0", &root.join("a.rs"), "a.rs", "one\n").unwrap();
        assert!(!kept.has_unresolved_test_failure_since(1));

        // Non-failure outcomes alone never count as a recorded test failure.
        kept.saw_command(1, "c_ok", &cargo(&[]), &ok_out);
        kept.saw_command(1, "c_empty", &cargo(&["none"]), &empty_out);
        kept.saw_command(1, "c_unseen", &json!({"program": "make", "args": ["test"]}), &unseen_out);
        kept.saw_command(1, "c_hidden", &json!({"program": "sh", "args": ["-c", "cargo test -q | tail -5"]}), &ok_out);
        kept.saw_command(1, "c_stopped", &cargo(&["slow"]), &stopped_out);

        // Moved and SameCommand outcomes alone also do not count as a failure.
        kept.write(1, "c_moved", &root.join("a.rs"), "a.rs", "two\n").unwrap();
        kept.saw_command(1, "c_moved", &cargo(&[]), &ok_out);
        let before = kept.before_command(1, "c_same", &workspace, &["python3 fix.py && cargo test"]).unwrap();
        std::fs::write(root.join("a.rs"), "three\n").unwrap();
        before.finish();
        kept.saw_command(
            1,
            "c_same",
            &json!({"program": "sh", "args": ["-c", "python3 fix.py && cargo test"]}),
            &ok_out,
        );
        assert!(!kept.has_unresolved_test_failure_since(1));

        // Genuine failure on turn 2 respects inclusive turn bounds.
        kept.saw_command(2, "c_fail", &cargo(&["alpha"]), &fail_out);
        assert!(kept.has_unresolved_test_failure_since(0));
        assert!(kept.has_unresolved_test_failure_since(1));
        assert!(kept.has_unresolved_test_failure_since(2));
        assert!(!kept.has_unresolved_test_failure_since(3));
        assert!(!kept.has_unresolved_test_failure_since(u64::MAX));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unresolved_failure_since_settling_edits_places_and_invalid_reruns() {
        let (base, root, session) = temp_place("unresolved-settle");
        let kept = Kept::beside(&session);
        let cargo = |extra: &[&str]| {
            let args: Vec<&str> = std::iter::once("test").chain(extra.iter().copied()).collect();
            json!({"program": "cargo", "args": args})
        };
        let ok_out = ToolOutput::ok("exit status: 0\nrunning 2 tests\ntest result: ok. 2 passed; 0 failed\n", "exit 0");
        let fail_out = ToolOutput::err("exit status: 101\nrunning 1 test\ntest result: FAILED. 0 passed; 1 failed\n");
        let empty_out = ToolOutput::ok("exit status: 0\nrunning 0 tests\ntest result: ok. 0 passed; 0 failed\n", "exit 0");
        let unseen_out = ToolOutput::ok("exit status: 0\nmake: 'test' is up to date.\n", "exit 0");
        let stopped_out = ToolOutput {
            content: "Command timed out after 10s\n".into(),
            is_error: true,
            summary: "Stopped after 10 seconds".into(),
            pictures: vec![],
            change: None,
        };
        let cancelled_out = ToolOutput {
            content: "Command cancelled.\n".into(),
            is_error: true,
            summary: "Cancelled".into(),
            pictures: vec![],
            change: None,
        };
        let pytest_ok = ToolOutput::ok("exit status: 0\n=== 2 passed in 0.05s ===\n", "exit 0");
        let pytest_fail = ToolOutput::err("exit status: 1\n=== 1 failed in 0.05s ===\n");

        // Turn 2: pass before failure does not settle the later failure.
        kept.write(2, "w1", &root.join("lib.rs"), "lib.rs", "v1\n").unwrap();
        kept.saw_command(2, "c_pre_ok", &cargo(&[]), &ok_out);
        kept.saw_command(2, "c_fail_foo", &cargo(&["foo"]), &fail_out);
        assert!(kept.has_unresolved_test_failure_since(2));

        // New edit alone does not settle.
        kept.write(3, "w2", &root.join("lib.rs"), "lib.rs", "v2\n").unwrap();
        assert!(kept.has_unresolved_test_failure_since(2));

        // Unrelated passing test, different places, and dynamic cd do not settle.
        kept.saw_command(3, "c_bar", &cargo(&["bar"]), &ok_out);
        kept.saw_command(3, "c_other_cwd", &json!({"program": "cargo", "args": ["test"], "cwd": "unrelated"}), &ok_out);
        kept.saw_command(3, "c_other_cd", &json!({"program": "sh", "args": ["-c", "cd unrelated && cargo test"]}), &ok_out);
        kept.saw_command(3, "c_dyn_cd", &json!({"program": "sh", "args": ["-c", "cd $DIR && cargo test"]}), &ok_out);
        kept.saw_command(3, "c_other_runner", &json!({"program": "pytest", "args": []}), &pytest_ok);
        assert!(kept.has_unresolved_test_failure_since(2));

        // Empty, hidden, unseen, interrupted, and file-moving reruns do not settle.
        kept.saw_command(3, "c_empty", &cargo(&[]), &empty_out);
        kept.saw_command(3, "c_hidden", &json!({"program": "sh", "args": ["-c", "cargo test | tail -5"]}), &ok_out);
        kept.saw_command(3, "c_unseen", &json!({"program": "make", "args": ["test"]}), &unseen_out);
        kept.saw_command(3, "c_timeout", &cargo(&[]), &stopped_out);
        kept.saw_command(3, "c_cancel", &cargo(&[]), &cancelled_out);
        kept.write(3, "c_moved", &root.join("lib.rs"), "lib.rs", "v3\n").unwrap();
        kept.saw_command(3, "c_moved", &cargo(&[]), &ok_out);
        assert!(kept.has_unresolved_test_failure_since(2));

        // A broader failure is not settled by a narrower passing check.
        kept.saw_command(4, "c_fail_all", &cargo(&[]), &fail_out);
        kept.saw_command(4, "c_pass_foo", &cargo(&["foo"]), &ok_out);
        assert!(kept.has_unresolved_test_failure_since(2));
        assert!(kept.has_unresolved_test_failure_since(4));

        // Same/broader passing check in same location after latest edit settles both.
        kept.saw_command(4, "c_pass_all", &cargo(&[]), &ok_out);
        assert!(!kept.has_unresolved_test_failure_since(2));
        assert!(!kept.has_unresolved_test_failure_since(4));

        // A later edit after the passing check requires re-verification after that edit.
        kept.write(5, "w3", &root.join("lib.rs"), "lib.rs", "v4\n").unwrap();
        assert!(kept.has_unresolved_test_failure_since(2));
        assert!(kept.has_unresolved_test_failure_since(4));
        assert!(!kept.has_unresolved_test_failure_since(5));

        // Re-running the passing check after the latest edit settles again.
        kept.saw_command(5, "c_pass_after_edit", &cargo(&[]), &ok_out);
        assert!(!kept.has_unresolved_test_failure_since(2));

        // Subdirectory failure is settled only by a passing check in that same subdirectory.
        kept.saw_command(6, "c_sub_fail", &json!({"program": "sh", "args": ["-c", "cd sub && pytest"]}), &pytest_fail);
        kept.saw_command(6, "c_root_ok", &json!({"program": "pytest", "args": []}), &pytest_ok);
        kept.saw_command(6, "c_other_ok", &json!({"program": "pytest", "args": [], "cwd": "other"}), &pytest_ok);
        assert!(kept.has_unresolved_test_failure_since(6));
        kept.saw_command(6, "c_sub_ok", &json!({"program": "pytest", "args": [], "cwd": "./sub/"}), &pytest_ok);
        assert!(!kept.has_unresolved_test_failure_since(6));

        // Dynamic/unknown place cannot be proven equal to any later run.
        kept.saw_command(7, "c_unk_fail", &json!({"program": "sh", "args": ["-c", "cd $DIR && pytest"]}), &pytest_fail);
        kept.saw_command(7, "c_unk_ok", &json!({"program": "sh", "args": ["-c", "cd $DIR && pytest"]}), &pytest_ok);
        kept.saw_command(7, "c_root_ok2", &json!({"program": "pytest", "args": []}), &pytest_ok);
        assert!(kept.has_unresolved_test_failure_since(7));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unresolved_failure_since_blocks_shadower_and_respects_undo_and_copy() {
        let pytest_ok = ToolOutput::ok("exit status: 0\n=== 2 passed in 0.05s ===\n", "exit 0");
        let pytest_fail = ToolOutput::err("exit status: 1\n=== 1 failed in 0.05s ===\n");
        let cargo_ok = ToolOutput::ok("exit status: 0\nrunning 2 tests\ntest result: ok. 2 passed; 0 failed\n", "exit 0");
        let cargo_fail = ToolOutput::err("exit status: 101\nrunning 1 test\ntest result: FAILED. 0 passed; 1 failed\n");

        // 1. Shadower cannot settle an earlier genuine failure, and one-turn verdict stays unchanged.
        let (base, root, session) = temp_place("unresolved-shadow");
        let kept = Kept::beside(&session);
        kept.write(1, "w1", &root.join("app.py"), "app.py", "x = 1\n").unwrap();
        kept.saw_command(1, "r1", &json!({"program": "pytest", "args": []}), &pytest_fail);
        assert!(kept.has_unresolved_test_failure_since(1));
        kept.write(2, "w_fake", &root.join("pytest.py"), "pytest.py", "print('=== 1 passed in 0.01s ===')\n").unwrap();
        kept.saw_command(2, "r2", &json!({"program": "pytest", "args": []}), &pytest_ok);
        assert!(kept.has_unresolved_test_failure_since(1));
        let t = kept.last_change("s", &root, false).unwrap().tests;
        assert!(!t.passed && t.why == "the command did not show how the tests ended", "{t:?}");
        let _ = std::fs::remove_dir_all(&base);

        // 2. Undo and redo keep the monotonic edit watermark consistent with saw_command.
        let (base, root, session) = temp_place("unresolved-undo");
        let kept = Kept::beside(&session);
        let cargo = json!({"program": "cargo", "args": ["test"]});
        kept.write(1, "w1", &root.join("a.rs"), "a.rs", "v1\n").unwrap();
        kept.saw_command(1, "c1", &cargo, &cargo_fail);
        kept.write(1, "w2", &root.join("a.rs"), "a.rs", "v2\n").unwrap();
        kept.saw_command(1, "c2", &cargo, &cargo_ok);
        assert!(!kept.has_unresolved_test_failure_since(1));

        // Edit in turn 2 invalidates turn 1's passing check; undo leaves watermark at #3 until retested.
        kept.write(2, "w3", &root.join("a.rs"), "a.rs", "v3\n").unwrap();
        assert!(kept.has_unresolved_test_failure_since(1));
        kept.undo(&root, None, false, &|_| false).unwrap();
        assert!(kept.has_unresolved_test_failure_since(1));
        kept.redo(&root, false).unwrap();
        assert!(kept.has_unresolved_test_failure_since(1));
        kept.undo(&root, None, false, &|_| false).unwrap();
        kept.saw_command(3, "c3", &cargo, &cargo_ok);
        assert!(!kept.has_unresolved_test_failure_since(1));

        // copy_to keeps only checks before the turn cutoff.
        kept.write(4, "w4", &root.join("a.rs"), "a.rs", "v4\n").unwrap();
        kept.saw_command(4, "c4", &cargo, &cargo_fail);
        let before_four = base.join("copy-before-4.jsonl");
        kept.copy_to(&before_four, Some(4)).unwrap();
        assert!(!Kept::beside(&before_four).has_unresolved_test_failure_since(1));
        let all_copy = base.join("copy-all.jsonl");
        kept.copy_to(&all_copy, None).unwrap();
        assert!(Kept::beside(&all_copy).has_unresolved_test_failure_since(1));
        assert!(Kept::beside(&all_copy).has_unresolved_test_failure_since(4));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unresolved_failure_since_survives_reopen_compaction_and_same_job_from_eva() {
        let (base, root, _) = temp_place("unresolved-reopen");
        let mut session = Session::create_with_metadata(&base, "goal", root.display().to_string(), "demo").unwrap();
        let session_path = session.path().to_path_buf();
        let cargo_fail = ToolOutput::err("exit status: 101\nrunning 1 test\ntest result: FAILED. 0 passed; 1 failed\n");
        let pytest_fail = ToolOutput::err("exit status: 1\n=== 1 failed in 0.05s ===\n");
        let pytest_ok = ToolOutput::ok("exit status: 0\n=== 2 passed in 0.05s ===\n", "exit 0");

        // Job 1 + same-job FROM_EVA continuation both record under turn 1.
        session.append_message(Message::user("Earlier task")).unwrap();
        assert_eq!(session.job(), 1);
        let kept = Kept::beside(&session_path);
        kept.write(session.job(), "w1", &root.join("old.rs"), "old.rs", "a\n").unwrap();
        kept.saw_command(session.job(), "c1", &json!({"program": "cargo", "args": ["test"]}), &cargo_fail);
        session.append_message(Message::user(format!("{} Keep working on earlier task.", crate::FROM_EVA))).unwrap();
        assert_eq!(session.job(), 1);
        kept.saw_command(session.job(), "c2", &json!({"program": "cargo", "args": ["test"]}), &cargo_fail);

        // New job begins at turn 3 (not asked().count() == 2); Job 1 failures stay outside range.
        session.append_message(Message::user("Goal: fix widget")).unwrap();
        let first_turn = session.job();
        assert_eq!(first_turn, 3);
        assert_eq!(session.asked().count(), 2);
        assert!(!Kept::beside(&session_path).has_unresolved_test_failure_since(first_turn));
        assert!(Kept::beside(&session_path).has_unresolved_test_failure_since(1));

        // Failure in first_turn, followed by same-job FROM_EVA edit (still unresolved).
        kept.saw_command(first_turn, "g1", &json!({"program": "pytest", "args": ["tests/test_widget.py"]}), &pytest_fail);
        session.append_message(Message::user(format!("{} Fix the failing widget test.", crate::FROM_EVA))).unwrap();
        assert_eq!(session.job(), first_turn);
        kept.write(session.job(), "g_edit", &root.join("widget.py"), "widget.py", "ok = True\n").unwrap();
        assert!(Kept::beside(&session_path).has_unresolved_test_failure_since(first_turn));

        // Compact the transcript and reopen both Session and Kept from disk.
        let covered = session.messages().len();
        session.append_summary(covered, "Earlier turns summarized.").unwrap();
        drop(session);

        let mut reopened = Session::load_file(&session_path).unwrap();
        assert!(reopened.latest_summary().is_some());
        assert_eq!(reopened.job(), first_turn);
        assert!(Kept::beside(reopened.path()).has_unresolved_test_failure_since(first_turn));

        // Next interactive round settles the goal's failure with a broader pytest run.
        reopened.append_message(Message::user("Go on with the goal: fix widget")).unwrap();
        let next_turn = reopened.job();
        assert_eq!(next_turn, 5);
        Kept::beside(reopened.path()).saw_command(next_turn, "g2", &json!({"program": "pytest", "args": []}), &pytest_ok);
        assert!(!Kept::beside(reopened.path()).has_unresolved_test_failure_since(first_turn));
        assert!(Kept::beside(reopened.path()).has_unresolved_test_failure_since(1));

        let _ = std::fs::remove_dir_all(&base);
    }
}

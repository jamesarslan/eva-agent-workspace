//! Whether the steps of a turn still bring anything new: a changed file, a command that worked, or
//! text the model had not read. The words of a new error count as well: they are how a hard task
//! is solved.
//!
//! These are all the rules by which the loop ends a turn, or leaves a call undone, on its own.
//! Ending too early loses tasks that a model would have solved a few steps later, so the first
//! three wait for 20 steps or more.
//!
//! What ends a turn:
//! - 30 identical steps in a row with the same result. The model hears so after 25.
//! - 20 rounds in a row that only read the same pages again. The model hears so from the 2nd on.
//! - 20 replies in a row with a call written as text (`explain_printed_calls`). Each is explained,
//!   and from the 2nd on the person knows what to look at in the model server.
//! - 4 blank replies without anything new in between (`keep_going`): 3 of them are asked to go on
//!   with the tools, and the last one to answer without them. Without the switch the first one is.
//!   If thinking used up the reply, there are only two retries. After a tool call in a writable
//!   folder with `core`, both keep the tools so a smaller edit can still run.
//! - 6 parts of one answer that each reached the output limit (`keep_going`). More is a model
//!   that writes without end.
//! - The limits of the caller for steps and tool calls. The model gets one more request to say
//!   what is done and what is left.
//!
//! What leaves a call undone, always with a sentence about what to do instead:
//! - A call that failed twice in the same way, when no file changed since. Sent once more, it
//!   runs: something outside may have changed, for example a server that needs time to start.
//! - The third read of the same text, while the first one is still whole in the request.
//! - A step the person said no to or did not answer, and all others that need a yes after two noes.
//! - A call that was cut off at the output limit.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

use super::repeats::{brought, without_repeat_note};
use crate::message::{Message, ToolCall};
use crate::tools::read_skill::READ_SKILL_NAME;
use crate::tools::todo::UPDATE_TODO_NAME;

/// Tools that only show something: the same text from another place is not new. Every other tool
/// may have done something, even when it answers with the same words.
const ONLY_SHOW: &[&str] = &["read_file", "list_dir", "search_files", "read_page", READ_SKILL_NAME];

/// So many rounds in a row without anything new end a turn in the rules that count them.
pub(super) const PATIENCE: usize = 20;
/// So many times the very same call with the very same result in a row end every turn: a model that
/// does this goes on until its last step, hundreds of times in a minute.
const SAME: usize = 30;
/// The model hears once that it did the same so many times.
const NEARLY_SAME: usize = 25;

pub(super) struct Progress {
    next: usize,
    seen: HashSet<u64>,
    /// The newest step, and how many like it came in a row.
    newest: u64,
    same: usize,
    said_stuck: bool,
}

impl Progress {
    /// Watch the messages after the first `start`.
    pub(super) fn new(start: usize) -> Self {
        Self { next: start, seen: HashSet::new(), newest: 0, same: 0, said_stuck: false }
    }

    /// Look at the steps since the last time. Returns whether one of them brought something new.
    pub(super) fn observe(&mut self, messages: &[Message]) -> bool {
        let mut any_news = false;
        while let Some(message) = messages.get(self.next) {
            self.next += 1;
            let Message::Assistant { tool_calls, .. } = message else { continue };
            if tool_calls.is_empty() {
                continue;
            }
            let results = messages[self.next..].iter().take(tool_calls.len());
            let (mut news, mut any_ran) = (false, false);
            let mut step = DefaultHasher::new();
            for (call, result) in tool_calls.iter().zip(results) {
                news |= self.is_new(call, result);
                (&call.name, &call.arguments).hash(&mut step);
                if let Message::Tool { content, .. } = result {
                    let brought = brought(content);
                    any_ran |= brought.is_some();
                    brought.hash(&mut step);
                }
            }
            // Eva leaves out every second try of what has failed twice. That is no step of the model.
            if any_ran {
                let step = step.finish();
                self.same = if step == self.newest { self.same + 1 } else { 1 };
                self.newest = step;
            }
            any_news |= news;
            self.said_stuck &= !news;
        }
        any_news
    }

    /// How many steps in a row brought nothing, when the model goes in circles and the turn should
    /// end.
    pub(super) fn steps_in_vain(&self) -> Option<usize> {
        (self.same >= SAME).then_some(SAME)
    }

    fn is_new(&mut self, call: &ToolCall, result: &Message) -> bool {
        let Message::Tool { content, is_error, .. } = result else { return false };
        let Some(text) = without_repeat_note(content) else { return false };
        if call.name == UPDATE_TODO_NAME {
            return false;
        }
        let mut hash = DefaultHasher::new();
        text.trim_end().hash(&mut hash);
        if *is_error || !ONLY_SHOW.contains(&call.name.as_str()) {
            (&call.name, &call.arguments).hash(&mut hash);
        }
        self.seen.insert(hash.finish())
    }

    /// One line for the model near the end of a turn that repeats the same step.
    pub(super) fn stuck(&mut self) -> Option<String> {
        if self.same < NEARLY_SAME {
            self.said_stuck = false;
            return None;
        }
        if std::mem::replace(&mut self.said_stuck, true) {
            return None;
        }
        Some(format!(
            "[Automatic note, not from the user] Your last {NEARLY_SAME} steps brought nothing new: only plans, and errors or results you already had. Try something else, for example another file, another command or a smaller step. If you are waiting for something, wait longer in one call. If you cannot go on, say what is in the way."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::repeats::{REFUSED_REPEAT, REPEATED_FAILURE_NOTICE};

    fn step(call: (&str, &str), result: &str, is_error: bool) -> [Message; 2] {
        let (name, arguments) = call;
        let call = ToolCall { id: "1".into(), name: name.into(), arguments: arguments.into(), provider_data: None };
        [Message::assistant("", None, vec![call]), Message::tool_result("1", name, result, is_error)]
    }

    /// Whether the last step in `steps` brings something new after the earlier ones.
    fn last_is_new(steps: &[[Message; 2]]) -> bool {
        let mut progress = Progress::new(0);
        let (last, before) = steps.split_last().unwrap();
        let mut messages = before.concat();
        progress.observe(&messages);
        messages.extend_from_slice(last);
        progress.observe(&messages)
    }

    #[test]
    fn new_text_a_change_and_a_command_that_worked_are_news() {
        let read = step(("read_file", r#"{"path":"a"}"#), "one", false);
        for news in [
            step(("read_file", r#"{"path":"b"}"#), "two", false),
            step(("edit_file", r#"{"path":"a"}"#), "Changed a", false),
            step(("run_command", r#"{"program":"true"}"#), "exit status: 0\n", false),
            step(("run_command", r#"{"program":"date"}"#), "exit status: 0\n", false),
            step(("read_skill", r#"{"name":"s"}"#), "Do this", false),
            step(("run_command", r#"{"program":"x"}"#), "exit status: 1\nnew text", true),
            step(("read_file", r#"{"path":"c"}"#), "one", true),
        ] {
            assert!(last_is_new(&[read.clone(), read.clone(), news.clone()]), "{news:?}");
            assert!(!last_is_new(&[news.clone(), news.clone()]), "{news:?}");
        }
    }

    #[test]
    fn repeats_and_plans_are_not_news() {
        let read = step(("read_file", r#"{"path":"a"}"#), "one\n", false);
        for nothing in [
            // A failure that only differs in what is far down, such as a time, was seen as the same.
            step(("run_command", "{}"), &format!("exit status: 1\nin 0.2 s\n{REPEATED_FAILURE_NOTICE}"), true),
            step(("run_command", "{}"), REFUSED_REPEAT, true),
            step(("update_todo", r#"{"items":[1]}"#), "a new plan", false),
            step(("read_file", r#"{"path":"a"}"#), "one\n[note: unchanged since step 1]\n", false),
            step(
                ("read_file", r#"{"path":"a"}"#),
                "You already have a from step 1 and it has not changed; answer now or do a different step.",
                false,
            ),
        ] {
            assert!(!last_is_new(&[read.clone(), nothing.clone()]), "{nothing:?}");
        }
    }

    #[test]
    fn a_step_counts_once_and_one_new_result_in_it_is_enough() {
        let call = |id: &str| ToolCall {
            id: id.into(),
            name: "read_file".into(),
            arguments: "{}".into(),
            provider_data: None,
        };
        let both = |first: &str, second: &str| {
            vec![
                Message::assistant("", None, vec![call("1"), call("2")]),
                Message::tool_result("1", "read_file", first, false),
                Message::tool_result("2", "read_file", second, false),
            ]
        };
        let mut progress = Progress::new(0);
        let mut messages = both("a", "b");
        messages.extend(both("a", "b"));
        assert!(progress.observe(&messages), "the first of the two");
        assert!(!progress.observe(&messages), "nothing happened since");
        messages.extend(both("a", "c"));
        assert!(progress.observe(&messages));
    }

    #[test]
    fn the_same_step_for_ever_ends_a_turn_in_every_setting() {
        let date = step(("run_command", r#"{"program":"date"}"#), "2026", false);
        let mut progress = Progress::new(0);
        let mut messages = Vec::new();
        for n in 1..=60 {
            // Another result in between, as from a server that has come up.
            messages.extend(if n == 28 { step(("run_command", r#"{"program":"date"}"#), "2027", false) } else { date.clone() });
            progress.observe(&messages);
            assert_eq!(progress.stuck().is_some(), [25, 53].contains(&n), "{n}");
            assert_eq!(progress.steps_in_vain(), (n >= 58).then_some(30), "{n}");
        }
    }

    /// Each try of a build with a time limit gets a little further, and a server needs a while to start.
    #[test]
    fn a_build_that_gets_on_is_no_circle_and_a_try_that_was_left_out_does_not_count() {
        let tries = |says: &dyn Fn(usize) -> String| {
            let mut progress = Progress::new(0);
            let call = ("run_command", r#"{"program":"make"}"#);
            let mut messages = step(call, &says(0), true).to_vec();
            (1..).find(|n| {
                messages.extend(step(call, &format!("{}\n{REPEATED_FAILURE_NOTICE}", says(*n)), true));
                messages.extend(step(call, REFUSED_REPEAT, true));
                progress.observe(&messages);
                progress.steps_in_vain().is_some() || *n == 100
            })
        };
        assert_eq!(tries(&|n| format!("exit status: 1\nbuilt {n} of 200")), Some(100), "never");
        assert_eq!(tries(&|_| "exit status: 7".into()), Some(29), "after 30 real tries");
    }
}

//! Going on after a reply that stopped too early: a blank one, or one cut off at the output limit.

use super::{emit_and_record, EmptyAnswerReason};
use super::extra::Extra;
use super::teaching::{cap_teaching_result, cut_off_call_message};
use super::thinking::strip_inline_thinking;
use crate::error::HarnessError;
use crate::event::HarnessEvent;
use crate::message::{Message, ToolCall};
use crate::phrases::{cut_off_call_finish_phrase, invalid_args_start_phrase};
use crate::session::Session;

/// How often the rest of one answer is asked for.
const MAX_RESTS: usize = 5;
/// How often a model that went blank is asked to go on, until something new happens.
const MAX_BLANKS: usize = 3;
/// The same for one that used up its whole answer length on thinking, because each try is as long.
const MAX_THOUGHT_AWAY: usize = 1;

const AFTER_CIRCLES: &str = "Your last reply wrote one passage again and again, so it was stopped there. Go on after that passage and do not write it again. When nothing is missing, end with one short sentence.";
const AFTER_COLON: &str = "Your last reply ended with a colon and nothing came after it. If a tool call was to follow, make it now. Otherwise write what was to follow, and do not repeat what you wrote.";
const REST: &str = "Your last reply reached the output limit and was cut off. Go on from there: begin with the last word you wrote and do not repeat anything before it.";

pub(super) struct KeepGoing {
    on: bool,
    /// The blank replies since a step last brought something new.
    blanks: usize,
    /// Once the model ran out of room for an edit, keep the same retry budget even
    /// if its next blank reply comes with a different stop reason.
    retry_step: bool,
    /// The answer up to where it was cut off.
    so_far: String,
    rests: usize,
    /// An answer went in circles already.
    circled: bool,
    /// An answer ended with a colon already.
    announced: bool,
}

impl KeepGoing {
    pub(super) fn new(on: bool) -> Self {
        Self { on, blanks: 0, retry_step: false, so_far: String::new(), rests: 0, circled: false, announced: false }
    }

    /// The model called tools, wrote a call as text or was asked for its whole answer again: what
    /// it wrote before does not belong to the answer.
    pub(super) fn start_over(&mut self) {
        self.so_far.clear();
        self.rests = 0;
    }

    /// A step brought something new.
    pub(super) fn got_on(&mut self) {
        self.blanks = 0;
        self.retry_step = false;
    }

    /// When recovering a step, the last retry also has tools. No extra plain-text call.
    pub(super) fn can_ask_without_tools(&self) -> bool {
        !self.retry_step
    }

    /// The first blank replies get another request with the tools.
    pub(super) fn after_blank(&mut self, cause: EmptyAnswerReason, can_edit: bool) -> Option<Extra> {
        let out_of_room = cause == EmptyAnswerReason::ThinkingLengthLimit;
        self.retry_step |= self.on && out_of_room && can_edit;
        let most = if self.retry_step {
            MAX_THOUGHT_AWAY + 1
        } else if out_of_room {
            MAX_THOUGHT_AWAY
        } else {
            MAX_BLANKS
        };
        if !self.on || self.blanks >= most {
            return None;
        }
        self.blanks += 1;
        if self.retry_step {
            let note = if self.blanks == 1 {
                "You reached the output limit before sending an answer or a tool call. Use what you already learned. If work remains, make one small tool call now. Split large changes into separate edits, one function or section at a time. If done, answer briefly."
            } else {
                "There was still no answer or tool call. If work remains, send just the next small call now. For an edit, aim for at most 20 new lines in this call. Otherwise give a short answer."
            };
            return Some(Extra {
                warning: "The model reached its output limit. Eva is asking for a smaller step.",
                note: note.to_string(),
            });
        }
        Some(Extra {
            warning: "Model returned no visible answer; asking it to go on.",
            note: "Your last reply had no answer and no tool call. If work is left, call the next tool now. If not, answer the user's request in plain words, with the facts you found.".to_string(),
        })
    }

    /// Whether the request after a blank reply asks for less thinking. Not the first one, unless
    /// thinking used up the answer: a server puts the level at the beginning of a request and would
    /// read the whole conversation again.
    pub(super) fn thinks_less(&self, cause: EmptyAnswerReason) -> bool {
        self.blanks > 1 || cause == EmptyAnswerReason::ThinkingLengthLimit
    }

    /// The whole answer, when this text is the rest of one.
    pub(super) fn whole(&self, text: &str) -> String {
        if self.so_far.is_empty() {
            text.to_string()
        } else {
            join(&self.so_far, &strip_inline_thinking(text))
        }
    }

    /// Keep an answer that was cut off and ask for the rest. `in_circles`: Eva stopped it, because
    /// it only repeated itself. That is asked for once in a turn.
    pub(super) fn rest_of(&mut self, answer: &str, in_circles: bool) -> Option<Extra> {
        if !self.on || self.rests >= MAX_RESTS || in_circles && self.circled {
            return None;
        }
        self.rests += 1;
        self.so_far = strip_inline_thinking(answer);
        if in_circles {
            self.circled = true;
            return Some(Extra {
                warning: "The model repeated itself, so Eva stopped the answer there and asks for the rest.",
                note: AFTER_CIRCLES.to_string(),
            });
        }
        Some(Extra {
            warning: "The answer reached the output limit; asking for the rest.",
            note: REST.to_string(),
        })
    }

    /// Keep an answer that ends where it announces something, such as "A few quick questions:", and
    /// ask once in a turn for what was to follow.
    pub(super) fn after_colon(&mut self, answer: &str) -> Option<Extra> {
        let answer = strip_inline_thinking(answer);
        let sentence = answer.trim_end().lines().last().is_some_and(|line| line.ends_with(':') && line.split_whitespace().count() > 3);
        if !self.on || self.announced || !sentence {
            return None;
        }
        self.announced = true;
        self.so_far = answer;
        Some(Extra {
            warning: "The answer ended before what it announced; asking for the rest.",
            note: AFTER_COLON.to_string(),
        })
    }

    /// Answer the call at the end of a cut reply without running it, even when a server closed its
    /// brackets. False when the switch is off.
    pub(super) fn answers_cut_call(
        &self,
        session: &mut Session,
        call: &ToolCall,
        window_tokens: usize,
        in_circles: bool,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<bool, HarnessError> {
        if !self.on {
            return Ok(false);
        }
        let (tool_call_id, name) = (call.id.clone(), call.name.clone());
        let summary = invalid_args_start_phrase(&name);
        emit_and_record(session, on_event, HarnessEvent::ToolStarted { tool_call_id, name, summary })?;
        let (tool_call_id, name) = (call.id.clone(), call.name.clone());
        let summary = cut_off_call_finish_phrase(&name);
        emit_and_record(session, on_event, HarnessEvent::ToolFinished { tool_call_id, name, ok: false, summary, change: None, code: None })?;
        let why = if in_circles { circles_message(&call.name) } else { cut_off_message(&call.name, &call.arguments) };
        let why = cap_teaching_result(why, window_tokens);
        session.append_message(Message::tool_result(call.id.clone(), call.name.clone(), why, true))?;
        Ok(true)
    }
}

fn circles_message(tool_name: &str) -> String {
    format!(
        "The call to {tool_name} did not run: its arguments wrote one passage again and again, so the reply was stopped there. Send the call again and say everything once, in short sentences."
    )
}

fn cut_off_message(tool_name: &str, arguments: &str) -> String {
    let incomplete = serde_json::from_str::<serde::de::IgnoredAny>(arguments).is_err();
    if matches!(tool_name, "write_file" | "edit_file") {
        let why = if incomplete { "before the arguments were complete" } else { "and the arguments may be incomplete" };
        return format!(
            "The call to {tool_name} did not run. It was cut off {why}. Use several smaller calls. Edit one short section at a time. For a new file, write a short first part and extend it with edits."
        );
    }
    if incomplete {
        return cut_off_call_message(tool_name);
    }
    format!(
        "The call to {tool_name} did not run: the reply reached its output limit there, so the arguments may be incomplete. Send the call again with shorter arguments; for long text, use several smaller calls."
    )
}

/// Put the rest behind the start. It should begin with the last word of the start again. Some
/// models begin after that word instead, and leave out the space.
fn join(start: &str, rest: &str) -> String {
    let again = repeated(start, rest);
    let needs_space = again == 0
        && start.ends_with(|c: char| in_word(c) || ".,;:!?".contains(c))
        && rest.starts_with(in_word);
    format!("{start}{}{}", if needs_space { " " } else { "" }, &rest[again..])
}

/// A letter or digit of a script that puts spaces between its words.
fn in_word(c: char) -> bool {
    c.is_alphanumeric() && (c < '\u{2E80}' || ('\u{AC00}'..='\u{D7A3}').contains(&c))
}

/// How much of the rest is already the end of the start, counted in whole words. A line break
/// alone does not count, because two of them begin a paragraph.
fn repeated(start: &str, rest: &str) -> usize {
    const LONGEST: usize = 400;
    rest.char_indices()
        .map(|(at, c)| at + c.len_utf8())
        .take(LONGEST)
        .filter(|&len| {
            let again = &rest[..len];
            let inside_word = |before: &str| again.starts_with(in_word) && before.ends_with(in_word);
            !again.trim().is_empty() && start.strip_suffix(again).is_some_and(|before| !inside_word(before))
        })
        .last()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApprovalGate, FinishReason, Harness, HarnessConfig, HarnessTuning, Model, ModelReply, StopReason, ToolSpec, TurnResult, Workspace};
    use std::sync::{atomic::AtomicBool, Mutex};

    struct Script {
        replies: Vec<ModelReply>,
        requests: Mutex<Vec<(bool, String)>>,
    }

    impl Model for Script {
        fn complete(&self, messages: &[Message], tools: &[ToolSpec], _: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
            let mut requests = self.requests.lock().unwrap();
            let note = match messages.last().unwrap() {
                Message::User { content, .. } | Message::Tool { content, .. } => content.to_string(),
                _ => String::new(),
            };
            let reply = self.replies[requests.len()].clone();
            requests.push((!tools.is_empty(), note));
            Ok(reply)
        }
    }

    fn says(text: &str) -> ModelReply {
        ModelReply {
            content: text.into(), reasoning: None, tool_calls: Vec::new(),
            finish_reason: FinishReason::Stop, usage: None, provider_data: None,
        }
    }

    fn blank() -> ModelReply {
        ModelReply { finish_reason: FinishReason::Length, reasoning: Some("Thinking.".into()), ..says("") }
    }

    fn call(name: &str, arguments: &str) -> ModelReply {
        let tool = ToolCall { id: name.into(), name: name.into(), arguments: arguments.into(), provider_data: None };
        ModelReply { tool_calls: vec![tool], finish_reason: FinishReason::ToolCalls, ..says("") }
    }

    fn after_read(writable: bool, max_steps: usize, rest: Vec<ModelReply>) -> (TurnResult, Vec<(bool, String)>, String) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note.txt");
        std::fs::write(&file, "old").unwrap();
        let config = HarnessConfig { tuning: HarnessTuning::in_a_folder(), max_steps, ..HarnessConfig::default() };
        let mut harness = Harness::new(Workspace::new(dir.path()).unwrap(), config);
        if !writable {
            harness.remove_tool("write_file");
            harness.remove_tool("edit_file");
        }
        let mut session = Session::create(dir.path().join("sessions"), "s").unwrap();
        let mut replies = vec![call("read_file", r#"{"path":"note.txt"}"#)];
        replies.extend(rest);
        let script = Script { replies, requests: Mutex::default() };
        let turn = harness.run_turn(&script, &mut session, "Check the note", &mut ApprovalGate::allow_all(), &AtomicBool::new(false), &mut |_| {}).unwrap();
        (turn, script.requests.into_inner().unwrap(), std::fs::read_to_string(file).unwrap())
    }

    #[test]
    fn a_small_edit_can_run_on_the_last_retry_after_thinking_used_up_the_reply() {
        let edit = call("edit_file", r#"{"path":"note.txt","old_text":"old","new_text":"new"}"#);
        let (turn, requests, file) = after_read(true, 8, vec![blank(), blank(), edit, says("Done.")]);
        assert_eq!((turn.steps, turn.answer.as_str(), file.as_str()), (5, "Done.", "new"));
        assert!(requests[2].0 && requests[2].1.contains("one small tool call"));
        assert!(requests[3].0 && requests[3].1.contains("20 new lines"));
    }

    #[test]
    fn blank_retries_stay_within_their_budget_and_the_turn_limit() {
        for max_steps in [2, 3, 10] {
            let (turn, requests, _) = after_read(true, max_steps, vec![blank(); 3]);
            assert_eq!(requests.len(), max_steps.min(4));
            assert_eq!(turn.empty_reason, Some(EmptyAnswerReason::ThinkingLengthLimit));
            assert_eq!(turn.stop_reason, StopReason::LengthLimit);
        }
        let (_, requests, _) = after_read(true, 8, vec![blank(), blank(), says("")]);
        assert_eq!(requests.len(), 4);
    }

    #[test]
    fn read_only_wraps_up_without_tools_and_visible_answers_still_continue() {
        let (turn, requests, _) = after_read(false, 8, vec![blank(), blank(), says("Read.")]);
        assert!(requests[2].0 && !requests[3].0);
        assert_eq!(turn.answer, "Read.");
        let first = ModelReply { finish_reason: FinishReason::Length, ..says("I found") };
        let (turn, requests, _) = after_read(true, 8, vec![first, says("found the note.")]);
        assert_eq!(turn.answer, "I found the note.");
        assert!(requests[2].1.contains("last word"));
    }

    #[test]
    fn a_large_cut_write_is_rejected_even_when_the_server_closes_the_arguments() {
        let mut write = call("write_file", &serde_json::json!({"path":"note.txt", "content":"x".repeat(12_000)}).to_string());
        write.finish_reason = FinishReason::Length;
        for closed in [true, false] {
            if !closed {
                write.tool_calls[0].arguments.pop();
            }
            let (turn, requests, file) = after_read(true, 8, vec![write.clone(), says("No change.")]);
            assert_eq!((turn.teaching_refusals, file.as_str()), (1, "old"));
            assert!(requests[2].1.contains("Edit one short section"));
        }
    }

    #[test]
    fn the_rest_of_an_answer_is_joined_without_a_seam() {
        for (start, rest, whole) in [
            ("Change the conf", "configuration file.", "Change the configuration file."),
            ("Change the", "the file.", "Change the file."),
            ("Change the", "file.", "Change the file."),
            ("Change the ", "file.", "Change the file."),
            ("Change it.", "Then test.", "Change it. Then test."),
            ("Change it.", "\n\nThen test.", "Change it.\n\nThen test."),
            ("| a | b |\n| 1 |", "| 1 | 2 |", "| a | b |\n| 1 | 2 |"),
            ("Call `run", "run()` once.", "Call `run()` once."),
            ("a banana", "a pear", "a banana a pear"),
            ("Größe: 5 Ä", "Äpfel", "Größe: 5 Äpfel"),
            ("Change the", " the file.", "Change the file."),
            ("Change it.\n", "\nThen test.", "Change it.\n\nThen test."),
            ("これはテスト", "テストです", "これはテストです"),
            ("집에", "갑니다.", "집에 갑니다."),
        ] {
            assert_eq!(join(start, rest), whole, "{start:?} and {rest:?}");
        }
    }

    #[test]
    fn thinking_in_the_rest_does_not_remove_the_start() {
        let mut keep_going = KeepGoing::new(true);
        assert!(keep_going.rest_of("<think>plan</think>One two", false).is_some());
        assert_eq!(keep_going.whole("more thoughts</think>two three"), "One two three");
        keep_going.start_over();
        assert_eq!(keep_going.whole("Done."), "Done.");
    }

    #[test]
    fn only_a_sentence_that_announces_something_is_asked_about_and_only_once() {
        for answer in ["Shopping list:", "The two lists are the same.", "```\ndef add(a, b, c, d):\n```", ""] {
            assert!(KeepGoing::new(true).after_colon(answer).is_none(), "{answer}");
        }
        let mut keep_going = KeepGoing::new(true);
        assert!(keep_going.after_colon("I can help. A few quick questions first:\n").is_some());
        assert!(keep_going.after_colon("I can help. A few quick questions first:").is_none());
        assert!(KeepGoing::new(false).after_colon("I can help. A few quick questions first:").is_none());
    }

    #[test]
    fn a_cut_call_is_explained_as_what_it_is() {
        assert!(cut_off_message("write_file", r#"{"path":"a"#).contains("before the arguments were complete"));
        assert!(cut_off_message("write_file", r#"{"path":"a"}"#).contains("may be incomplete"));
    }
}

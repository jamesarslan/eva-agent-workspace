//! What a person asks about a saved conversation: its messages, what fills it, and a copy of it.

use std::borrow::Cow;
use std::ops::RangeBounds;

use super::{Session, SessionRecord, SessionSummary};
use crate::context::{
    build_continuity_section, build_model_view, compose_summary_text, with_shortened_results,
    ContextBudget, DEFAULT_WINDOW_TOKENS,
};
use crate::error::HarnessError;
use crate::kept::Kept;
use crate::message::Message;
use crate::tools::{format_command_line, is_from_a_program};
use serde_json::Value;

const RUN_COMMAND: &str = "run_command";

/// What fills a request, in tokens as Eva counts them. The tools are not in the conversation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Parts {
    pub instructions: usize,
    pub conversation: usize,
}

impl Session {
    /// What the person wrote, with the number of each message, from 1 on. A message that Eva wrote
    /// in their place has a number too, and is left out.
    pub fn asked(&self) -> impl DoubleEndedIterator<Item = (u64, &str)> {
        let asked: Vec<(u64, &str)> = self.numbered().filter_map(|(number, message)| match message {
            Message::User { content, .. } if message.begins_job() => Some((number, content.as_str())),
            _ => None,
        }).collect();
        asked.into_iter()
    }

    /// Every message with the number of the message to the model that it answers or is.
    fn numbered(&self) -> impl Iterator<Item = (u64, &Message)> {
        self.messages().iter().scan(0, |number, message| {
            *number += u64::from(matches!(message, Message::User { .. }));
            Some((*number, message))
        })
    }

    /// The number of the message with which the job began that Eva works on.
    pub(crate) fn job(&self) -> u64 {
        self.asked().next_back().map_or(1, |(number, _)| number)
    }

    /// How often Eva worked on the job that began with this message: once, and once more for every
    /// check that failed.
    pub fn rounds(&self, job: u64) -> usize {
        let after = self.numbered().filter(|(number, message)| *number > job && matches!(message, Message::User { .. }));
        1 + after.take_while(|(_, message)| !message.begins_job()).filter(|(_, message)| !message.is_stopped_note()).count()
    }

    /// The commands that started in the jobs that began with the messages of these numbers.
    pub fn commands(&self, turns: impl RangeBounds<u64>) -> Vec<String> {
        self.command_calls(turns).into_iter().map(|(_, line, _)| line).collect()
    }

    /// `(call_id, shown_line, cwd)` for each command that started in the jobs of `turns`.
    /// Calls whose saved tool result shows they never started (refused, invalid, not found) are
    /// omitted; calls without a saved result are kept because an interrupted turn may have run them.
    pub(crate) fn command_calls(&self, turns: impl RangeBounds<u64>) -> Vec<(String, String, String)> {
        let messages = self.messages();
        let mut number = 0;
        let mut now = 0;
        let mut commands = Vec::new();
        for (i, message) in messages.iter().enumerate() {
            match message {
                Message::User { .. } => {
                    number += 1;
                    if now == 0 || message.begins_job() {
                        now = number;
                    }
                }
                Message::Assistant { tool_calls, .. }
                    if turns.contains(&now) && tool_calls.iter().any(|call| call.name == RUN_COMMAND) =>
                {
                    let mut results: Vec<(&str, &str)> = messages[i + 1..]
                        .iter()
                        .take_while(|next| matches!(next, Message::Tool { .. }))
                        .filter_map(|next| match next {
                            Message::Tool { tool_call_id, content, .. } => Some((tool_call_id.as_str(), content.as_str())),
                            _ => None,
                        })
                        .collect();
                    for call in tool_calls {
                        let result = results
                            .iter()
                            .position(|(id, _)| *id == call.id)
                            .map(|at| results.remove(at).1);
                        if call.name == RUN_COMMAND && result.is_none_or(is_from_a_program) {
                            commands.push((call.id.clone(), line_of(&call.arguments), cwd_of(&call.arguments)));
                        }
                    }
                }
                _ => {}
            }
        }
        commands
    }

    /// The conversation as the next request has it, without the tools.
    pub fn view(&self) -> Vec<Message> {
        let summary = self.latest_summary().map(|summary| {
            let window = self.effective_window().unwrap_or(DEFAULT_WINDOW_TOKENS);
            let usable = ContextBudget::default().with_window(window).usable_tokens();
            match build_continuity_section(
                self.messages(),
                self.continuity_index(),
                summary,
                usable,
                self.estimator(),
                None,
            ) {
                Some(section) => Cow::Owned(SessionSummary {
                    covers_through_message: summary.covers_through_message,
                    summary: compose_summary_text(&summary.summary, Some(&section), false),
                    includes_first: summary.includes_first,
                }),
                None => Cow::Borrowed(summary),
            }
        });
        let start = summary.as_ref().map_or(0, |s| s.covers_through_message);
        build_model_view(
            &with_shortened_results(self.messages(), self.shortened_results(), start),
            summary.as_deref(),
            None,
        )
    }

    pub fn parts(&self) -> Parts {
        let mut parts = Parts::default();
        for message in self.view() {
            let tokens = self.estimator().estimate_message(&message);
            match message {
                Message::System { .. } => parts.instructions += tokens,
                _ => parts.conversation += tokens,
            }
        }
        if let Some(instructions) = self.counted.as_ref().and_then(|count| count.instructions).or(self.unmeasured) {
            parts.instructions = instructions;
        }
        parts
    }

    /// A copy of this conversation with the name `id`, in the same folder: all of it, or what is
    /// before the message `turn` of the person. This one stays as it is.
    pub fn copy(&self, id: &str, turn: Option<u64>) -> Result<Self, HarnessError> {
        super::validate_session_id(id)?;
        let to = self.path().with_file_name(format!("{id}.jsonl"));
        let text = self.log.text()?;
        let (mut asked, mut end) = (0, text.len());
        let mut at = 0;
        for line in text.split_inclusive(|byte| *byte == b'\n') {
            if let Ok(SessionRecord::Message { message: Message::User { .. }, .. }) = SessionRecord::read(String::from_utf8_lossy(line).trim()) {
                asked += 1;
                if turn == Some(asked) {
                    end = at;
                    break;
                }
            }
            at += line.len();
        }
        if turn.is_some_and(|turn| asked < turn) {
            return Err(HarnessError::Session("There is no such message in this conversation.".into()));
        }
        // It takes the name and says when somebody has it already.
        Self::create(self.path().parent().unwrap_or(std::path::Path::new(".")), id)?;
        let title = super::glance(self.path()).and_then(|chat| chat.title);
        std::fs::write(&to, super::named_copy(&text[..end], title.as_deref(), turn))?;
        Kept::beside(self.path()).copy_to(&to, turn)?;
        let copy = Self::load_file(&to)?;
        Ok(Self { workspace: copy.workspace.clone().or_else(|| self.workspace.clone()), ..copy })
    }
}

/// A command the way a person would type it.
fn line_of(args: &str) -> String {
    let args: Value = serde_json::from_str(args).unwrap_or_default();
    let words: Vec<String> = args["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    match (args["program"].as_str().unwrap_or_default(), &words[..]) {
        ("sh" | "bash", [flag, line]) if flag == "-c" => line.clone(),
        (program, words) => format_command_line(program, words, None).trim_start_matches("run: ").to_string(),
    }
}

fn cwd_of(args: &str) -> String {
    let args: Value = serde_json::from_str(args).unwrap_or_default();
    args["cwd"].as_str().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::ToolCall;
    use serde_json::json;

    #[test]
    fn a_copy_ends_before_the_message_and_the_first_one_stays() {
        let dir = std::env::temp_dir().join(format!("eva-parts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut session = Session::create_with_metadata(&dir, "one", "/home/user/demo-repo", "demo").unwrap();
        let run = |line: &str| ToolCall { id: "a".into(), name: RUN_COMMAND.into(), arguments: json!({"program": "cargo", "args": [line]}).to_string(), provider_data: None };
        session.append_message(Message::system("You are Eva.")).unwrap();
        for (text, line) in [("First", "check"), ("Second", "test")] {
            session.append_message(Message::user(text)).unwrap();
            session.append_message(Message::assistant("", None, vec![run(line)])).unwrap();
            session.append_message(Message::tool_result("a", RUN_COMMAND, "exit status: 0", false)).unwrap();
            session.append_message(Message::assistant("Done", None, vec![])).unwrap();
        }
        assert_eq!(session.asked().collect::<Vec<_>>(), [(1, "First"), (2, "Second")]);
        assert_eq!((session.commands(2..=2), session.commands(1..).len()), (vec!["cargo test".to_string()], 2));
        let parts = session.parts();
        assert!(parts.instructions > 0 && parts.conversation > parts.instructions, "{parts:?}");

        let copy = session.copy("two", Some(2)).unwrap();
        assert_eq!((copy.messages().len(), copy.workspace(), copy.model()), (5, Some("/home/user/demo-repo"), Some("demo")));
        assert_eq!(session.copy("three", None).unwrap().messages(), session.messages());
        let title = |session: &Session| crate::glance(session.path()).unwrap().title.unwrap();
        let again = copy.copy("five", None).unwrap();
        let first = title(&session);
        assert_eq!((title(&copy), title(&again)), (format!("{first}, from message 2"), format!("Copy of {first}")));
        let empty = session.copy("six", Some(1)).unwrap();
        assert_eq!(crate::glance(empty.path()).unwrap().title, None, "nothing was said in it yet");
        std::fs::remove_file(empty.path()).unwrap();
        assert!(session.copy("four", Some(3)).is_err() && !dir.join("four.jsonl").exists());
        assert_eq!(Session::load(&dir, "one").unwrap().messages().len(), 9);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn what_eva_writes_after_a_failed_check_belongs_to_the_job_of_the_person() {
        let dir = std::env::temp_dir().join(format!("eva-rounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut session = Session::create_with_metadata(&dir, "one", "/home/user/demo-repo", "demo").unwrap();
        let again = format!("{} You are not done yet.", crate::FROM_EVA);
        for (number, text) in ["First", &again, &again, "Second", &again].into_iter().enumerate() {
            session.append_message(Message::user(text)).unwrap();
            let call = ToolCall { id: "a".into(), name: RUN_COMMAND.into(), arguments: json!({"program": "step", "args": [number.to_string()]}).to_string(), provider_data: None };
            session.append_message(Message::assistant("", None, vec![call])).unwrap();
            assert_eq!(session.job(), if number < 3 { 1 } else { 4 });
        }
        assert_eq!(session.asked().collect::<Vec<_>>(), [(1, "First"), (4, "Second")]);
        assert_eq!((session.rounds(1), session.rounds(4)), (3, 2));
        assert_eq!(session.commands(1..=1), ["step 0", "step 1", "step 2"]);
        assert_eq!(session.commands(4..), ["step 3", "step 4"]);
        assert_eq!(session.copy("two", Some(4)).unwrap().messages().len(), 6);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn instructions_stay_as_measured_at_the_first_answer_until_tools_change() {
        let dir = std::env::temp_dir().join(format!("eva-parts-stable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut session = Session::create_with_metadata(&dir, "stable", "/home/user/demo-repo", "demo").unwrap();
        let spec = |name: &str| crate::tool::ToolSpec {
            name: name.into(),
            description: "Read a file from the workspace.".into(),
            parameters_schema: json!({"type": "object", "properties": {"path": {"type": "string"}}}),
        };
        let tools = vec![spec("read_file"), spec("edit_file"), spec("run_command")];
        let system = Message::system("You are Eva. ".repeat(400));
        let first_user = Message::user("Hello.");
        session.append_message(first_user.clone()).unwrap();
        session.count_request(&[system.clone(), first_user.clone()], &tools, crate::context::SentBack::default(), 0, 2_750);
        session.append_message(Message::assistant("Hi.", None, Vec::new())).unwrap();
        let first = session.parts().instructions;
        assert!(first > 2_500 && first < 2_750, "measured at first answer: {first}");

        // The conversation grows with a different chars-per-token rate; instructions stay fixed.
        let big = Message::user("x".repeat(40_000));
        session.append_message(big.clone()).unwrap();
        session.count_request(&[system.clone(), first_user.clone(), big.clone()], &tools, crate::context::SentBack::default(), 0, 18_000);
        session.append_message(Message::assistant("Noted.", None, Vec::new())).unwrap();
        assert_eq!(session.parts().instructions, first);
        assert_eq!(Session::load(&dir, "stable").unwrap().parts().instructions, first);

        // When the tools change, instructions follow the change.
        let mut more_tools = tools.clone();
        more_tools.push(spec("search_files"));
        more_tools.push(spec("list_dir"));
        session.count_request(&[system.clone(), first_user.clone(), big.clone()], &more_tools, crate::context::SentBack::default(), 0, 18_400);
        let after_tools = session.parts().instructions;
        assert!(after_tools > first, "expected more instructions after adding tools: {first} -> {after_tools}");

        // A summary is asked for without tools and says nothing about them.
        let summary = [Message::system("Shorten this."), first_user.clone()];
        session.count_request(&summary, &[], crate::context::SentBack::default(), 0, 60);
        assert_eq!(session.parts().instructions, after_tools);

        // Another model measures its own instructions on its first answer, not on a summary.
        session.next_model("other-model");
        let plain = crate::context::TokenEstimator::raw_estimate_instructions(&[system.clone()], &more_tools);
        assert_eq!(session.parts().instructions, plain, "until then they are estimated, with the tools");
        session.count_request(&summary, &[], crate::context::SentBack::default(), 0, 60);
        assert_eq!(session.parts().instructions, plain);
        session.count_request(&[system, first_user], &tools, crate::context::SentBack::default(), 0, 1_900);
        let other = session.parts().instructions;
        assert!(other < 1_900 && other != after_tools, "other model: {other}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

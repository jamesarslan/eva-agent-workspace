//! Ask the model for the summary that takes the place of the oldest turns.

use std::borrow::Cow;
use std::sync::atomic::Ordering;

use super::super::extra::with_notes;
use super::{strip_inline_thinking, Harness, Room};
use crate::context::{
    build_summary_prompt, conversation_text, excerpt_instead_of_summary, summary_question_in_place, too_long_reason,
    SummaryStyle,
};
use crate::message::{FinishReason, Message, ModelReply};
use crate::session::Session;
use crate::tool::ToolSpec;

/// The turns that go away, and what was known of the ones before them.
pub(super) struct OldTurns<'a> {
    pub(super) earlier: Option<&'a str>,
    pub(super) messages: &'a [Message],
    pub(super) range: (usize, usize),
    pub(super) style: SummaryStyle,
    /// Tokens they take now, together with the earlier summary.
    pub(super) tokens: usize,
    /// A summary of this many tokens is no use.
    pub(super) too_wordy: usize,
    /// Optional words from `/compact WORDS` telling the summary what to keep.
    pub(super) focus: Option<&'a str>,
}

/// What came of one request.
enum Answer {
    Summary(String),
    /// A reply that is no summary.
    Useless,
    /// The server says that the request is too long.
    TooLong,
    /// The server does not take the request for another reason.
    Refused,
    /// The person stopped it, or the server has a trouble that passes.
    Stopped,
}

impl Harness {
    /// The text that replaces `old`: a summary, or an excerpt when the model does not write one.
    /// `None` when the turns have to stay for now: the step itself meets the trouble next and
    /// reports it.
    pub(super) fn replacement_for(
        &self,
        session: &Session,
        room: &Room,
        view: &[Message],
        old: &OldTurns,
    ) -> Option<String> {
        if let Some(request) = self.request_in_place(session, room, view, old.style, old.focus) {
            match self.ask(room, &request, room.specs, old.too_wordy) {
                Answer::Summary(text) => return Some(text),
                Answer::Stopped => return None,
                Answer::Useless | Answer::TooLong | Answer::Refused => {}
            }
        }
        match self.ask_with_text(room, old) {
            Answer::Summary(text) => Some(text),
            Answer::Stopped | Answer::Refused => None,
            Answer::Useless | Answer::TooLong => {
                let turns = conversation_text(None, old.messages, old.range, old.style);
                let longest = (old.tokens * 2).min(room.budget.window_tokens / 4);
                Some(excerpt_instead_of_summary(old.earlier, &turns, longest))
            }
        }
    }

    /// The conversation as the server has it, with the question at its end. `None` when that leaves
    /// no room for the reply or was not asked for.
    fn request_in_place(
        &self,
        session: &Session,
        room: &Room,
        view: &[Message],
        style: SummaryStyle,
        focus: Option<&str>,
    ) -> Option<Vec<Message>> {
        if !self.config.tuning.summary_in_place {
            return None;
        }
        let messages = session.messages();
        // What the model has not answered yet would be answered in place of the question.
        // Notes in one place are one message.
        let unanswered = usize::from(session.notes().iter().any(|(after, _)| *after == messages.len()))
            + usize::from(matches!(messages.last(), Some(Message::User { .. })));
        // Results that are shortened for one request at a time were short in the last one too, so
        // the server knows most of `view`. Where they are remembered, it has only seen them whole.
        let shortened = (!self.config.tuning.steady_compaction).then_some(view);
        let split_replies = self.config.tuning.keep_going;
        room.before.iter().map(Vec::as_slice).chain(shortened).find_map(|view| {
            let request = with_notes(session, Cow::Borrowed(view), Vec::new(), split_replies);
            let mut request = self.with_known_names(self.with_pictures(request)).into_owned();
            request.truncate(request.len().saturating_sub(unanswered));
            request.push(Message::user(summary_question_in_place(style, focus)));
            (session.estimator().estimate_request(&request, room.specs) <= room.budget.usable_tokens()).then_some(request)
        })
    }

    /// Send the old turns as text. A server that refuses this as too long gets half of it once:
    /// a summary of less still says more than an excerpt.
    fn ask_with_text(&self, room: &Room, old: &OldTurns) -> Answer {
        let request = |style| build_summary_prompt(old.earlier, old.messages, old.range, style, old.focus);
        let first = request(old.style);
        let answer = self.ask(room, &first, &[], old.too_wordy);
        let Answer::TooLong = answer else { return answer };
        let sent = first.iter().map(|m| if let Message::User { content, .. } = m { content.chars().count() } else { 0 });
        let smaller = SummaryStyle { max_input_chars: sent.sum::<usize>() / 2, smaller: true, ..old.style };
        self.ask(room, &request(smaller), &[], old.too_wordy)
    }

    fn ask(&self, room: &Room, request: &[Message], specs: &[ToolSpec], too_wordy: usize) -> Answer {
        if room.cancel.load(Ordering::Relaxed) {
            return Answer::Stopped;
        }
        crate::model::clear_reported_cost();
        let result = room.model.complete_stream(request, specs, room.cancel, &mut |_| {}, &mut |_| {});
        let reported_cost = crate::model::take_reported_cost();
        if room.cancel.load(Ordering::Relaxed) {
            return Answer::Stopped;
        }
        match result {
            Ok(reply) if reply.finish_reason == FinishReason::Cancelled => Answer::Stopped,
            Ok(reply) => {
                if let Some(observe) = &self.config.usage_observer {
                    crate::model::with_reported_cost(reported_cost, || {
                        observe(reply.usage.as_ref(), None);
                    });
                }
                match usable_summary(&reply) {
                    Some(text) if text.chars().count().div_ceil(4) < too_wordy => Answer::Summary(text),
                    _ => Answer::Useless,
                }
            }
            Err(err) if too_long_reason(&err).is_some() => Answer::TooLong,
            Err(err) if err.is_retryable() => Answer::Stopped,
            Err(_) => Answer::Refused,
        }
    }
}

/// The text of a finished summary. One that was cut, blocked or mixed with calls is not used.
fn usable_summary(reply: &ModelReply) -> Option<String> {
    let cut = matches!(reply.finish_reason, FinishReason::Length | FinishReason::ContentFilter);
    let text = strip_inline_thinking(&reply.content).trim().to_owned();
    (!cut && reply.tool_calls.is_empty() && !text.is_empty()).then_some(text)
}

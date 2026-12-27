//! One more request where the turn would have ended, and what Eva says to the model for it.

use std::borrow::Cow;
use std::sync::Arc;

use super::keep_going::KeepGoing;
use super::repeats::Repeats;
use super::thinking::strip_inline_thinking;
use super::{emit_and_record, finish_turn, stop_reason_for, EmptyAnswerReason, Harness, TurnResult};
use crate::context::SUMMARY_START;
use crate::error::HarnessError;
use crate::event::HarnessEvent;
use crate::message::{FinishReason, Message, ModelReply, Usage};
use crate::session::Session;

/// Why the model is asked to go on.
pub(super) struct Extra {
    /// For the person.
    pub(super) warning: &'static str,
    /// For the model.
    pub(super) note: String,
}

/// What the caller still wants from the model before its answer counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastAsk {
    /// For the person. It arrives as a [`HarnessEvent::Warning`].
    pub warning: &'static str,
    /// For the model, which reads it once. It stays out of the conversation.
    pub note: String,
}

/// Looks at the answer that would end the turn. It is asked until it wants something, so at most
/// one of its requests goes out in a turn.
pub type LastCheck = Arc<dyn Fn(&str) -> Option<LastAsk> + Send + Sync>;

/// How the turn would have ended. It ends like this after all when the model does not get to
/// another answer.
pub(super) struct Ending {
    pub(super) answer: String,
    pub(super) reasoning: Option<String>,
    pub(super) finish_reason: FinishReason,
    pub(super) empty_reason: Option<EmptyAnswerReason>,
}

impl Ending {
    /// Whether this answer counts more than the reply that came after it. A blank reply never
    /// replaces an answer. More work, a call written as text or a stopped reply does not replace a
    /// whole one.
    pub(super) fn beats(&self, reply: &ModelReply, printed_call: bool) -> bool {
        let no_answer_yet =
            printed_call || !reply.tool_calls.is_empty() || reply.finish_reason == FinishReason::Cancelled;
        !self.answer.is_empty()
            && if no_answer_yet {
                self.finish_reason != FinishReason::Length
            } else {
                strip_inline_thinking(&reply.content).trim().is_empty()
            }
    }

    /// End the turn like this. `why` tells the person what kept the model from going further.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish(
        self,
        why: String,
        session: &mut Session,
        steps: usize,
        last_usage: Option<Usage>,
        repeats: &Repeats,
        teaching_refusals: usize,
        not_asked_after_declines: usize,
        waited_for_loading: bool,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<TurnResult, HarnessError> {
        emit_and_record(session, on_event, HarnessEvent::Warning { message: why })?;
        finish_turn(
            session,
            on_event,
            self.answer,
            self.reasoning,
            stop_reason_for(&self.finish_reason),
            steps,
            last_usage,
            false,
            repeats.repeated_reads,
            teaching_refusals,
            not_asked_after_declines,
            repeats.repeated_failures,
            self.empty_reason,
            waited_for_loading,
            false,
        )
        .map(|turn| TurnResult { declined: self.finish_reason == FinishReason::ContentFilter, ..turn })
    }
}

/// The answer and thinking of the turn after this reply.
pub(super) fn answer_after(
    ending: &Option<Ending>,
    keep_going: &KeepGoing,
    reply: &ModelReply,
) -> (String, Option<String>) {
    match ending {
        Some(ending) => (ending.answer.clone(), ending.reasoning.clone()),
        None => (keep_going.whole(&reply.content), reply.reasoning.clone()),
    }
}

/// For the person, when a limit ends the turn before the model finished its check.
pub(super) const CHECK_NOT_FINISHED: &str =
    "The model did not finish checking its work. Its answer from before the check counts.";

impl Harness {
    pub(super) fn ask_to_go_on(
        &self,
        session: &mut Session,
        extra: Extra,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<(), HarnessError> {
        session.add_note(extra.note);
        emit_and_record(session, on_event, HarnessEvent::Warning { message: extra.warning.to_string() })
    }
}

/// The view with what Eva says to the model in between: the explanations, each with the number of
/// messages it stands after, and the notes of this turn. All that stands in one place is one
/// message, and `split_replies` puts a line between two replies where a note of an earlier turn is
/// gone: many chat templates refuse two messages of the user or of the model in a row.
pub(super) fn with_notes<'v>(
    session: &Session,
    view: Cow<'v, [Message]>,
    explanations: Vec<(usize, String)>,
    split_replies: bool,
) -> Cow<'v, [Message]> {
    // The view ends with the same messages as the session, however its beginning was shortened, so
    // places are counted from the end.
    let summarized = session.latest_summary().map_or(0, |s| s.covers_through_message);
    let messages = session.messages().len();
    let notes = session.notes().iter().filter(|(after, _)| *after >= summarized);
    let mut said = explanations;
    said.extend(notes.map(|(after, text)| (view.len().saturating_sub(messages - after), text.clone())));
    if split_replies {
        let between = (1..view.len()).filter(|&after| is_reply(&view[after - 1]) && is_reply(&view[after]));
        let silent: Vec<usize> = between.filter(|after| said.iter().all(|(place, _)| place != after)).collect();
        said.extend(silent.into_iter().map(|after| (after, WENT_ON.to_string())));
    }
    if said.is_empty() {
        return view;
    }
    let mut request = Vec::with_capacity(view.len() + said.len());
    for after in 0..=view.len() {
        request.extend(after.checked_sub(1).map(|at| view[at].clone()));
        let here: Vec<&str> = said.iter().filter(|(place, _)| *place == after).map(|(_, text)| text.as_str()).collect();
        if !here.is_empty() {
            request.push(Message::user(here.join("\n\n")));
        }
    }
    Cow::Owned(request)
}

const WENT_ON: &str = "[Automatic note, not from the user] Go on.";

fn is_reply(message: &Message) -> bool {
    matches!(message, Message::Assistant { content, .. } if !content.starts_with(SUMMARY_START))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::build_model_view;

    #[test]
    fn notes_keep_their_place_when_the_beginning_is_summarized() {
        let dir = std::env::temp_dir().join(format!("eva-notes-{}", std::process::id()));
        let mut session = Session::create(&dir, "s").unwrap();
        for text in ["Go", "one", "two", "three"] {
            session.append_message(Message::user(text)).unwrap();
            session.add_note(format!("after {text}"));
        }
        let texts = |session: &Session| -> Vec<String> {
            let view = build_model_view(session.messages(), session.latest_summary(), None);
            with_notes(session, Cow::Owned(view), Vec::new(), false)
                .into_owned()
                .into_iter()
                .map(|message| match message {
                    Message::User { content, .. } | Message::Assistant { content, .. } => content.into_string(),
                    other => panic!("{other:?}"),
                })
                .collect()
        };
        assert_eq!(texts(&session), ["Go", "after Go", "one", "after one", "two", "after two", "three", "after three"]);

        session.append_summary(3, "Short.").unwrap();
        assert_eq!(
            texts(&session),
            ["Go", "[Summary of earlier conversation]\nShort.", "after two", "three", "after three"]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

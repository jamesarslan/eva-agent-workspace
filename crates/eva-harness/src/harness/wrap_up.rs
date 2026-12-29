//! How a turn ends without a normal answer: at a limit, or after an empty reply.

use crate::cancel::CancelRef;

use super::printed_calls::called_in_text;
use super::repeats::Repeats;
use super::thinking::{strip_inline_thinking, Thinking};
use super::{emit_and_record, finish_turn, Harness, TurnResult};
use crate::error::HarnessError;
use crate::event::{HarnessEvent, StopReason};
use crate::line_numbers::{strip_answer_line_numbers, ShownListings};
use crate::message::{FinishReason, Message, Usage};
use crate::model::Model;
use crate::session::Session;

const MAX_STEPS_WRAP_UP_PROMPT: &str =
    "You have reached the step limit for this turn. No tools are available now. Briefly say what is done and what is left.";

const MAX_TOOL_CALLS_WRAP_UP_PROMPT: &str =
    "You have reached the tool-call limit for this turn. No tools are available now. Briefly say what is done and what is left.";

const NO_PROGRESS_WRAP_UP_PROMPT: &str =
    "Your last steps brought only plans, and errors or results you already had. No tools are available now. Briefly say what is done, what is left and what is in the way.";

pub(super) const EMPTY_ANSWER_FOLLOW_UP_PROMPT: &str =
    "Your previous reply after the tool results was empty. Answer the user's request now in plain words, including the specific facts you found.";

pub(super) const PLAIN_TEXT_FOLLOW_UP_PROMPT: &str =
    "Answer the user's request now in plain text without thinking aloud.";

pub(super) const NOT_ASKED_WRAP_UP_SENTENCE: &str =
    "At the end of your answer, add one short sentence listing what you did not do because approval was not asked, and note that the user can ask again to allow it.";

/// Why a request failed, for a message that is saved: without the text of the provider, which can
/// hold addresses and project names.
pub(super) fn failure_reason(err: &HarnessError) -> String {
    match (err, err.to_string()) {
        (HarnessError::ModelHttp { status, .. }, _) => format!("the model server returned HTTP {status}"),
        (_, text) if text.contains("://") => "the connection to the model failed".to_string(),
        (_, text) => text,
    }
}

pub(super) enum LimitKind {
    NoProgress(usize),
    RepeatedSources,
    Steps(usize),
    ToolCalls(usize),
}

pub(super) struct FinalReport {
    prompt: &'static str,
    complete: fn(&[Message], &str) -> bool,
}

impl Harness {
    /// For bounded investigations the final tool-free request can deliver the
    /// assignment itself. Only a normal stop with evidence accepted by the
    /// caller counts. This replaces the summary request without adding a call.
    pub fn with_final_report(mut self, prompt: &'static str, complete: fn(&[Message], &str) -> bool) -> Self {
        self.final_report = Some(FinalReport { prompt, complete });
        self
    }

    /// Whether the reply to a request without tools says something to the person. A call written as
    /// text does not.
    pub(super) fn answers(&self, session: &Session, reply: &str) -> bool {
        let printed_call = || {
            self.config.tuning.explain_printed_calls
                && called_in_text(reply, &self.active_tool_specs(session)).is_some()
        };
        !strip_inline_thinking(reply).trim().is_empty() && !printed_call()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn wrap_up_at_limit(
        &self,
        model: &dyn Model,
        session: &mut Session,
        limit_kind: LimitKind,
        mut last_answer: String,
        mut last_reasoning: Option<String>,
        steps: usize,
        tool_calls_executed: usize,
        mut last_usage: Option<Usage>,
        repeats: &Repeats,
        teaching_refusals: usize,
        not_asked_after_declines: usize,
        mut waited_for_loading: bool,
        shown_listings: &ShownListings,
        cancel: CancelRef<'_>,
        on_event: &mut dyn FnMut(&HarnessEvent),
    ) -> Result<TurnResult, HarnessError> {
        let mut concluded = false;
        let (warning_msg, wrap_prompt, fallback_answer) = match limit_kind {
            LimitKind::NoProgress(vain) => (
                format!("The last {vain} steps brought nothing new; asking for a final summary without tools."),
                NO_PROGRESS_WRAP_UP_PROMPT,
                format!("Stopped after {steps} steps because the last {vain} brought nothing new. No further summary was returned."),
            ),
            LimitKind::RepeatedSources => (
                "The last reads repeated earlier evidence. Asking for an answer from the sources already checked.".to_owned(),
                "Answer the user from the available evidence. Cite the sources you checked, distinguish conflicting figures and state what remains unverified. No more tools are available.",
                "Repeated reads found no new evidence. I could not finish the answer.".to_owned(),
            ),
            LimitKind::Steps(limit) => (
                format!(
                    "Reached the step limit ({limit}); asking for a final summary without tools."
                ),
                MAX_STEPS_WRAP_UP_PROMPT,
                format!(
                    "Reached the step limit ({steps} steps) before finishing. No further summary was returned."
                ),
            ),
            LimitKind::ToolCalls(limit) => (
                format!(
                    "Reached the tool-call limit ({limit}); asking for a final summary without tools."
                ),
                MAX_TOOL_CALLS_WRAP_UP_PROMPT,
                format!(
                    "Reached the tool-call limit ({tool_calls_executed} tool calls) before finishing. No further summary was returned."
                ),
            ),
        };

        emit_and_record(
            session,
            on_event,
            HarnessEvent::Warning {
                message: warning_msg,
            },
        )?;

        let wrap_prompt = self.final_report.as_ref().map_or(wrap_prompt, |report| report.prompt);
        let said = session.notes().len();
        session.add_note(if not_asked_after_declines > 0 {
            format!("{wrap_prompt} {NOT_ASKED_WRAP_UP_SENTENCE}")
        } else {
            wrap_prompt.to_string()
        });
        let mut wrap_view = self.make_room(model, session, &[], false, cancel.flag(), on_event)?;
        if cancel.is_stopped() {
            return finish_turn(
                session,
                on_event,
                last_answer,
                last_reasoning,
                StopReason::Cancelled,
                steps,
                last_usage,
                false,
                repeats.repeated_reads,
                teaching_refusals,
                not_asked_after_declines,
                repeats.repeated_failures,
                None,
                waited_for_loading,
                cancel.is_by_person(),
            );
        }
        let mut no_tools = Vec::new();
        let wrapped = self.call_model_with_retries(
            model,
            session,
            repeats,
            &mut wrap_view,
            &mut no_tools,
            false,
            Thinking { less: true },
            cancel.flag(),
            on_event,
        );
        session.keep_notes(said);
        match wrapped {
            Ok((mut reply, stream_events, call_meta, _)) => {
                waited_for_loading |= call_meta.waited_for_loading;
                for ev in stream_events {
                    session.append_event(ev)?;
                }
                reply.content = strip_answer_line_numbers(&reply.content, shown_listings);
                if reply.finish_reason == FinishReason::Cancelled {
                    if !reply.content.is_empty() || reply.reasoning.is_some() {
                        last_answer = reply.content.clone();
                        last_reasoning = reply.reasoning.clone();
                        last_usage = reply.usage.clone();
                        session.append_message(Message::assistant(
                            reply.content,
                            reply.reasoning,
                            Vec::new(),
                        ))?;
                    }
                    return finish_turn(
                        session,
                        on_event,
                        last_answer,
                        last_reasoning,
                        StopReason::Cancelled,
                        steps,
                        last_usage,
                        false,
                        repeats.repeated_reads,
                        teaching_refusals,
                        not_asked_after_declines,
                        repeats.repeated_failures,
                        None,
                        waited_for_loading,
                        cancel.is_by_person(),
                    );
                }
                last_reasoning = reply.reasoning.clone();
                last_usage = reply.usage.clone();
                if self.answers(session, &reply.content) {
                    concluded = reply.finish_reason == FinishReason::Stop
                        && reply.tool_calls.is_empty()
                        && match &self.final_report {
                            Some(report) => (report.complete)(session.messages(), strip_inline_thinking(&reply.content).trim()),
                            None => matches!(limit_kind, LimitKind::RepeatedSources),
                        };
                    last_answer = reply.content.clone();
                    session.append_message(Message::assistant_with_provider_data(
                        reply.content,
                        reply.reasoning,
                        Vec::new(),
                        reply.provider_data,
                    ))?;
                } else if strip_inline_thinking(&last_answer).trim().is_empty() {
                    last_answer = fallback_answer;
                    session.append_message(Message::assistant(
                        last_answer.clone(),
                        reply.reasoning,
                        Vec::new(),
                    ))?;
                }
            }
            Err(err) => {
                emit_and_record(
                    session,
                    on_event,
                    HarnessEvent::Warning {
                        message: format!("Could not get a final summary at the limit: {}", failure_reason(&err)),
                    },
                )?;
                if last_answer.trim().is_empty() {
                    last_answer = fallback_answer;
                    session.append_message(Message::assistant(
                        last_answer.clone(),
                        None,
                        Vec::new(),
                    ))?;
                }
            }
        }

        let reason = match limit_kind {
            _ if concluded => StopReason::Completed,
            LimitKind::NoProgress(_) => StopReason::NoProgress,
            _ => StopReason::MaxSteps,
        };
        finish_turn(
            session,
            on_event,
            last_answer,
            last_reasoning,
            reason.clone(),
            steps,
            last_usage,
            reason == StopReason::MaxSteps,
            repeats.repeated_reads,
            teaching_refusals,
            not_asked_after_declines,
            repeats.repeated_failures,
            None,
            waited_for_loading,
            false,
        )
    }
}

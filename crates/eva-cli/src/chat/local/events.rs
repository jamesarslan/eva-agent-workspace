//! What the harness reports, in the words a turn is shown with.

use crate::chat::turn::TurnEvent;
use crate::harness_cmd::{step_begins, step_is_over};
use eva_harness::{step_words, HarnessError, HarnessEvent, StopReason, TurnResult};
use eva_tui::panels::{Step, StepKind, StepState};

pub(crate) fn translate(event: &HarnessEvent) -> Option<TurnEvent> {
    Some(match event {
        HarnessEvent::ThinkingDelta { text } => TurnEvent::Thinking(text.clone()),
        HarnessEvent::TextDelta { text } => TurnEvent::Text(text.clone()),
        HarnessEvent::ModelRetrying { attempt, max_attempts, message, .. } => {
            let why = message.split(" Retrying ").next().unwrap_or(message).to_string();
            TurnEvent::Again { why, attempt: *attempt as u32, of: *max_attempts as u32 }
        }
        HarnessEvent::ModelWorking { message, .. } => TurnEvent::Doing(message.clone()),
        HarnessEvent::Warning { message } => TurnEvent::Note(message.clone()),
        HarnessEvent::ToolStarted { tool_call_id, name, summary } => {
            TurnEvent::Step(Step { kind: kind(name), ..Step::said(tool_call_id, StepState::Running, &step_begins(name, summary)) })
        }
        HarnessEvent::ToolFinished { tool_call_id, name, ok, summary, change, code } => {
            let words = step_words(*ok, summary, change.as_ref(), *code);
            let change = change.clone().unwrap_or_default();
            TurnEvent::Step(Step {
                kind: kind(name),
                path: Some(change.path).filter(|path| !path.is_empty()),
                added: change.added,
                removed: change.removed,
                note: words.note,
                ..Step::said(tool_call_id, StepState::named(words.state), &step_is_over(name, &words.label))
            })
        }
        HarnessEvent::ContextCompacted { tokens_before, tokens_after, .. } => {
            TurnEvent::Note(format!("Made room in the conversation: about {tokens_before} tokens down to {tokens_after}."))
        }
        HarnessEvent::ContextWindowLowered { new_window, .. } => {
            TurnEvent::Note(format!("The model holds less than expected: now counting on {new_window} tokens."))
        }
        HarnessEvent::TodoUpdated { items } => TurnEvent::Todo(items.clone()),
        HarnessEvent::TurnFinished { reason, steps } => match reason {
            // The row at the end says it.
            StopReason::Completed | StopReason::Cancelled => return None,
            StopReason::MaxSteps => TurnEvent::Note(format!("Stopped at the limit of {steps} steps. Send \"go on\" to continue.")),
            StopReason::NoProgress => TurnEvent::Note(format!("Stopped after {steps} steps: the last ones made no progress.")),
            StopReason::LengthLimit => TurnEvent::Note("Stopped: the answer reached the longest length this model allows.".into()),
        },
        HarnessEvent::QuestionsPending { .. } | HarnessEvent::QuestionsAnswered { .. } => return None,
    })
}

fn kind(tool: &str) -> StepKind {
    StepKind::named(eva_harness::step_kind(tool))
}

/// What to tell the person when a turn did not work.
pub(crate) fn trouble(result: Option<Result<TurnResult, HarnessError>>) -> Option<String> {
    let error = match result {
        Some(Ok(_)) => return None,
        Some(Err(error)) => error,
        None => return Some("Something went wrong inside Eva while answering.".to_string()),
    };
    Some(if let Some(problem) = eva_model_vertex::key_problem(&error) {
        problem.to_string()
    } else if eva_model_vertex::is_reauth_error(&error) {
        eva_model_vertex::REAUTH_MESSAGE.to_string()
    } else if eva_model_vertex::is_gcloud_missing_error(&error) {
        eva_model_vertex::GCLOUD_MISSING_MESSAGE.to_string()
    } else {
        crate::harness_cmd::plain_model_error(&error)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refused_vertex_key_shows_its_exact_sentence() {
        let err = HarnessError::Model(eva_router::GOOGLE_KEY_REFUSED.into());
        assert_eq!(
            trouble(Some(Err(err))).as_deref(),
            Some(eva_router::GOOGLE_KEY_REFUSED)
        );
    }
}

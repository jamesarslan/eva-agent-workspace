//! An answer from the loop itself in the place of a result.

use super::emit_and_record;
use crate::error::HarnessError;
use crate::event::HarnessEvent;
use crate::message::{Message, ToolCall};
use crate::session::Session;

/// Finish a call that did not run: `summary` is for the person, `why` for the model.
pub(super) fn answer_without_running(
    session: &mut Session,
    on_event: &mut dyn FnMut(&HarnessEvent),
    call: &ToolCall,
    summary: String,
    why: String,
) -> Result<(), HarnessError> {
    let (tool_call_id, name) = (call.id.clone(), call.name.clone());
    emit_and_record(session, on_event, HarnessEvent::ToolFinished { tool_call_id, name, ok: false, summary, change: None, code: None })?;
    session.append_message(Message::tool_result(call.id.clone(), call.name.clone(), why, true))
}

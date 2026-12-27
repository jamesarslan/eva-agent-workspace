//! Every call needs a result: strict providers refuse a request in which one is missing.

use crate::error::HarnessError;
use crate::message::{Message, ToolCall};
use crate::session::Session;

pub(super) const TURN_STOPPED: &str = "Not run: the turn was stopped.";

const RESULT_UNKNOWN: &str =
    "No result was saved for this call because the turn ended early. It may have run, so check before you repeat it.";

/// Say for each of these calls why it was not run.
pub(super) fn record_not_run(session: &mut Session, calls: &[ToolCall], why: &str) -> Result<(), HarnessError> {
    for call in calls {
        session.append_message(Message::tool_result(call.id.clone(), call.name.clone(), why, true))?;
    }
    Ok(())
}

/// Add the results that a crash or an error kept out of the session. Only the request gets them.
/// Ids are compared within one reply, because some servers use the same ones in every reply.
pub(super) fn answer_open_calls(view: Vec<Message>) -> Vec<Message> {
    let mut answered = Vec::with_capacity(view.len());
    let mut rest = view.into_iter().peekable();
    while let Some(message) = rest.next() {
        let calls: Vec<(String, String)> = match &message {
            Message::Assistant { tool_calls, .. } => {
                tool_calls.iter().map(|call| (call.id.clone(), call.name.clone())).collect()
            }
            _ => Vec::new(),
        };
        answered.push(message);
        let mut results = Vec::new();
        while let Some(result) = rest.next_if(|next| matches!(next, Message::Tool { .. })) {
            results.push(result);
        }
        for (id, name) in calls {
            let found = results
                .iter()
                .position(|r| matches!(r, Message::Tool { tool_call_id, .. } if *tool_call_id == id));
            answered.push(match found {
                Some(at) => results.remove(at),
                None => Message::tool_result(id, name, RESULT_UNKNOWN, true),
            });
        }
        answered.extend(results);
    }
    answered
}

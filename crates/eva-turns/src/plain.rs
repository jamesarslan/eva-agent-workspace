//! An answer in plain text, without tools, from a lane that `eva-router` cannot ask itself.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::Duration;

use eva_harness::{ContextBudget, Message};
use eva_router::{Lane, ModelPurpose, RouteRequest};

use crate::context_store::ContextWindowStore;
use crate::fitted::prepare_lane;
use crate::lane_model::LaneModelOptions;

/// Ask the ChatGPT sign-in of `lane`. Returns the model and its answer.
pub fn ask_sign_in(lane: &Lane, request: &RouteRequest<'_>) -> Result<(String, String), String> {
    let mut lane = lane.clone();
    if request.purpose != ModelPurpose::Reasoning && lane.limits.thinking_level.trim().is_empty() {
        lane.limits.thinking_level = "low".into();
    }
    let store = ContextWindowStore::in_memory();
    let ready = prepare_lane(&lane, request.purpose, &LaneModelOptions::new(), &ContextBudget::default(), &store)
        .map_err(|e| e.to_string())?;
    let past = request.history.iter().map(|(role, text)| match role.as_str() {
        "assistant" => Message::assistant(text, None, Vec::new()),
        _ => Message::user(text),
    });
    let messages: Vec<Message> = std::iter::once(Message::system(request.system_prompt))
        .chain(past)
        .chain([Message::user(request.user_msg)])
        .collect();

    let too_late = AtomicBool::new(false);
    let (done, wait) = channel::<()>();
    let reply = std::thread::scope(|scope| {
        if lane.limits.timeout_secs > 0 {
            let limit = Duration::from_secs(lane.limits.timeout_secs);
            let too_late = &too_late;
            scope.spawn(move || {
                if wait.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                    too_late.store(true, Ordering::Relaxed);
                }
            });
        }
        let reply = ready.model.complete_stream(&messages, &[], &too_late, &mut |_| {}, &mut |_| {});
        drop(done);
        reply
    });
    if too_late.load(Ordering::Relaxed) {
        return Err("no answer in time".into());
    }
    let text = reply.map_err(|e| e.to_string())?.content.trim().to_string();
    if text.is_empty() { Err("the model returned no text".into()) } else { Ok((ready.model_id, text)) }
}

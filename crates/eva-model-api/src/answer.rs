//! What the readers of both services share.

use eva_harness::{FinishReason, HarnessError, ModelReply, Stage, ToolCall, Usage};
use serde_json::Value;

use crate::kept::{pack, Place, BETWEEN};
use crate::trouble::Error;
use crate::Service;

/// Who hears about an answer while it is written.
pub(crate) struct Tell<'t> {
    pub text: &'t mut dyn FnMut(&str),
    pub thinking: &'t mut dyn FnMut(&str),
    /// A piece of a tool call came.
    pub call: &'t dyn Fn(),
    /// What the last piece of the answer was, for the clock of the request.
    pub stage: Option<Stage>,
}

impl Tell<'_> {
    pub(crate) fn called(&mut self) {
        self.stage = Some(Stage::Writes);
        (self.call)();
    }
}

/// Reads the events of one answer.
pub(crate) trait Answer {
    /// True when this was the last event.
    fn take(&mut self, event: &Value, tell: &mut Tell) -> Result<bool, HarnessError>;
    /// The parts of the answer so far.
    fn heard(&self) -> &Heard;
    /// The whole answer, once its last event came.
    fn finish(self: Box<Self>, tell: &mut Tell) -> Result<ModelReply, HarnessError>;
}

/// The answer as a person reads it.
#[derive(Default)]
pub(crate) struct Heard {
    pub text: String,
    pub thinking: String,
    pub usage: Option<Usage>,
    /// Something was shown, so the same request may not simply be sent again.
    pub any: bool,
}

impl Heard {
    pub(crate) fn say(&mut self, piece: &str, begins: bool, tell: &mut Tell) {
        if begins && !self.text.is_empty() {
            self.text.push_str(BETWEEN);
            (tell.text)(BETWEEN);
        }
        if !piece.is_empty() {
            self.any = true;
            tell.stage = Some(Stage::Writes);
            self.text.push_str(piece);
            (tell.text)(piece);
        }
    }

    pub(crate) fn think(&mut self, piece: &str, begins: bool, tell: &mut Tell) {
        if piece.is_empty() {
            return;
        }
        if begins && !self.thinking.is_empty() {
            self.thinking.push_str(BETWEEN);
            (tell.thinking)(BETWEEN);
        }
        self.any = true;
        tell.stage = Some(Stage::Thinks);
        self.thinking.push_str(piece);
        (tell.thinking)(piece);
    }

    /// The reply when a person stopped it.
    pub(crate) fn cancelled(&self) -> ModelReply {
        let reasoning = Some(self.thinking.clone()).filter(|text| !text.is_empty());
        ModelReply {
            content: self.text.clone(),
            reasoning,
            tool_calls: Vec::new(),
            finish_reason: FinishReason::Cancelled,
            usage: self.usage.clone(),
            provider_data: None,
        }
    }

    pub(crate) fn reply(self, service: Service, finish_reason: FinishReason, calls: Vec<ToolCall>, places: Vec<Place>) -> ModelReply {
        ModelReply {
            provider_data: pack(service.name(), places),
            tool_calls: calls,
            finish_reason,
            content: self.text,
            reasoning: Some(self.thinking).filter(|text| !text.is_empty()),
            usage: self.usage,
        }
    }

    /// An answer that a check of the service stopped. The person has to read why nothing comes.
    pub(crate) fn declined(mut self, service: Service, why: &str, tell: &mut Tell) -> ModelReply {
        self.say(why, true, tell);
        self.reply(service, FinishReason::ContentFilter, Vec::new(), Vec::new())
    }

    /// The error for one that came inside an answer. Before the first word it is handled like the
    /// same error in place of an answer. Nothing of its text is kept, because that can hold a prompt.
    pub(crate) fn broken_by(&self, service: Service, error: &Value) -> HarnessError {
        let error = Error::of(error);
        let status = status_of(&error);
        if let Some(sentence) = error.account(service, status.unwrap_or_default()) {
            return HarnessError::ModelAccount(sentence.into());
        }
        match status {
            _ if self.any => HarnessError::ModelCut("The provider stopped the reply before it was complete.".into()),
            Some(status) => {
                let too_long = eva_harness::is_context_too_long(&HarnessError::ModelHttp { status: 400, body: error.message.into() });
                let body = if too_long { "context_length_exceeded" } else { "The service reported this inside its answer." };
                HarnessError::ModelHttp { status, body: body.into() }
            }
            None => HarnessError::Model("The provider stopped the reply before it was complete.".into()),
        }
    }
}

/// The HTTP status that both services use for an error of this name.
pub(crate) fn status_of(error: &Error) -> Option<u16> {
    let status = |name: &str| match name {
        "subscription_sharing_usage_unavailable" | "subscription_sharing_user_unavailable" => Some(503),
        "overloaded_error" | "server_is_overloaded" | "slow_down" => Some(529),
        "rate_limit_error" | "rate_limit_exceeded" => Some(429),
        "api_error" | "server_error" => Some(500),
        "timeout_error" => Some(504),
        "authentication_error" | "invalid_api_key" => Some(401),
        "permission_error" => Some(403),
        "not_found_error" | "model_not_found" => Some(404),
        "request_too_large" => Some(413),
        "invalid_request_error" | "context_length_exceeded" | "invalid_prompt" => Some(400),
        _ => None,
    };
    status(error.code).or_else(|| status(error.kind))
}

/// Arguments that go back to a service have to be an object. A call that was cut off, or that a
/// weaker model wrote, can hold anything, and the result behind it says what was wrong.
pub(crate) fn object(arguments: &str) -> &str {
    let is_object = arguments.trim_start().starts_with('{') && serde_json::from_str::<&serde_json::value::RawValue>(arguments).is_ok();
    if is_object { arguments } else { "{}" }
}

/// The arguments of a finished call. Those of a call that was cut off stay as they are, so that
/// the model hears that the call did not arrive.
pub(crate) fn arguments(written: String, cut_off: bool) -> String {
    if written.trim().is_empty() && !cut_off { "{}".into() } else { written }
}

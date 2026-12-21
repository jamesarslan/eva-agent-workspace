//! Public recovery messages come from a fixed vocabulary. Provider bodies can
//! include the prompt, file names, URLs or secrets and must stay out of activity.
use crate::TurnError;
use eva_harness::HarnessError;
use eva_model_vertex::error::{
    is_gcloud_missing_error, is_reauth_error, EMPTY_REPLY_MESSAGE, THINKING_EXHAUSTED_MESSAGE,
};

const LOGIN: &str = "Google Cloud needs you to sign in again. Check the connection in Models.";
const TIMEOUT: &str =
    "The model took too long to respond. Retry when it is available or choose another model.";

impl TurnError {
    /// An owner-facing hint for the last selected model, never a provider's raw error.
    pub fn model_notice(&self) -> Option<&'static str> {
        match self {
            Self::NoUsableLane {
                attempted,
                adc_needs_reauth,
                ..
            } => attempted
                .last()
                .and_then(|a| a.notice)
                .or(adc_needs_reauth.then_some(LOGIN)),
            Self::Harness(e) | Self::FailedAfterOutput { source: e, .. } => notice(e),
            _ => None,
        }
    }
}

pub(crate) fn notice(error: &HarnessError) -> Option<&'static str> {
    if is_reauth_error(error) {
        return Some(LOGIN);
    }
    if is_gcloud_missing_error(error) {
        return Some("Google Cloud CLI is missing. Install it on this computer and check the connection in Models.");
    }
    if eva_harness::is_context_too_long(error) {
        return Some("The request was too large for this model. Start a shorter chat or choose a model with a larger context window.");
    }
    let text=match error {
        HarnessError::ModelHttp{status,body}=>match status {
            400 if body.contains("function_declarations") || body.contains("functionDeclarations") || body.contains("tools[") => "The model rejected a tool definition (HTTP 400). Try another model or check the enabled tools.",
            400=>"The model rejected the request (HTTP 400). Check the model, reasoning level and supported tools.",
            401=>"The model sign-in failed (HTTP 401). Reconnect the account in Models.",
            403=>"The account cannot use this model (HTTP 403). Check project permissions and model access.",
            404=>"The model or endpoint was not found (HTTP 404). Check the model name and region.",
            408|504=>TIMEOUT,
            429=>"The provider limited requests (HTTP 429). Wait before retrying or choose another account.",
            500..=599=>"The model service returned a server error. Try again later or choose another model.",
            _=>"The model rejected this request. Check the model and its connection in Models.",
        },
        HarnessError::Model(msg) if msg == THINKING_EXHAUSTED_MESSAGE=>"The model spent its entire response thinking. Try a lower reasoning level or a shorter request.",
        HarnessError::Model(msg) if msg == EMPTY_REPLY_MESSAGE=>"The model returned no answer. Try again or choose another model.",
        HarnessError::ModelTransient{message} | HarnessError::Model(message) if message.contains("timed out")=>TIMEOUT,
        HarnessError::ModelTransient{..}=>"The connection to the model failed. Check that the server is available before retrying.",
        _=>return None,
    };
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_reflect_error_bodies_or_confuse_invalid_tools_with_size_limits() {
        for (status, body, expected) in [
            (
                400,
                "function_declarations[0].parameters",
                "tool definition",
            ),
            (400, "invalid parameter", "HTTP 400"),
            (400, "maximum context length", "too large"),
            (403, "forbidden", "HTTP 403"),
            (429, "maximum context length", "HTTP 429"),
            (504, "upstream", "too long to respond"),
        ] {
            let hint = notice(&HarnessError::ModelHttp {
                status,
                body: format!("{body} private marker"),
            })
            .unwrap();
            assert!(hint.contains(expected), "{hint}");
            assert!(!hint.contains("private marker"));
        }
    }
}

//! Public recovery messages come from a fixed vocabulary. Provider bodies can
//! include the prompt, file names, URLs or secrets and must stay out of activity.
use std::borrow::Cow;

use crate::{LaneModelError, TurnError};
use eva_harness::HarnessError;
use eva_model_vertex::VertexError;
use eva_model_vertex::error::{
    is_gcloud_missing_error, is_gcloud_slow_error, is_key_message, is_reauth_error, key_problem, EMPTY_REPLY_MESSAGE, THINKING_EXHAUSTED_MESSAGE,
};

/// Shown when Google's own tool has no usable sign-in on this computer.
pub const GOOGLE_SIGN_IN_NOTICE: &str = "Google needs a sign-in. Sign in on this computer: gcloud auth application-default login";
const GCLOUD_MISSING: &str = "Google Cloud CLI is missing. Install it on this computer and check the connection in Models.";
const TIMEOUT: &str =
    "The model server was reached, but it stayed silent for too long. Try again later or choose another model.";
const SIGN_IN: &str = "The model sign-in failed (HTTP 401). Reconnect the account in Models.";
const CREDIT: &str = "The account has too little credit for this request, or billing is off (HTTP 402). Check the credit and billing with the provider, or choose another model.";
const ACCESS: &str = "The account cannot use this model (HTTP 403). Check project permissions and model access.";
const LIMITED: &str = "The provider limited requests (HTTP 429). Wait before retrying or choose another account.";
const SERVER: &str = "The model service returned a server error. Try again later or choose another model.";
const NO_CONNECTION: &str = "The connection to the model failed. Check that the server is available before retrying.";

const BROKE_OFF: &str = "The answer broke off before it was complete. Try again or choose another model.";
const UNREADABLE: &str = "The model server could not read what its model wrote. Try again or choose another model.";

/// The hint for an answer that began and did not come to its end, or did not begin in time.
pub fn unfinished(error: &HarnessError) -> Option<&'static str> {
    match error {
        _ if is_gcloud_slow_error(error) => None,
        // Without a connection a time limit says nothing about the model.
        HarnessError::ModelTransient { message } if message.starts_with("failed to reach") => None,
        HarnessError::ModelTransient { message } | HarnessError::Model(message) | HarnessError::ModelCut(message)
            if message.contains("timed out") => Some(TIMEOUT),
        HarnessError::ModelCut(_) if eva_harness::was_unreadable(error) => Some(UNREADABLE),
        HarnessError::ModelCut(_) => Some(BROKE_OFF),
        HarnessError::ModelTransient { message } if message.contains("broke off before the reply was complete") => Some(BROKE_OFF),
        _ => None,
    }
}

/// Whether a hint is about the account or its server, and not about this one request.
pub fn about_the_account(notice: &str) -> bool {
    [GOOGLE_SIGN_IN_NOTICE, TIMEOUT, SIGN_IN, CREDIT, ACCESS, LIMITED, SERVER, NO_CONNECTION].contains(&notice)
        // A key that may not use one model still works for the others.
        || is_key_message(notice) && notice != eva_router::GOOGLE_MODEL_NOT_GIVEN
}

impl TurnError {
    /// An owner-facing hint, never a provider's raw error. When several models failed it is about
    /// the first one: that is the model the owner wants an answer from.
    pub fn model_notice(&self) -> Option<Cow<'static, str>> {
        match self {
            Self::NoUsableLane { attempted, .. } => attempted.first().and_then(|a| a.notice.clone()),
            Self::Harness(e) | Self::FailedAfterOutput { source: e, .. } => notice(e),
            _ => None,
        }
    }

    /// Lanes that did not answer within their time limit.
    pub fn timed_out_lanes(&self) -> Vec<String> {
        match self {
            Self::NoUsableLane { attempted, .. } => attempted
                .iter()
                .filter(|a| a.notice.as_deref() == Some(TIMEOUT))
                .map(|a| a.lane_id.clone())
                .collect(),
            Self::FailedAfterOutput { lane_id, source, .. } if notice(source).as_deref() == Some(TIMEOUT) => {
                vec![lane_id.clone()]
            }
            _ => Vec::new(),
        }
    }
}

/// Whether a turn that failed can work later without anybody changing something.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Later {
    /// The connection broke, or the server was busy or away.
    Soon,
    /// The account has used up what it may use for now.
    Limit,
    /// Somebody has to change something first, or nobody knows.
    #[default]
    No,
}

impl Later {
    pub(crate) fn of(error: &HarnessError) -> Self {
        match error {
            HarnessError::ModelAccount(_) | HarnessError::ModelHttp { status: 429, .. } => Self::Limit,
            HarnessError::ModelCut(_) => Self::Soon,
            _ if is_reauth_error(error) || is_gcloud_missing_error(error) => Self::No,
            _ if error.is_retryable() || is_gcloud_slow_error(error) => Self::Soon,
            HarnessError::ModelHttp { status: 500..=599, .. } => Self::Soon,
            HarnessError::Model(text) if text.contains("timed out") => Self::Soon,
            _ => Self::No,
        }
    }
}

/// A fault that only a person can repair before sending the next message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersonRepair {
    GoogleSignIn,
    GcloudMissing,
    ApiKey(&'static str),
    SignIn401,
    Credit402,
    Access403,
}

impl PersonRepair {
    /// One plain line that names the computer where Eva runs when known, so it is true both
    /// locally and when read from another computer.
    pub fn line(self, computer: Option<&str>) -> String {
        let place = computer.map(str::trim).filter(|name| !name.is_empty());
        match self {
            Self::GoogleSignIn => match place {
                Some(name) => format!(
                    "The Google sign-in ran out. Run on {name}: gcloud auth application-default login. Then send your message again."
                ),
                None => "The Google sign-in ran out. Run on the computer where Eva runs: gcloud auth application-default login. Then send your message again.".to_string(),
            },
            Self::GcloudMissing => match place {
                Some(name) => format!(
                    "Google Cloud CLI is missing on {name}. Install it there and sign in with: gcloud auth application-default login. Then send your message again."
                ),
                None => "Google Cloud CLI is missing on the computer where Eva runs. Install it there and sign in with: gcloud auth application-default login. Then send your message again.".to_string(),
            },
            Self::ApiKey(problem) => format!("{problem} Then send your message again."),
            Self::SignIn401 => format!("{SIGN_IN} Then send your message again."),
            Self::Credit402 => format!("{CREDIT} Then send your message again."),
            Self::Access403 => format!("{ACCESS} Then send your message again."),
        }
    }
}

fn static_key_notice(text: &str) -> Option<&'static str> {
    const KNOWN: [&str; 4] = [
        eva_router::GOOGLE_KEY_REFUSED,
        eva_router::GOOGLE_KEY_NOT_ALLOWED,
        eva_router::GOOGLE_KEY_MISSING,
        eva_model_vertex::error::KEY_UNUSABLE_MESSAGE,
    ];
    KNOWN.into_iter().find(|known| *known == text)
}

impl TurnError {
    /// Whether the same turn can work later. Of several models, one that comes back is enough.
    pub fn later(&self) -> Later {
        match self {
            Self::NoUsableLane { attempted, .. } => [Later::Soon, Later::Limit]
                .into_iter()
                .find(|later| attempted.iter().any(|lane| lane.later == *later))
                .unwrap_or_default(),
            Self::Harness(error) | Self::FailedAfterOutput { source: error, .. } => Later::of(error),
            _ => Later::No,
        }
    }

    /// When only a person can fix this failure before trying again, which repair is needed.
    pub fn person_must_repair(&self) -> Option<PersonRepair> {
        if self.later() != Later::No {
            return None;
        }
        let notice = self.model_notice()?;
        match notice.as_ref() {
            GOOGLE_SIGN_IN_NOTICE => Some(PersonRepair::GoogleSignIn),
            GCLOUD_MISSING => Some(PersonRepair::GcloudMissing),
            SIGN_IN => Some(PersonRepair::SignIn401),
            CREDIT => Some(PersonRepair::Credit402),
            ACCESS => Some(PersonRepair::Access403),
            other => static_key_notice(other).map(PersonRepair::ApiKey),
        }
    }
}

/// The hint for a lane that could not even be set up.
pub(crate) fn setup_notice(error: &LaneModelError) -> Cow<'static, str> {
    let fixed = match error {
        LaneModelError::Account(text) => return Cow::Owned(text.clone()),
        LaneModelError::Vertex(e) if e.is_reauth_required() => GOOGLE_SIGN_IN_NOTICE,
        LaneModelError::Vertex(VertexError::GcloudMissing) => GCLOUD_MISSING,
        LaneModelError::Vertex(VertexError::Key(problem)) => problem,
        _ => "The settings of this model are not complete. Check the model in Models.",
    };
    Cow::Borrowed(fixed)
}

pub(crate) fn notice(error: &HarnessError) -> Option<Cow<'static, str>> {
    match error {
        // Eva wrote this one itself, with the time at which a used-up plan starts again.
        HarnessError::ModelAccount(text) => Some(Cow::Owned(text.clone())),
        _ => fixed_notice(error).map(Cow::Borrowed),
    }
}

fn fixed_notice(error: &HarnessError) -> Option<&'static str> {
    if is_reauth_error(error) {
        return Some(GOOGLE_SIGN_IN_NOTICE);
    }
    if let Some(problem) = key_problem(error) {
        return Some(problem);
    }
    if is_gcloud_missing_error(error) {
        return Some(GCLOUD_MISSING);
    }
    if is_gcloud_slow_error(error) {
        return Some("Google sign-in on this computer was too slow to answer. Try again. If it happens often, check the Google account in Models.");
    }
    if eva_harness::is_context_too_long(error) {
        return Some("The request was too large for this model. Start a shorter chat or choose a model with a larger context window.");
    }
    if let Some(why) = crate::images::refusal(error).or_else(|| unfinished(error)) {
        return Some(why);
    }
    let text=match error {
        HarnessError::ModelHttp{status,body}=>match status {
            400 if body.contains("function_declarations") || body.contains("functionDeclarations") || body.contains("tools[") => "The model rejected a tool definition (HTTP 400). Try another model or check the enabled tools.",
            400=>"The model rejected the request (HTTP 400). Check the model, reasoning level and supported tools.",
            401=>SIGN_IN,
            402=>CREDIT,
            403=>ACCESS,
            404=>"The model or endpoint was not found (HTTP 404). Check the model name and region.",
            408|504=>TIMEOUT,
            429=>LIMITED,
            500..=599=>SERVER,
            _=>"The model rejected this request. Check the model and its connection in Models.",
        },
        HarnessError::Model(msg) if msg == THINKING_EXHAUSTED_MESSAGE=>"The model spent its entire response thinking. Try a lower reasoning level or a shorter request.",
        HarnessError::ModelTransient{message} if message == EMPTY_REPLY_MESSAGE=>"The model returned no answer. Try again or choose another model.",
        HarnessError::ModelTransient{..}=>NO_CONNECTION,
        _=>return None,
    };
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_turn_speaks_about_the_first_model() {
        let failed = |notice: Option<&'static str>| crate::LaneFailure {
            lane_id: "demo".into(),
            label: "Demo".into(),
            message: "private".into(),
            notice: notice.map(Into::into),
            later: Later::Soon,
        };
        let error = |attempted| TurnError::NoUsableLane { attempted, skipped_cli_lanes: Vec::new(), adc_needs_reauth: true };
        assert_eq!(error(vec![failed(Some(TIMEOUT)), failed(Some(GOOGLE_SIGN_IN_NOTICE))]).model_notice().as_deref(), Some(TIMEOUT));
        // Another model's sign-in is not the reason why the first one failed.
        assert_eq!(error(vec![failed(None), failed(Some(GOOGLE_SIGN_IN_NOTICE))]).model_notice(), None);
        assert!(GOOGLE_SIGN_IN_NOTICE.ends_with(eva_router::GOOGLE_SIGN_IN_STEP));
    }

    #[test]
    fn only_what_passes_by_itself_is_worth_another_try() {
        let http = |status| Later::of(&HarnessError::ModelHttp { status, body: String::new() });
        assert_eq!([408, 500, 503, 529].map(http), [Later::Soon; 4]);
        assert_eq!([400, 401, 402, 403, 404].map(http), [Later::No; 5]);
        assert_eq!(http(429), Later::Limit);
        assert_eq!(Later::of(&HarnessError::ModelAccount("The plan has reached its limit.".into())), Later::Limit);
        assert_eq!(Later::of(&HarnessError::ModelTransient { message: "connection refused".into() }), Later::Soon);
        let lane = |later| crate::LaneFailure { lane_id: "demo".into(), label: "Demo".into(), message: String::new(), notice: None, later };
        let error = |lanes: &[Later]| TurnError::NoUsableLane {
            attempted: lanes.iter().map(|later| lane(*later)).collect(), skipped_cli_lanes: Vec::new(), adc_needs_reauth: false,
        };
        assert_eq!(error(&[Later::No, Later::Limit, Later::Soon]).later(), Later::Soon);
        assert_eq!(error(&[Later::No, Later::Limit]).later(), Later::Limit);
        assert_eq!(error(&[]).later(), Later::No);

        let repair = |err: HarnessError| TurnError::Harness(err).person_must_repair();
        assert_eq!(repair(VertexError::AuthExpired.into()), Some(PersonRepair::GoogleSignIn));
        assert_eq!(repair(VertexError::GcloudMissing.into()), Some(PersonRepair::GcloudMissing));
        assert_eq!(repair(VertexError::Key(eva_router::GOOGLE_KEY_REFUSED).into()), Some(PersonRepair::ApiKey(eva_router::GOOGLE_KEY_REFUSED)));
        assert_eq!(repair(HarnessError::ModelHttp { status: 401, body: String::new() }), Some(PersonRepair::SignIn401));
        assert_eq!(repair(HarnessError::ModelHttp { status: 402, body: String::new() }), Some(PersonRepair::Credit402));
        assert_eq!(repair(HarnessError::ModelHttp { status: 403, body: String::new() }), Some(PersonRepair::Access403));
        assert_eq!(repair(HarnessError::ModelHttp { status: 429, body: String::new() }), None);
        assert_eq!(repair(HarnessError::ModelHttp { status: 503, body: String::new() }), None);
        let line = PersonRepair::GoogleSignIn.line(Some("studio"));
        assert_eq!(
            line,
            "The Google sign-in ran out. Run on studio: gcloud auth application-default login. Then send your message again."
        );
        assert!(!PersonRepair::GoogleSignIn.line(None).contains("on this computer"));
    }

    #[test]
    fn a_slow_google_sign_in_is_not_blamed_on_the_model() {
        let slow = eva_model_vertex::VertexError::from(eva_model_vertex::TokenError::Timeout(std::time::Duration::from_secs(20)));
        assert!(notice(&slow.into()).unwrap().contains("Google sign-in"));
        assert_eq!(notice(&HarnessError::Model("request timed out".into())).as_deref(), Some(TIMEOUT));
        // Whether the server was reached is said as it was.
        let reached = |begun| eva_model_vertex::VertexError::Silent { what: "sent nothing, so the request timed out".into(), begun };
        assert_eq!([false, true].map(|begun| notice(&reached(begun).into())), [Some(TIMEOUT.into()), Some(TIMEOUT.into())]);
        let unreached = eva_model_vertex::VertexError::TransportTransient("the connection timed out".into());
        assert_eq!(notice(&unreached.into()).as_deref(), Some(NO_CONNECTION));
        assert_eq!(notice(&eva_model_vertex::VertexError::EmptyReply.into()).as_deref(), Some("The model returned no answer. Try again or choose another model."));
    }

    #[test]
    fn an_answer_that_broke_off_is_told_in_plain_words() {
        let cut = |text: &str| notice(&HarnessError::ModelCut(text.into())).unwrap_or_default();
        let broken = cut("The connection broke off before the reply was complete: Error while decoding chunks");
        assert_eq!(broken, "The answer broke off before it was complete. Try again or choose another model.");
        assert!(cut("The model server could not read what its model wrote.").starts_with("The model server could not read what its model wrote. "));
    }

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
            (402, "requires more credits, or fewer max_tokens", "credit"),
            (403, "forbidden", "HTTP 403"),
            (429, "maximum context length", "HTTP 429"),
            (504, "upstream", "silent for too long"),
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

    #[test]
    fn about_the_account_recognises_google_key_notices() {
        for sentence in [
            eva_router::GOOGLE_KEY_REFUSED,
            eva_router::GOOGLE_KEY_NOT_ALLOWED,
            eva_router::GOOGLE_KEY_MISSING,
        ] {
            assert!(about_the_account(sentence), "{sentence}");
        }
        assert!(!about_the_account(eva_router::GOOGLE_MODEL_NOT_GIVEN));
        assert!(!about_the_account(
            "The model rejected the request (HTTP 400). Check the model, reasoning level and supported tools."
        ));
    }
}

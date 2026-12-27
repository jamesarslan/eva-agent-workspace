//! What a person reads when no answer came: which models were asked, why each one failed and the
//! one thing to do. The chat page, the activity and the API error show the same sentences, so they
//! hold only names from the settings and fixed words, never a provider's text.
use crate::config::EvaConfig;
use crate::router::{probe_one_for_config, Lane, LaneKind, ModelPurpose};
use eva_router::LOOKS_AGAIN;
use eva_turns::{LaneFailure, GOOGLE_SIGN_IN_NOTICE};
use std::borrow::Cow;
use std::collections::BTreeMap;

const NO_MODEL_ON: &str = "No model is switched on for this chat. Next step: Add a model, or switch one on, in Models.";
const TRY_AGAIN: &str = "Try again, or choose another model.";
pub(super) const BROKE_OFF: &str =
    "The answer broke off before it was complete. Send your message again or choose another model.";

/// The older chat engine asked every model it may use and none answered.
pub(crate) const NO_MODEL_ANSWERED: &str = "It did not answer. Try again, or choose another model.";
/// The older chat engine reached a model, but the answer was empty.
pub(crate) const EMPTY_ANSWER: &str = "The model returned no answer. Try again or choose another model.";

/// Why a chat message has no answer.
pub(super) enum Why {
    /// No model could be asked.
    NoModel,
    /// These models were asked, in this order.
    Models(Vec<LaneFailure>),
    /// The trouble is on this computer. `what` and `step` are fixed words. `detail` can name
    /// private folders, so it goes to the audit log only.
    Local { what: &'static str, step: &'static str, detail: String },
}

impl Why {
    pub(super) fn folder(detail: String) -> Self {
        Self::Local {
            what: "the folder this agent works in could not be opened",
            step: "Check that the folder exists and that Eva may open it, then send your message again.",
            detail,
        }
    }

    /// The same after `first`, a model that could not even be asked.
    pub(super) fn after(self, first: LaneFailure) -> Self {
        match self {
            Self::NoModel => Self::Models(vec![first]),
            Self::Models(rest) => Self::Models(std::iter::once(first).chain(rest).collect()),
            local => local,
        }
    }

    pub(super) fn trouble(detail: String) -> Self {
        Self::Local {
            what: "something went wrong on this computer, not in the model",
            step: "Send your message again. If it fails again, run the health checks in Settings.",
            detail,
        }
    }

    /// For the note under an answer that came from the older chat engine after all.
    pub(super) fn reason(&self) -> String {
        match self {
            Self::NoModel => "no model was ready".into(),
            Self::Models(failed) => {
                let failed: Vec<String> =
                    failed.iter().map(|f| format!("{} ({})", f.label, cause(f.notice.as_deref()))).collect();
                format!("no answer came from {}", failed.join(", "))
            }
            Self::Local { what, .. } => what.to_string(),
        }
    }

    pub(super) fn detail(&self) -> &str {
        match self {
            Self::Local { detail, .. } => detail,
            _ => "",
        }
    }
}

/// A model that was asked and gave no answer, with a plain notice about the reason.
pub(super) fn failed(lane: &Lane, notice: Option<Cow<'static, str>>) -> LaneFailure {
    LaneFailure {
        lane_id: lane.id.clone(),
        label: lane.display_label(&lane.id).to_string(),
        message: String::new(),
        notice,
        later: Default::default(),
    }
}

/// The whole message: what failed, and one next step. Cause and step are about the same model, the
/// first one, because that is the model the owner wants an answer from.
pub(super) fn explain(cfg: &EvaConfig, lanes: &[Lane], purpose: ModelPurpose, why: &Why) -> String {
    match why {
        Why::Local { what, step, .. } => {
            format!("Eva could not finish this answer, because {what}. Next step: {step}")
        }
        Why::Models(failed) if !failed.is_empty() => {
            let causes: Vec<String> =
                failed.iter().map(|f| format!("{}: {}.", f.label, cause(f.notice.as_deref()))).collect();
            format!("No model answered. {} Next step: {}", causes.join(" "), step(cfg, lanes, &failed[0]))
        }
        _ => {
            let not_ready = cfg.lane_not_ready_reasons();
            let lanes = cfg.effective_lanes();
            let waiting = lanes
                .iter()
                .find(|l| l.enabled && l.matches_purpose(purpose) && not_ready.contains_key(&l.id));
            waiting.map_or(NO_MODEL_ON.to_string(), |lane| waits(cfg, lane))
        }
    }
}

fn waits(cfg: &EvaConfig, lane: &Lane) -> String {
    format!(
        "{} is not ready to answer. Next step: {}",
        crate::local::menu::called::lane_name(lane),
        probe_one_for_config(cfg, lane).next_step
    )
}

/// Why the lane that a person chose cannot answer, when its key is missing. `choice` is its ID,
/// also with `/MODEL` or `:LEVEL` behind it. Without a choice it is about the first lane.
pub(crate) fn key_missing(cfg: &EvaConfig, choice: Option<&str>) -> Option<String> {
    let not_ready = cfg.lane_not_ready_reasons();
    let meant = |lane: &&Lane| choice.is_none_or(|choice| {
        let choice = choice.strip_prefix("lane:").unwrap_or(choice);
        choice.strip_prefix(lane.id.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', ':']))
    });
    let lanes = cfg.effective_lanes();
    let mut lane = lanes.iter().filter(|lane| lane.enabled).find(meant).filter(|lane| not_ready.contains_key(&lane.id))?.clone();
    // One key has several Gemini models: name the one that was chosen.
    let other = choice.and_then(|choice| choice.split_once(&format!("{}/", lane.id))).map(|(_, model)| model.split(':').next().unwrap_or(model));
    if let (LaneKind::Vertex { model, .. }, Some(other)) = (&mut lane.kind, other) {
        *model = other.into();
    }
    Some(waits(cfg, &lane))
}

/// [`explain`] for a turn of the older chat engine, carrying observed key or Codex reasons.
pub(crate) fn explain_older_engine(
    cfg: &EvaConfig,
    lanes: &[Lane],
    purpose: ModelPurpose,
    google_needs_sign_in: bool,
    key_problems: &BTreeMap<String, &'static str>,
    lane_problems: &BTreeMap<String, String>,
) -> String {
    let asked = lanes.iter().filter(|l| l.enabled && l.matches_purpose(purpose)).map(|lane| {
        let google = google_needs_sign_in && matches!(lane.kind, LaneKind::Vertex { api_key: None, .. });
        let notice = key_problems
            .get(&lane.id)
            .copied()
            .map(Cow::Borrowed)
            .or_else(|| lane_problems.get(&lane.id).cloned().map(Cow::Owned))
            .or_else(|| google.then_some(Cow::Borrowed(GOOGLE_SIGN_IN_NOTICE)));
        failed(lane, notice)
    });
    explain(cfg, lanes, purpose, &Why::Models(asked.collect()))
}

/// The first sentence of a notice says what went wrong. Advice follows it.
pub(super) fn first_sentence(text: &str) -> &str {
    text.split_once(". ").map_or(text, |(cause, _)| cause).trim_end_matches('.')
}

/// What went wrong, without the advice that follows it in the same notice.
fn cause(notice: Option<&str>) -> String {
    let cause = first_sentence(notice.unwrap_or(NO_MODEL_ANSWERED));
    for (start, plain) in [("The ", "the "), ("It ", "it ")] {
        if let Some(rest) = cause.strip_prefix(start) {
            return format!("{plain}{rest}");
        }
    }
    cause.to_string()
}

/// Eva asks the server of the model again here, so the step fits what is wrong now.
fn step(cfg: &EvaConfig, lanes: &[Lane], failed: &LaneFailure) -> String {
    // A server that sent an empty answer does run. Google's sign-in command can take many seconds,
    // so it runs again only when nothing is known.
    let ask = |lane: &&Lane| match failed.notice.as_deref() {
        None => true,
        Some(EMPTY_ANSWER) => false,
        // Codex runs: its plan is used up, or it needs the person.
        Some(why) if eva_turns::codex::is_of_the_plan(why) => false,
        Some(_) => !matches!(lane.kind, LaneKind::Vertex { .. }),
    };
    let now = lanes
        .iter()
        .find(|l| l.id == failed.lane_id)
        .filter(ask)
        .map(|lane| probe_one_for_config(cfg, lane).next_step)
        .unwrap_or_default();
    if let Some(action) = now.strip_suffix(LOOKS_AGAIN) {
        // True for the model, but Eva does not send a failed message again.
        return format!("{action}Then send your message again.");
    }
    if !now.is_empty() {
        return now;
    }
    failed
        .notice
        .as_deref()
        .and_then(|notice| notice.split_once(". "))
        .map_or(TRY_AGAIN, |(_, advice)| advice)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_config_str;

    const REFUSED: &str =
        "The connection to the model failed. Check that the server is available before retrying.";

    fn config() -> EvaConfig {
        load_config_str(
            r#"
[[lanes]]
id = "gpu"
label = "Local demo"
kind = "openai"
base_url = "http://127.0.0.1:9/v1"
model = "demo"

[[lanes]]
id = "cloud"
label = "Cloud demo"
kind = "vertex"
project_id = "demo-project"
"#,
        )
        .unwrap()
    }

    fn explained(cfg: &EvaConfig, failures: &[(&str, Option<&'static str>)]) -> String {
        let lanes = cfg.effective_lanes();
        let failed = failures
            .iter()
            .map(|(id, notice)| failed(lanes.iter().find(|l| l.id == *id).unwrap(), notice.map(Cow::Borrowed)))
            .collect();
        explain(cfg, &lanes, ModelPurpose::Reasoning, &Why::Models(failed))
    }

    #[test]
    fn a_failed_turn_names_one_next_step_for_the_first_model() {
        let mut cfg = config();
        assert_eq!(
            explained(&cfg, &[("gpu", Some(REFUSED)), ("cloud", Some(GOOGLE_SIGN_IN_NOTICE))]),
            "No model answered. Local demo: the connection to the model failed. Cloud demo: Google needs a sign-in. \
             Next step: Start the model server on this computer. Then send your message again."
        );
        assert_eq!(
            explained(&cfg, &[("cloud", Some(GOOGLE_SIGN_IN_NOTICE)), ("gpu", Some(REFUSED))]),
            "No model answered. Cloud demo: Google needs a sign-in. Local demo: the connection to the model failed. \
             Next step: Sign in on this computer: gcloud auth application-default login"
        );
        let limited = "The provider limited requests (HTTP 429). Wait before retrying or choose another account.";
        assert_eq!(
            explained(&cfg, &[("cloud", Some(limited))]),
            "No model answered. Cloud demo: the provider limited requests (HTTP 429). \
             Next step: Wait before retrying or choose another account."
        );

        // No model was asked because its key is missing, and then because none is on.
        let none = |cfg: &EvaConfig| explain(cfg, &[], ModelPurpose::Reasoning, &Why::NoModel);
        cfg.lanes[0].api_key_env = "DEMO_KEY".into();
        cfg.lanes[1].enabled = false;
        cfg.resolve_lane_keys_with(|_| None, &eva_plugins::MemoryVault::new());
        assert!(none(&cfg).starts_with("Demo is not ready to answer. Next step: Add DEMO_KEY to secrets.env"), "{}", none(&cfg));
        // The same about the lane that was chosen, in every way to write it.
        for choice in [None, Some("gpu"), Some("lane:gpu"), Some("lane:gpu:high"), Some("lane:gpu/demo-model")] {
            assert_eq!(key_missing(&cfg, choice), Some(none(&cfg)), "{choice:?}");
        }
        assert_eq!(key_missing(&cfg, Some("lane:gpu-two")), None);
        let mut google = config();
        google.lanes[1].api_key_env = "DEMO_KEY".into();
        google.resolve_lane_keys_with(|_| None, &eva_plugins::MemoryVault::new());
        let carbon = key_missing(&google, Some("lane:cloud/gemini-4-carbon:high")).unwrap();
        assert!(carbon.starts_with("Gemini 4 Carbon is not ready to answer. Next step: Add DEMO_KEY"), "{carbon}");
        cfg.lanes[0].enabled = false;
        assert_eq!(none(&cfg), NO_MODEL_ON);
        assert_eq!(key_missing(&cfg, None), None);
    }

    #[test]
    fn the_older_engine_never_sends_a_key_model_to_the_google_cloud_sign_in() {
        let mut cfg = config();
        let mut keyed = cfg.lanes[1].clone();
        (keyed.id, keyed.label, keyed.api_key) = ("keyed".into(), "Key demo".into(), "demo-google-key-1".into());
        cfg.lanes = vec![keyed, cfg.lanes[1].clone()];
        let refused = BTreeMap::from([("keyed".to_string(), eva_router::GOOGLE_KEY_REFUSED)]);
        let text = explain_older_engine(&cfg, &cfg.effective_lanes(), ModelPurpose::Reasoning, true, &refused, &BTreeMap::new());
        assert!(text.contains("Key demo: Google refused the API key of this model. Cloud demo: Google needs a sign-in."), "{text}");
        assert!(text.contains("Next step: Check the key in the Google Cloud console") && !text.contains("gcloud"), "{text}");
    }

    #[test]
    fn trouble_on_this_computer_keeps_its_private_detail_out_of_the_message() {
        let why = Why::folder("/home/user/private: permission denied".into());
        let text = explain(&config(), &[], ModelPurpose::Reasoning, &why);
        assert!(text.contains("folder") && !text.contains("private"), "{text}");
        assert_eq!(why.detail(), "/home/user/private: permission denied");
    }
}

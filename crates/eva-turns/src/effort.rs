//! How hard a model on a person's own server thinks, decided in one place for the command line,
//! Chat, Work and routines.
//!
//! An unconfigured model starts at High when available. An explicit level, including
//! the model's own, wins. Unknown servers get no guessed parameter.

use std::fmt;

use eva_endpoints::Thinking;
use eva_router::{clamp_effort, effort_name, gemini_own_level, is_own_server, Lane, LaneKind, EFFORT_LEVELS};
use serde::{Deserialize, Serialize};

use crate::context_store::{ask_server, is_relay, known_thinking, without_secrets, ContextWindowStore};
use crate::plan;
use crate::facts::{at_service, learn_facts, model_facts, thinking_at_service, CHATGPT};
use crate::lane_model::codex_sign_in;
use crate::window::may_ask;

/// A new choice never opts into Extra high or Max on its own. A list can be unsorted.
pub fn preferred_effort(levels: &[impl AsRef<str>]) -> &'static str {
    ["high", "medium", "low"].into_iter().find(|level| levels.iter().any(|e| e.as_ref() == *level)).unwrap_or_default()
}

/// Why a request asks for a level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffortSource {
    /// A person chose it.
    Chosen,
    /// Nobody chose one, and Eva took it from what the server says it takes.
    Server,
    /// The request names no level.
    Model,
}

/// The effort level of a model, and how Eva came to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Effort {
    /// Empty when the model works at its own level.
    pub level: String,
    pub source: EffortSource,
    /// The level a person chose, when the server does not take that one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub instead_of: String,
    /// The level the model uses when a request names none, where that is known. It is only shown and
    /// never asked for.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub usual: String,
}

impl Effort {
    fn new(level: &str, source: EffortSource) -> Self {
        Self { level: level.into(), source, instead_of: String::new(), usual: String::new() }
    }

    /// One sentence for the person when the server does not take the chosen level.
    pub fn notice(&self) -> Option<String> {
        if self.instead_of.is_empty() {
            return None;
        }
        let used = if self.level.is_empty() { "its own default" } else { effort_name(&self.level) };
        Some(format!("{} is not available for this model. Used {used}.", effort_name(&self.instead_of)))
    }
}

impl fmt::Display for Effort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let level = effort_name(&self.level);
        match self.source {
            _ if !self.instead_of.is_empty() => {
                let level = if level.is_empty() { "The model's own" } else { level };
                write!(f, "{level}, because the server does not take {}", effort_name(&self.instead_of))
            }
            EffortSource::Chosen => write!(f, "{level}, as chosen"),
            EffortSource::Server => write!(f, "{level}, picked by Eva from the levels the server takes"),
            EffortSource::Model if self.usual.is_empty() => write!(f, "The model's own"),
            EffortSource::Model => write!(f, "{}, the model's own", effort_name(&self.usual)),
        }
    }
}

/// The levels a person can choose on a server that says `thinking`, weakest first. `None` when the
/// server did not say.
pub fn offered_levels(thinking: &Thinking) -> Option<Vec<&'static str>> {
    match thinking {
        Thinking::Unknown => None,
        Thinking::NoLevels => Some(Vec::new()),
        Thinking::Levels(names) => Some(EFFORT_LEVELS.into_iter().filter(|level| names.iter().any(|n| n == level)).collect()),
    }
}

/// What a request asks a person's own server for. `wanted` is what the owner chose: empty for
/// nothing, `auto` or `default` for the model's own level.
pub fn decide_effort(wanted: &str, thinking: &Thinking) -> Effort {
    let wanted = wanted.trim().to_ascii_lowercase();
    let nearest = |level: &str| clamp_effort(&offered_levels(thinking).unwrap_or_default(), level);
    match (wanted.as_str(), thinking) {
        ("auto" | "default", _) => Effort::new("", EffortSource::Model),
        ("", _) => match preferred_effort(&offered_levels(thinking).unwrap_or_default()) {
            "" => Effort::new("", EffortSource::Model),
            level => Effort::new(level, EffortSource::Server),
        },
        // The owner may know more about this server than it says.
        (chosen, Thinking::Unknown) => Effort::new(chosen, EffortSource::Chosen),
        (chosen, Thinking::Levels(names)) if names.iter().any(|name| name == chosen) => Effort::new(chosen, EffortSource::Chosen),
        (chosen, _) => {
            let level = nearest(if matches!(chosen, "none" | "minimal") { "low" } else { chosen });
            let source = if level.is_empty() { EffortSource::Model } else { EffortSource::Chosen };
            Effort { instead_of: chosen.into(), ..Effort::new(level, source) }
        }
    }
}

/// Whether the model of `lane` runs on a person's own server. Eva's relay to a hosted account that
/// does not say where it leads is not one.
pub fn on_own_server(lane: &Lane) -> bool {
    let address = lane.kind.service_url();
    matches!(lane.kind, LaneKind::OpenAi { .. }) && is_own_server(address) && !is_relay(&without_secrets(address))
}

/// What Codex says about the models of a ChatGPT plan.
pub(crate) fn codex_models(lane: &Lane) -> Vec<eva_model_codex::ModelInfo> {
    let models = codex_sign_in(lane).and_then(|sign_in| eva_model_codex::models(&sign_in).ok()).unwrap_or_default();
    learn_chatgpt_models(&models);
    models
}

/// Remember what Codex said about the models of a ChatGPT plan. The lists of models show it from
/// then on.
pub fn learn_chatgpt_models(models: &[eva_model_codex::ModelInfo]) {
    let facts = |model: &eva_model_codex::ModelInfo| eva_endpoints::ModelFacts {
        context: Some(eva_model_codex::WINDOW_TOKENS.into()),
        tools: Some(true),
        images: Some(model.images),
        efforts: Some(model.efforts.clone()),
        default_effort: model.default_effort.clone(),
        ..Default::default()
    };
    // The empty name stands for the model a person gets without choosing one.
    let usual = models.iter().filter(|model| model.is_default).map(|model| (String::new(), facts(model)));
    learn_facts(CHATGPT, models.iter().map(|model| (model.id.clone(), facts(model))).chain(usual).collect());
}

fn hosted_thinking(lane: &Lane, model: &str) -> Option<Thinking> {
    if matches!(lane.kind, LaneKind::Codex { .. }) {
        return Some(thinking_at_service(CHATGPT, model).unwrap_or_default());
    }
    if let LaneKind::ChatGpt { account, .. } = &lane.kind {
        return Some(thinking_at_service(&plan::place(account), model).unwrap_or_default());
    }
    if at_service(lane) {
        return thinking_at_service(lane.kind.service_url(), model);
    }
    None
}

/// What is known about the levels of `lane`, or `None` for a service about which Eva has no
/// evidence. `store` asked a person's own server before, together with the window.
pub(crate) fn thinking_of(lane: &Lane, model: &str, store: &ContextWindowStore) -> Option<Thinking> {
    if at_service(lane) || !on_own_server(lane) {
        return hosted_thinking(lane, model);
    }
    Some(may_ask(lane).map(|address| store.thinking(address, model)).unwrap_or_default())
}

/// The level for the model of `lane` on a person's own server, and the lowest one that server lists
/// for requests that need little thinking. A server on this computer is asked first. `None` for a
/// hosted service.
pub fn effort_on_own_server(lane: &Lane) -> Option<(Effort, Option<String>)> {
    let LaneKind::OpenAi { model, .. } = &lane.kind else { return None };
    if !on_own_server(lane) {
        return None;
    }
    let thinking = may_ask(lane).map(|address| {
        ask_server(address, model);
        known_thinking(address, model)
    });
    let thinking = thinking.unwrap_or_default();
    Some((decide_effort(&lane.limits.thinking_level, &thinking), least_level(&thinking)))
}

/// A service's published levels and an own server's reported levels use the same rule.
pub(crate) fn decide_for(lane: &Lane, thinking: &Thinking) -> Effort {
    decide_effort(&lane.limits.thinking_level, thinking)
}

/// The level that the model of `lane` uses when a request names none. Empty when nobody said.
pub fn own_level(lane: &Lane, model: &str) -> String {
    match &lane.kind {
        LaneKind::Vertex { .. } => gemini_own_level(model).into(),
        LaneKind::Codex { .. } => model_facts(CHATGPT, model).map(|facts| facts.default_effort).unwrap_or_default(),
        LaneKind::ChatGpt { account, .. } => model_facts(&plan::place(account), model).map(|facts| facts.default_effort).unwrap_or_default(),
        _ if at_service(lane) => model_facts(lane.kind.service_url(), model).map(|facts| facts.default_effort).unwrap_or_default(),
        _ => String::new(),
    }
}

/// What to show for a hosted model whose levels are set in `eva-router`: what the request carries.
pub(crate) fn as_sent(lane: &Lane) -> Effort {
    let (sent, wanted) = (lane.effort(), lane.limits.thinking_level.trim().to_ascii_lowercase());
    if sent.is_empty() {
        let instead_of = if matches!(wanted.as_str(), "" | "auto" | "default") { String::new() } else { wanted };
        return Effort { instead_of, ..Effort::new("", EffortSource::Model) };
    }
    let instead_of = if sent == wanted { String::new() } else { wanted };
    Effort { instead_of, ..Effort::new(&sent, EffortSource::Chosen) }
}

/// The effective effort for a hosted model on `lane`: what the request carries, plus the model's
/// own default level when nothing was chosen.
pub fn hosted_effort(lane: &Lane, model: &str) -> Effort {
    let mut effort = hosted_thinking(lane, model)
        .map(|thinking| decide_for(lane, &thinking))
        .unwrap_or_else(|| as_sent(lane));
    if effort.source == EffortSource::Model {
        effort.usual = own_level(lane, model);
    }
    effort
}

/// The lowest level the server lists, for requests that need little thinking.
pub(crate) fn least_level(thinking: &Thinking) -> Option<String> {
    let Thinking::Levels(names) = thinking else { return None };
    names.first().cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn takes(names: &[&str]) -> Thinking {
        Thinking::Levels(names.iter().map(|name| name.to_string()).collect())
    }

    #[test]
    fn nothing_chosen_means_high_or_the_nearest_weaker_level_the_server_takes() {
        for (names, level) in [
            (&["low", "medium", "high", "xhigh"][..], "high"),
            (&["none", "low", "high"], "high"),
            (&["medium", "xhigh", "low"], "medium"),
            (&["low", "max"], "low"),
            (&["high", "max"], "high"),
        ] {
            assert_eq!(decide_effort("", &takes(names)), Effort::new(level, EffortSource::Server), "{names:?}");
        }
        for thinking in [Thinking::Unknown, Thinking::NoLevels, takes(&["none"]), takes(&["xhigh", "max"])] {
            assert_eq!(decide_effort("", &thinking), Effort::new("", EffortSource::Model), "{thinking:?}");
        }
    }

    #[test]
    fn a_choice_wins_and_another_level_is_named() {
        let server = takes(&["low", "medium", "high", "xhigh"]);
        assert_eq!(decide_effort(" High ", &server).to_string(), "High, as chosen");
        for own in ["auto", "default"] {
            assert_eq!(decide_effort(own, &server), Effort::new("", EffortSource::Model));
        }
        let max = decide_effort("max", &server);
        assert_eq!((max.level.as_str(), max.source), ("xhigh", EffortSource::Chosen));
        assert_eq!(max.notice().unwrap(), "Max is not available for this model. Used Extra high.");
        assert_eq!(max.to_string(), "Extra high, because the server does not take Max");
        assert_eq!(decide_effort("minimal", &server).level, "low");
        assert_eq!(decide_effort("none", &takes(&["none", "low"])).level, "none");

        let switch = decide_effort("high", &Thinking::NoLevels);
        assert_eq!((switch.level.as_str(), switch.source), ("", EffortSource::Model));
        assert_eq!(switch.notice().unwrap(), "High is not available for this model. Used its own default.");
        assert_eq!(switch.to_string(), "The model's own, because the server does not take High");
        // A server that does not say gets what its owner wrote.
        assert_eq!(decide_effort("max", &Thinking::Unknown), Effort::new("max", EffortSource::Chosen));
    }

    #[test]
    fn a_hosted_model_shows_what_the_request_carries() {
        let vertex = |model: &str, wanted: &str| {
            let lane = Lane {
                id: "google".into(),
                label: "Google".into(),
                enabled: true,
                kind: LaneKind::Vertex {
                    project_id: "demo".into(),
                    location: "global".into(),
                    model: model.into(),
                    fast_model: String::new(),
                    api_key: None,
                    credentials_file: None,
                },
                limits: eva_router::LaneLimits { thinking_level: wanted.into(), ..Default::default() },
                purposes: Vec::new(),
                read_only: false,
            };
            let mut effort = as_sent(&lane);
            effort.usual = own_level(&lane, model);
            effort
        };
        let own = vertex("gemini-4-neon", "");
        assert_eq!((own.level.as_str(), own.to_string().as_str()), ("", "High, the model's own"));
        assert_eq!(vertex("gemini-4-argon", "").to_string(), "The model's own");
        assert_eq!(vertex("gemini-4-neon", "xhigh").to_string(), "Extra high, as chosen");
        assert_eq!(vertex("gemini-4-neon", "max").to_string(), "Extra high, because the server does not take Max");
    }

    #[test]
    fn only_levels_the_server_takes_are_offered() {
        assert_eq!(offered_levels(&takes(&["none", "low", "medium", "turbo"])), Some(vec!["low", "medium"]));
        assert_eq!(offered_levels(&Thinking::NoLevels), Some(Vec::new()));
        assert_eq!(offered_levels(&Thinking::Unknown), None);
    }

    #[test]
    fn hosted_effort_clamps_and_reports_the_effective_level() {
        let vertex = |model: &str, wanted: &str| {
            let lane = Lane {
                id: "google".into(),
                label: "Google".into(),
                enabled: true,
                kind: LaneKind::Vertex { project_id: "demo".into(), location: "global".into(), model: model.into(), fast_model: String::new(), api_key: None, credentials_file: None },
                limits: eva_router::LaneLimits { thinking_level: wanted.into(), ..Default::default() },
                purposes: Vec::new(),
                read_only: false,
            };
            hosted_effort(&lane, model)
        };
        let clamped = vertex("gemini-4-neon", "max");
        assert_eq!((clamped.level.as_str(), clamped.instead_of.as_str()), ("xhigh", "max"));
        let none = vertex("gemini-2.5-flash", "high");
        assert_eq!((none.level.as_str(), none.instead_of.as_str()), ("", "high"));
        assert_eq!(vertex("gemini-4-neon", "").usual, "high");
    }
}

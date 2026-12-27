//! What a model server says about the effort levels of its model, without a generation.
//!
//! Only what a server writes in its documentation is read:
//! - llama.cpp: `chat_template_caps` of `GET /props` (tools/server/README.md),
//! - Ollama: `thinking.values` of `POST /api/show` (docs.ollama.com/capabilities/thinking),
//! - LM Studio: `capabilities.reasoning.allowed_options` of `GET /api/v1/models`.
//!
//! vLLM has no such page. There the prompt itself is read, see `probe::rendered_levels`. Other
//! servers say nothing, so nothing is known about them.

use serde_json::Value;

/// The levels of a server that takes them and does not list them. Every model with levels that
/// the vendors describe knows these three.
const USUAL: [&str; 3] = ["low", "medium", "high"];

/// Which effort levels a server takes for a model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Thinking {
    /// The server does not say.
    #[default]
    Unknown,
    /// No level can be asked for. The model may still think.
    NoLevels,
    /// The names it takes, weakest first. The first one can be `none`.
    Levels(Vec<String>),
}

impl Thinking {
    pub(crate) fn named<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let names: Vec<String> = names.into_iter().map(str::to_string).collect();
        if names.is_empty() { Self::NoLevels } else { Self::Levels(names) }
    }

    /// From the `/props` of llama.cpp. A build without `supports_reasoning_effort` may leave out
    /// the field of a request without a word, so there only a template without levels is certain.
    pub(crate) fn from_props(props: &Value) -> Self {
        let caps = &props["chat_template_caps"];
        if let Some(listed) = caps["reasoning_effort_levels"].as_array() {
            return Self::named(listed.iter().filter_map(Value::as_str));
        }
        match (caps["supports_reasoning_effort"].as_bool(), props["chat_template"].as_str()) {
            (Some(true), _) => Self::named(USUAL),
            (Some(false), _) => Self::NoLevels,
            (None, Some(template)) if !template.contains("reasoning_effort") => Self::NoLevels,
            (None, _) => Self::Unknown,
        }
    }

    /// From the `/api/show` of Ollama. Booleans in the list are for switching thinking on and off.
    pub(crate) fn from_ollama(show: &Value) -> Self {
        match show["thinking"]["values"].as_array() {
            Some(values) => Self::named(values.iter().filter_map(Value::as_str)),
            None => Self::Unknown,
        }
    }

    /// From one model of LM Studio's `/api/v1/models`.
    pub(crate) fn from_lmstudio(model: &Value) -> Self {
        match model["capabilities"]["reasoning"]["allowed_options"].as_array() {
            Some(options) => {
                let levels = options.iter().filter_map(Value::as_str).filter(|name| !matches!(*name, "on" | "off"));
                Self::named(levels)
            }
            None => Self::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn levels(names: &[&str]) -> Thinking {
        Thinking::Levels(names.iter().map(|name| name.to_string()).collect())
    }

    #[test]
    fn llama_cpp_says_it_in_a_list_a_word_or_only_its_template() {
        let caps = |caps: Value| Thinking::from_props(&json!({"chat_template": "{{ reasoning_effort }}", "chat_template_caps": caps}));
        let listed = json!({"supports_reasoning_effort": true, "reasoning_effort_levels": ["low", "medium", "xhigh"], "reasoning_effort_rejected": ["max"]});
        assert_eq!(caps(listed), levels(&["low", "medium", "xhigh"]));
        assert_eq!(caps(json!({"supports_reasoning_effort": true})), levels(&["low", "medium", "high"]));
        // Every level gives the same prompt.
        assert_eq!(caps(json!({"supports_reasoning_effort": true, "reasoning_effort_levels": []})), Thinking::NoLevels);
        assert_eq!(caps(json!({"supports_reasoning_effort": false})), Thinking::NoLevels);
        // An older build may ignore the field, so Eva must not say that a level is used.
        assert_eq!(caps(json!({"supports_tools": true})), Thinking::Unknown);

        let template = |text: &str| Thinking::from_props(&json!({"chat_template": text}));
        assert_eq!(template("{% if enable_thinking %}<think>{% endif %}"), Thinking::NoLevels);
        assert_eq!(template("{{ reasoning_effort }}"), Thinking::Unknown);
        assert_eq!(Thinking::from_props(&json!({})), Thinking::Unknown);
    }

    #[test]
    fn a_switch_is_not_a_level() {
        let ollama = |values: Value| Thinking::from_ollama(&json!({"thinking": {"values": values, "default": true}}));
        assert_eq!(ollama(json!(["low", "medium", "high"])), levels(&["low", "medium", "high"]));
        assert_eq!(ollama(json!([true, false])), Thinking::NoLevels);
        assert_eq!(ollama(json!([false])), Thinking::NoLevels);
        assert_eq!(Thinking::from_ollama(&json!({"capabilities": ["thinking"]})), Thinking::Unknown);

        let lmstudio = |options: Value| Thinking::from_lmstudio(&json!({"capabilities": {"reasoning": {"allowed_options": options}}}));
        assert_eq!(lmstudio(json!(["off", "low", "medium", "high"])), levels(&["low", "medium", "high"]));
        assert_eq!(lmstudio(json!(["off", "on"])), Thinking::NoLevels);
        assert_eq!(Thinking::from_lmstudio(&json!({"capabilities": {"vision": false}})), Thinking::Unknown);
    }
}

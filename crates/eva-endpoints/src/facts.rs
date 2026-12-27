//! What a hosted service says about its models in its own list: how much each one holds, how long
//! an answer can be, what it takes and what it costs. Nothing is guessed here. A field that the
//! service leaves out stays empty.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http::{HttpResponse, Transport, UreqTransport};
use crate::probe::parse_json;

const TIMEOUT: Duration = Duration::from_secs(6);
const GOOGLE: &str = "https://generativelanguage.googleapis.com/v1beta/openai";
const ANTHROPIC: &str = "https://api.anthropic.com/v1";
const OPENAI: &str = "https://api.openai.com/v1";
const OPENROUTER: &str = "https://openrouter.ai/api/v1";

/// What a service says about one of its models.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelFacts {
    /// Tokens for the prompt and the answer together.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<u64>,
    /// The longest answer in tokens.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
    /// Whether a request may hold a video.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<bool>,
    /// Whether a request may hold a PDF as it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pdfs: Option<bool>,
    /// Whether the model decides by itself how long it thinks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub adaptive: Option<bool>,
    /// The effort levels as the service names them. An empty list means that it takes none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
    /// The level the model uses when a request names none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub default_effort: String,
    /// US dollars for a million tokens of the prompt, and of the answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_price: Option<f64>,
    /// US dollars for a million prompt tokens read from or written to cache.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_price: Option<f64>,
}

/// The models in a list from a service, by the name a request uses. Every shape of a list that
/// Eva knows is read, whoever sent it.
pub fn read_facts(list: &Value) -> Vec<(String, ModelFacts)> {
    let rows = ["data", "models"].into_iter().find_map(|name| list[name].as_array()).or(list.as_array());
    let id = |row: &Value| {
        let id = row["id"].as_str().or(row["name"].as_str())?;
        // Google writes the kind of thing in front of its name.
        Some(id.strip_prefix("models/").unwrap_or(id).to_string()).filter(|id| !id.is_empty())
    };
    rows.into_iter().flatten().filter_map(|row| Some((id(row)?, of_row(row)))).collect()
}

fn of_row(row: &Value) -> ModelFacts {
    let number = |names: &[&str]| names.iter().find_map(|name| row[*name].as_u64()).filter(|n| *n > 0);
    let can = &row["capabilities"];
    let (efforts, default_effort) = levels(row);
    ModelFacts {
        context: number(&[
            "context_length", "context_window", "max_context_length", "max_model_len", "max_input_tokens", "inputTokenLimit",
        ]),
        answer: number(&["max_output_tokens", "max_completion_tokens", "outputTokenLimit", "max_tokens"])
            .or(row["top_provider"]["max_completion_tokens"].as_u64().filter(|n| *n > 0)),
        tools: can["function_calling"].as_bool().or_else(|| names(&row["supported_parameters"], "tools")),
        images: can["vision"]
            .as_bool()
            .or(can["image_input"]["supported"].as_bool())
            .or_else(|| names(&row["architecture"]["input_modalities"], "image")),
        video: names(&row["architecture"]["input_modalities"], "video"),
        pdfs: can["pdf_input"]["supported"].as_bool(),
        adaptive: can["thinking"]["types"]["adaptive"]["supported"].as_bool(),
        efforts,
        default_effort,
        input_price: per_million(&row["pricing"]["prompt"]),
        output_price: per_million(&row["pricing"]["completion"]),
        cache_read_price: per_million(&row["pricing"]["input_cache_read"]),
        cache_write_price: per_million(&row["pricing"]["input_cache_write"]),
    }
}

/// Whether `list` has `word`, or `None` when there is no list.
fn names(list: &Value, word: &str) -> Option<bool> {
    list.as_array().map(|list| list.iter().any(|entry| entry == word))
}

fn levels(row: &Value) -> (Option<Vec<String>>, String) {
    let reasoning = &row["reasoning"];
    if let Some(levels) = reasoning["supported_efforts"].as_array() {
        let levels = levels.iter().filter_map(Value::as_str).map(str::to_string).collect();
        return (Some(levels), reasoning["default_effort"].as_str().unwrap_or_default().into());
    }
    // OpenRouter names the parameters of every model, so one that is missing is an answer too.
    if reasoning.is_null() && names(&row["supported_parameters"], "reasoning") == Some(false) {
        return (Some(Vec::new()), String::new());
    }
    let effort = &row["capabilities"]["effort"];
    let levels = match (effort["supported"].as_bool(), effort.as_object()) {
        (Some(false), _) => Some(Vec::new()),
        (Some(true), Some(levels)) => {
            Some(levels.iter().filter(|(_, level)| level["supported"] == true).map(|(name, _)| name.clone()).collect())
        }
        _ => None,
    };
    (levels, String::new())
}

fn per_million(price: &Value) -> Option<f64> {
    let price = price.as_str()?.parse::<f64>().ok()? * 1_000_000.;
    (price.is_finite() && price >= 0.).then_some(price)
}

/// Ask the service at `address` for its list. The key goes only to that address, the one that
/// every request to the service already goes to. `None` when it gave no list.
pub fn ask_facts(address: &str, key: &str) -> Option<Vec<(String, ModelFacts)>> {
    ask_facts_with(&UreqTransport, address, key)
}

/// Whether Anthropic or OpenAI is at `address`. What they are is known, so nobody has to find it out.
pub(crate) fn has_own_interface(address: &str) -> bool {
    matches!(address.trim().trim_end_matches('/'), ANTHROPIC | OPENAI)
}

/// Whether `listed` is `model` with a date behind it. Anthropic takes `claude-demo-4-5` and lists
/// `claude-demo-4-5-20251001`.
pub fn is_dated(listed: &str, model: &str) -> bool {
    let date = listed.strip_prefix(model).and_then(|rest| rest.strip_prefix('-'));
    !model.is_empty() && date.is_some_and(|date| date.len() == 8 && date.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether the service shows its list to anybody.
pub fn lists_without_key(address: &str) -> bool {
    address.trim().trim_end_matches('/') == OPENROUTER
}

/// The address of the list of the service at `address`, and the headers that it wants for that.
pub fn list_request(address: &str, key: &str) -> (String, BTreeMap<String, String>) {
    let address = address.trim().trim_end_matches('/');
    let mut headers = BTreeMap::from([("Accept".to_string(), "application/json".to_string())]);
    let mut send = |name: &str, value: String| headers.insert(name.to_string(), value);
    let url = match address {
        // Google's list in the style of OpenAI has only names. Its own list says how much they hold.
        GOOGLE => {
            send("x-goog-api-key", key.to_string());
            format!("{}/models?pageSize=1000", GOOGLE.trim_end_matches("/openai"))
        }
        ANTHROPIC => {
            send("x-api-key", key.to_string());
            send("anthropic-version", "2023-06-01".to_string());
            format!("{ANTHROPIC}/models?limit=1000")
        }
        _ => {
            if !key.is_empty() && !lists_without_key(address) {
                send("Authorization", format!("Bearer {key}"));
            }
            format!("{address}/models")
        }
    };
    (url, headers)
}

pub fn ask_facts_with(transport: &dyn Transport, address: &str, key: &str) -> Option<Vec<(String, ModelFacts)>> {
    let (url, headers) = list_request(address, key);
    let HttpResponse { status: 200, body, .. } = transport.request("GET", &url, &headers, None, TIMEOUT) else { return None };
    Some(read_facts(&parse_json(&body)?)).filter(|facts| !facts.is_empty())
}

/// Whether the model that a llama.cpp server has loaded sees pictures. Other servers do not say.
pub fn ask_pictures(address: &str, key: &str) -> Option<bool> {
    ask_pictures_with(&UreqTransport, address, key)
}

pub fn ask_pictures_with(transport: &dyn Transport, address: &str, key: &str) -> Option<bool> {
    let address = address.trim().trim_end_matches('/');
    let root = address.strip_suffix("/v1").unwrap_or(address);
    let mut headers = BTreeMap::from([("Accept".to_string(), "application/json".to_string())]);
    if !key.is_empty() {
        headers.insert("Authorization".into(), format!("Bearer {key}"));
    }
    let answer = transport.request("GET", &format!("{root}/props"), &headers, None, Duration::from_secs(2));
    let HttpResponse { status: 200, body, .. } = answer else { return None };
    parse_json(&body)?["modalities"]["vision"].as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    fn one(row: Value) -> ModelFacts {
        read_facts(&json!({ "data": [row] })).remove(0).1
    }

    #[test]
    fn openrouter_says_what_a_model_holds_takes_and_costs() {
        let facts = one(json!({
            "id": "demo/coder", "context_length": 262_144, "supported_parameters": ["tools", "reasoning"],
            "architecture": {"input_modalities": ["text", "image", "video"]},
            "pricing": {"prompt": "0.0000005", "completion": "0.000002"},
            "top_provider": {"context_length": 262_144, "max_completion_tokens": 65_536},
            "reasoning": {"supported_efforts": ["high", "low", "none"], "default_effort": "high"}
        }));
        assert_eq!((facts.context, facts.answer, facts.tools, facts.images), (Some(262_144), Some(65_536), Some(true), Some(true)));
        assert_eq!(facts.video, Some(true));
        assert_eq!((facts.efforts, facts.default_effort.as_str()), (Some(vec!["high".into(), "low".into(), "none".into()]), "high"));
        assert_eq!((facts.input_price, facts.output_price), (Some(0.5), Some(2.0)));
    }

    #[test]
    fn a_missing_word_about_levels_is_not_taken_for_an_answer() {
        let plain = one(json!({"id": "demo/plain", "supported_parameters": ["max_tokens"], "reasoning": null}));
        assert_eq!((plain.efforts, plain.tools), (Some(vec![]), Some(false)));
        // It thinks, but its list does not say in which steps.
        let quiet = one(json!({"id": "demo/quiet", "supported_parameters": ["reasoning"], "reasoning": {"mandatory": true}}));
        assert_eq!(quiet.efforts, None);
        assert_eq!(one(json!({"id": "demo"})), ModelFacts::default());
    }

    #[test]
    fn other_services_are_read_in_their_own_words() {
        let google = read_facts(&json!({"models": [{"name": "models/demo", "inputTokenLimit": 1_048_576, "outputTokenLimit": 65_536}]}));
        assert_eq!(google[0].0, "demo");
        assert_eq!((google[0].1.context, google[0].1.answer), (Some(1_048_576), Some(65_536)));

        let anthropic = one(json!({"id": "demo", "max_input_tokens": 200_000, "max_tokens": 64_000, "capabilities": {
            "image_input": {"supported": true}, "pdf_input": {"supported": true},
            "thinking": {"supported": true, "types": {"adaptive": {"supported": false}, "enabled": {"supported": true}}}, "effort": {"supported": true, "low": {"supported": true}, "max": {"supported": false}}}}));
        assert_eq!((anthropic.context, anthropic.answer, anthropic.images), (Some(200_000), Some(64_000), Some(true)));
        assert_eq!(anthropic.efforts, Some(vec!["low".into()]));
        assert_eq!((anthropic.pdfs, anthropic.adaptive), (Some(true), Some(false)));

        let mistral = one(json!({"id": "demo", "max_context_length": 131_072, "capabilities": {"function_calling": true, "vision": false}}));
        assert_eq!((mistral.context, mistral.tools, mistral.images), (Some(131_072), Some(true), Some(false)));
        assert_eq!(one(json!({"id": "demo", "context_window": 131_072, "max_completion_tokens": 32_768})).answer, Some(32_768));
    }

    #[derive(Default)]
    struct Seen(Mutex<Vec<(String, BTreeMap<String, String>)>>);
    impl Transport for Seen {
        fn request(&self, _: &str, url: &str, headers: &BTreeMap<String, String>, _: Option<&[u8]>, _: Duration) -> HttpResponse {
            self.0.lock().unwrap().push((url.into(), headers.clone()));
            HttpResponse { status: 200, headers: BTreeMap::new(), body: br#"{"data":[{"id":"demo","context_length":65536}]}"#.to_vec() }
        }
        fn is_listening(&self, _: u16, _: Duration) -> bool {
            false
        }
    }

    #[test]
    fn a_llama_server_says_whether_its_model_sees() {
        struct Props(&'static str);
        impl Transport for Props {
            fn request(&self, _: &str, url: &str, _: &BTreeMap<String, String>, _: Option<&[u8]>, _: Duration) -> HttpResponse {
                assert_eq!(url, "http://127.0.0.1:8080/props");
                HttpResponse { status: 200, headers: BTreeMap::new(), body: self.0.as_bytes().to_vec() }
            }
            fn is_listening(&self, _: u16, _: Duration) -> bool {
                false
            }
        }
        let ask = |props| ask_pictures_with(&Props(props), "http://127.0.0.1:8080/v1/", "");
        assert_eq!(ask(r#"{"modalities":{"vision":false,"audio":false}}"#), Some(false));
        assert_eq!(ask(r#"{"modalities":{"vision":true}}"#), Some(true));
        assert_eq!(ask("{}"), None);
        assert_eq!(ask("not a list"), None);
    }

    #[test]
    fn a_date_behind_a_name_does_not_make_another_model() {
        assert!(is_dated("claude-demo-4-5-20251001", "claude-demo-4-5"));
        for listed in ["claude-demo-4-5", "claude-demo-4-5-fast", "claude-demo-4-5-20251001-x", "claude-demo-4-52025100"] {
            assert!(!is_dated(listed, "claude-demo-4-5"), "{listed}");
        }
        assert!(!is_dated("-20251001", ""));
    }

    #[test]
    fn a_key_goes_in_the_way_each_service_wants_it_and_not_where_none_is_needed() {
        let seen = Seen::default();
        for address in [OPENROUTER, GOOGLE, ANTHROPIC, "https://example.com/v1/"] {
            assert_eq!(ask_facts_with(&seen, address, "demo-key").unwrap()[0].1.context, Some(65_536));
        }
        let seen = seen.0.into_inner().unwrap();
        let sent = |n: usize| {
            let key = seen[n].1.iter().find(|(_, value)| value.contains("demo-key")).map(|(name, _)| name.as_str());
            (seen[n].0.as_str(), key)
        };
        assert_eq!(sent(0), ("https://openrouter.ai/api/v1/models", None));
        assert_eq!(sent(1), ("https://generativelanguage.googleapis.com/v1beta/models?pageSize=1000", Some("x-goog-api-key")));
        assert_eq!(sent(2), ("https://api.anthropic.com/v1/models?limit=1000", Some("x-api-key")));
        assert_eq!(sent(3), ("https://example.com/v1/models", Some("Authorization")));
    }
}

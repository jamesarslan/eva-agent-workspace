//! What a relay of Eva has to know about both interfaces. The relay holds the key, stands between
//! the client in this library and the service, and lets nothing else through than the client sends.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{json, Value};

use crate::answer::status_of;
use crate::trouble::Error;
use crate::{Service, Trouble};

/// A request that may go to the service.
pub struct Passed {
    pub body: Vec<u8>,
    /// See [`Service::headers`].
    pub binds: bool,
}

/// `raw` when it is a request for `model` as the client writes it: a stream, functions as the only
/// tools, and no field that would use another model, a tool of the service or its storage.
pub fn pass(service: Service, model: &str, raw: &[u8]) -> Option<Passed> {
    let fields: BTreeMap<String, &RawValue> = serde_json::from_slice(raw).ok()?;
    let known: &[&str] = match service {
        Service::Anthropic => &["max_tokens", "messages", "model", "output_config", "stream", "system", "thinking", "tool_choice", "tools"],
        Service::OpenAi => &["input", "max_output_tokens", "model", "reasoning", "store", "stream", "tool_choice", "tools"],
        // Only Eva Native uses a plan, and no relay passes its token on.
        Service::ChatGptPlan => return None,
    };
    let field = |name: &str| fields.get(name).and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok());
    let is = |name: &str, value: Value| field(name) == Some(value);
    let fits = fields.keys().all(|name| known.contains(&name.as_str()))
        && is("model", json!(model))
        && is("stream", json!(true))
        && (service == Service::Anthropic || is("store", json!(false)))
        && fields.get("tools").is_none_or(|tools| only_functions(service, tools));
    // Written anew, so that a name that stands there twice cannot mean two things.
    let binds = service == Service::Anthropic && field("thinking").is_some_and(|thinking| !thinking["block_binding"].is_null());
    fits.then(|| serde_json::to_vec(&fields).ok()).flatten().map(|body| Passed { body, binds })
}

fn only_functions(service: Service, tools: &RawValue) -> bool {
    #[derive(Deserialize)]
    struct Tool {
        r#type: Option<String>,
    }
    let kind = match service {
        Service::Anthropic => None,
        Service::OpenAi | Service::ChatGptPlan => Some("function"),
    };
    serde_json::from_str::<Vec<Tool>>(tools.get()).is_ok_and(|tools| tools.iter().all(|tool| tool.r#type.as_deref() == kind))
}

/// What one event of an answer means to a relay.
#[derive(Debug, PartialEq)]
pub enum Event {
    GoesOn,
    /// The answer is complete.
    Last,
    /// The answer ends with an error.
    Broken {
        /// What the service would have answered in place of an answer.
        status: Option<u16>,
        /// What to say, when the account is the reason.
        account: Option<&'static str>,
        /// The same event without the words of the service, which can hold a prompt.
        told: String,
    },
}

/// `None` when `data` is no event at all.
pub fn event(service: Service, data: &str) -> Option<Event> {
    #[derive(Deserialize)]
    struct Kind<'a> {
        r#type: &'a str,
    }
    // Every other event is one of many small pieces, so it is not read as a whole.
    Some(match serde_json::from_str::<Kind>(data).ok()?.r#type {
        "message_stop" | "response.completed" | "response.incomplete" => Event::Last,
        "error" | "response.failed" => {
            let event: Value = serde_json::from_str(data).ok()?;
            let error = Error::of(if event["response"].is_object() { &event["response"] } else { &event });
            let status = status_of(&error);
            let plain = |name: &str| {
                let known = name.len() <= 64 && name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
                if known { name.to_string() } else { String::new() }
            };
            let told = json!({ "type": "error", "error": { "type": plain(error.kind), "code": plain(error.code) } });
            Event::Broken { status, account: error.account(service, status.unwrap_or_default()), told: told.to_string() }
        }
        _ => Event::GoesOn,
    })
}

/// What to say to the client about a refusal, and whether the same or a changed request can help.
/// `None` when the status says it all.
pub fn refusal(service: Service, status: u16, body: &str) -> Option<(&'static str, bool)> {
    let trouble = Trouble::of(service, status, body)?;
    Some((trouble.sentence(), !matches!(trouble, Trouble::Account(_))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_request_as_the_client_writes_it_passes() {
        let claude = json!({ "model": "demo", "max_tokens": 5, "stream": true, "messages": [], "tools": [{ "name": "look" }],
            "thinking": { "type": "adaptive", "block_binding": {} } });
        let gpt = json!({ "model": "demo", "stream": true, "store": false, "input": [], "tools": [{ "type": "function", "name": "look" }] });
        let passes = |service, body: &Value| pass(service, "demo", body.to_string().as_bytes());
        for (service, body) in [(Service::Anthropic, &claude), (Service::OpenAi, &gpt)] {
            let passed = passes(service, body).unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&passed.body).unwrap(), *body);
            assert_eq!(passed.binds, service == Service::Anthropic);
            for (name, value) in [
                ("model", json!("other")), ("stream", json!(false)), ("mcp_servers", json!([])), ("container", json!("x")),
                ("fallbacks", json!("default")), ("previous_response_id", json!("x")), ("service_tier", json!("priority")),
                ("tools", json!([{ "type": "web_search_20260318", "name": "web_search" }])), ("tools", json!([{ "type": "web_search" }])),
            ] {
                let mut other = body.clone();
                other[name] = value;
                assert!(passes(service, &other).is_none(), "{service:?} {name}");
            }
        }
        let mut stored = gpt;
        stored["store"] = json!(true);
        assert!(passes(Service::OpenAi, &stored).is_none());
        assert!(pass(Service::OpenAi, "demo", b"[]").is_none());
        let twice = br#"{"model":"other","model":"demo","stream":true,"messages":[]}"#;
        assert!(!String::from_utf8(pass(Service::Anthropic, "demo", twice).unwrap().body).unwrap().contains("other"));
    }

    #[test]
    fn an_error_in_an_answer_goes_on_without_its_words() {
        let claude = r#"{"type":"error","error":{"type":"overloaded_error","message":"private"}}"#;
        let told = r#"{"error":{"code":"","type":"overloaded_error"},"type":"error"}"#.to_string();
        assert_eq!(event(Service::Anthropic, claude), Some(Event::Broken { status: Some(529), account: None, told }));
        let gpt = r#"{"type":"response.failed","response":{"error":{"code":"credit_balance_exhausted","message":"private"}}}"#;
        let Some(Event::Broken { account: Some(account), told, .. }) = event(Service::OpenAi, gpt) else { panic!() };
        assert!(account.contains("no credit left") && told.contains("credit_balance_exhausted") && !told.contains("private"));
        let odd = event(Service::OpenAi, r#"{"type":"error","code":"private words","message":"private"}"#);
        assert!(matches!(odd, Some(Event::Broken { status: None, account: None, told }) if !told.contains("private")));
        assert_eq!(event(Service::Anthropic, r#"{"type":"message_stop"}"#), Some(Event::Last));
        assert_eq!(event(Service::OpenAi, r#"{"type":"response.output_text.delta","delta":"error"}"#), Some(Event::GoesOn));
        assert_eq!(event(Service::OpenAi, "[DONE]"), None);
    }
}

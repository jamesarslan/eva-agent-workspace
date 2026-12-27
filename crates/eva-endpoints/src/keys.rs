//! Whether a key is good. The service that gave it is asked once, and its models come back with the
//! answer. A key goes to the address of that service and nowhere else.

use crate::facts::{list_request, lists_without_key, read_facts, ModelFacts};
use crate::http::{HttpResponse, Transport, UreqTransport};
use crate::probe::parse_json;
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);
const HUGGING_FACE: &str = "https://router.huggingface.co/v1";

/// Why a key was not taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyTrouble {
    /// The service does not know it.
    Refused,
    /// The service knows it, and it may not be used for this.
    Closed,
    /// The service did not answer.
    Away,
    /// The service answered with something else.
    Odd(u16),
}

impl fmt::Display for KeyTrouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused => f.write_str("does not take this key"),
            Self::Closed => f.write_str("knows this key and does not allow it here. Look at the rights and the plan of the key"),
            Self::Away => f.write_str("does not answer. Check your connection and try again"),
            Self::Odd(402) => f.write_str("wants a payment first. Look at the credit of the account"),
            Self::Odd(429) => f.write_str("gets too many requests with this key. Wait a little and try again"),
            Self::Odd(status) => write!(f, "could not check the key (HTTP {status}). Try again later"),
        }
    }
}

/// Ask the service at `address` whether it takes `key`, and for its models.
pub fn check_key(address: &str, key: &str) -> Result<Vec<(String, ModelFacts)>, KeyTrouble> {
    check_key_with(&UreqTransport, address, key)
}

pub fn check_key_with(transport: &dyn Transport, address: &str, key: &str) -> Result<Vec<(String, ModelFacts)>, KeyTrouble> {
    let address = address.trim().trim_end_matches('/');
    // Where everybody may read the list, the list says nothing about the key.
    let proof = match address {
        HUGGING_FACE => Some("https://huggingface.co/api/whoami-v2".to_string()),
        _ if lists_without_key(address) => Some(format!("{address}/key")),
        _ => None,
    };
    let proven = proof.is_some();
    if let Some(url) = proof {
        let headers = BTreeMap::from([("Accept".into(), "application/json".into()), ("Authorization".into(), format!("Bearer {key}"))]);
        asked(transport, &url, &headers)?;
    }
    let (url, headers) = list_request(address, key);
    let list = asked(transport, &url, &headers)?;
    let models = read_facts(&list);
    if !key.is_empty() && !proven && shows_all(transport, &url) {
        // Some services check a key only after the name of the model, so it has to be a real one.
        if let Some((model, _)) = models.iter().find(|(model, _)| can_chat(model)) {
            question_without_words(transport, address, key, model)?;
        }
    }
    Ok(models)
}

/// Whether anybody may read this list. Then it says nothing about the key.
fn shows_all(transport: &dyn Transport, url: &str) -> bool {
    let headers = BTreeMap::from([("Accept".into(), "application/json".into())]);
    transport.request("GET", url, &headers, None, TIMEOUT).status == 200
}

/// Whether `address` reaches OpenCode over HTTPS and no other host.
fn is_opencode(address: &str) -> bool {
    crate::address::parse_url(address.trim())
        .is_some_and(|url| url.scheme == "https" && url.host.eq_ignore_ascii_case("opencode.ai"))
}

/// A question without any words. No model answers it, so it costs nothing, and a service that does
/// not know the key says that first.
fn question_without_words(transport: &dyn Transport, address: &str, key: &str, model: &str) -> Result<(), KeyTrouble> {
    let mut headers = BTreeMap::from([
        ("Accept".into(), "application/json".into()),
        ("Content-Type".into(), "application/json".into()),
        ("Authorization".into(), format!("Bearer {key}")),
    ]);
    if is_opencode(address) {
        headers.insert("x-opencode-session".into(), "eva-key-check".into());
    }
    let body = serde_json::json!({"model": model, "messages": [], "max_tokens": 1}).to_string();
    match transport.request("POST", &format!("{address}/chat/completions"), &headers, Some(body.as_bytes()), TIMEOUT).status {
        0 => Err(KeyTrouble::Away),
        401 => Err(KeyTrouble::Refused),
        403 => Err(KeyTrouble::Closed),
        _ => Ok(()),
    }
}

fn asked(transport: &dyn Transport, url: &str, headers: &BTreeMap<String, String>) -> Result<Value, KeyTrouble> {
    let HttpResponse { status, body, .. } = transport.request("GET", url, headers, None, TIMEOUT);
    match status {
        200 => parse_json(&body).ok_or(KeyTrouble::Odd(200)),
        0 => Err(KeyTrouble::Away),
        401 => Err(KeyTrouble::Refused),
        403 => Err(KeyTrouble::Closed),
        // Google says this about a key that it does not know.
        // xAI uses the second one.
        400 if ["API_KEY_INVALID", "Incorrect API key"].iter().any(|says| String::from_utf8_lossy(&body).contains(says)) => Err(KeyTrouble::Refused),
        other => Err(KeyTrouble::Odd(other)),
    }
}

/// Whether an answer needs words that a person reads: a list also names what makes pictures, sound
/// and numbers.
pub fn can_chat(model: &str) -> bool {
    const OTHERS: [&str; 25] = [
        "embed", "whisper", "tts", "dall-e", "image", "moderation", "transcri", "realtime", "audio", "rerank", "veo-", "imagen", "lyria",
        "sora", "-ocr", "speech", "guard", "robotics", "native-audio", "aqa", "davinci", "babbage", "decision", "bge-", "diffusion",
    ];
    let model = model.to_lowercase();
    !OTHERS.iter().any(|other| model.contains(other))
}

/// A route modifier, independent of the model's thinking level.
pub const NITRO_SUFFIX: &str = ":nitro";

/// Only derive a paid route for a well-formed chat ID. Callers must also check the
/// server, the account and its actual catalog. Never derive a variant of another variant.
pub fn can_offer_nitro(base: &str) -> bool {
    let Some((vendor, name)) = base.split_once('/') else { return false };
    base.len() + NITRO_SUFFIX.len() <= 192
        && vendor.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && !name.is_empty()
        && !base.contains("//")
        && !base.ends_with('/')
        && !base.to_ascii_lowercase().starts_with("sk-")
        && base.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        && !base.eq_ignore_ascii_case("openrouter/free")
        && can_chat(base)
}

/// A valid base name by itself does not establish that the account can use it.
pub fn nitro_base(model: &str) -> Option<&str> {
    model.trim().strip_suffix(NITRO_SUFFIX).filter(|base| can_offer_nitro(base))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Answers by address, and what was asked.
    struct Service(Vec<(&'static str, u16, &'static str)>, Mutex<Vec<(String, BTreeMap<String, String>)>>);

    impl Transport for Service {
        fn request(&self, _: &str, url: &str, headers: &BTreeMap<String, String>, _: Option<&[u8]>, _: Duration) -> HttpResponse {
            self.1.lock().unwrap().push((url.into(), headers.clone()));
            let (_, status, body) = self.0.iter().find(|(end, ..)| url.contains(end)).unwrap_or(&("", 0, ""));
            HttpResponse { status: *status, headers: BTreeMap::new(), body: body.as_bytes().to_vec() }
        }
        fn is_listening(&self, _: u16, _: Duration) -> bool {
            false
        }
    }

    const LIST: &str = r#"{"data":[{"id":"demo-large","context_length":65536}]}"#;

    #[test]
    fn a_good_key_brings_the_models_of_the_service() {
        let service = Service(vec![("/models", 200, LIST), ("/chat/completions", 400, "{}")], Mutex::default());
        assert_eq!(check_key_with(&service, "https://api.example.com/v1/", "demo-key").unwrap()[0].0, "demo-large");
        let asked = service.1.into_inner().unwrap();
        // The second time without the key: the list is open here, so a question without words follows.
        assert_eq!(asked.len(), 3);
        assert!(!asked[1].1.contains_key("Authorization") && asked[2].0.ends_with("/v1/chat/completions"));
        assert_eq!((asked[0].0.as_str(), asked[0].1["Authorization"].as_str()), ("https://api.example.com/v1/models", "Bearer demo-key"));
    }

    #[test]
    fn a_public_list_is_no_proof_of_a_key() {
        let service = Service(vec![("/key", 401, "{}"), ("/models", 200, LIST)], Mutex::default());
        assert_eq!(check_key_with(&service, "https://openrouter.ai/api/v1", "demo-key"), Err(KeyTrouble::Refused));
        let service = Service(vec![("/whoami-v2", 401, "{}"), ("/models", 200, LIST)], Mutex::default());
        assert_eq!(check_key_with(&service, HUGGING_FACE, "demo-key"), Err(KeyTrouble::Refused));
        let service = Service(vec![("/key", 200, "{}"), ("/models", 200, LIST)], Mutex::default());
        assert_eq!(check_key_with(&service, "https://openrouter.ai/api/v1", "demo-key").unwrap().len(), 1);
    }

    /// Lists its models for everybody, and knows one key.
    struct Open;

    impl Transport for Open {
        fn request(&self, method: &str, url: &str, headers: &BTreeMap<String, String>, body: Option<&[u8]>, _: Duration) -> HttpResponse {
            let good = headers.get("Authorization").is_some_and(|key| key == "Bearer demo-key");
            let (status, said) = match method {
                "GET" => (200, LIST),
                _ => {
                    let asked: Value = serde_json::from_slice(body.unwrap()).unwrap();
                    assert!(url.ends_with("/chat/completions") && asked["model"] == "demo-large" && asked["messages"].as_array().unwrap().is_empty());
                    if good { (400, "{}") } else { (401, "{}") }
                }
            };
            HttpResponse { status, headers: BTreeMap::new(), body: said.as_bytes().to_vec() }
        }
        fn is_listening(&self, _: u16, _: Duration) -> bool {
            false
        }
    }

    #[test]
    fn a_list_that_is_open_to_everybody_does_not_make_a_wrong_key_good() {
        assert_eq!(check_key_with(&Open, "https://api.example.com/v1", "wrong-key"), Err(KeyTrouble::Refused));
        assert_eq!(check_key_with(&Open, "https://api.example.com/v1", "demo-key").unwrap().len(), 1);
        // Without a key there is nothing to prove.
        assert_eq!(check_key_with(&Open, "https://api.example.com/v1", "").unwrap().len(), 1);
    }

    #[test]
    fn every_other_answer_says_what_is_wrong_and_never_repeats_the_service() {
        for (status, body, expected) in [
            (401, "secret words", KeyTrouble::Refused),
            (403, "secret words", KeyTrouble::Closed),
            (400, r#"{"error":{"details":[{"reason":"API_KEY_INVALID"}]}}"#, KeyTrouble::Refused),
            (429, "secret words", KeyTrouble::Odd(429)),
            (200, "no list", KeyTrouble::Odd(200)),
            (0, "", KeyTrouble::Away),
        ] {
            let got = check_key_with(&Service(vec![("/models", status, body)], Mutex::default()), "https://api.example.com/v1", "demo-key").unwrap_err();
            assert_eq!(got, expected);
            assert!(!got.to_string().contains("secret") && !got.to_string().contains("demo-key"));
        }
    }

    #[test]
    fn a_list_shows_what_can_answer() {
        assert!(can_chat("gpt-demo") && can_chat("claude-demo-5") && can_chat("models/gemini-demo"));
        assert!(!can_chat("text-embedding-demo") && !can_chat("whisper-large") && !can_chat("gpt-image-demo"));
    }

    #[test]
    fn opencode_key_proof_sends_session_header_only_to_opencode_over_https() {
        for address in [
            "https://opencode.ai/inference/v1",
            "https://opencode.ai/inference/go/v1",
            "https://OPENCODE.AI/inference/v1",
        ] {
            let service = Service(vec![("/models", 200, LIST), ("/chat/completions", 400, "{}")], Mutex::default());
            assert_eq!(check_key_with(&service, address, "demo-key").unwrap().len(), 1, "{address}");
            let asked = service.1.into_inner().unwrap();
            assert_eq!(asked.len(), 3, "{address}");
            assert!(!asked[0].1.contains_key("x-opencode-session"), "{address}");
            assert!(!asked[1].1.contains_key("x-opencode-session"), "{address}");
            assert_eq!(asked[2].1.get("x-opencode-session").map(String::as_str), Some("eva-key-check"), "{address}");
        }
        for address in [
            "http://opencode.ai/inference/v1",
            "https://sub.opencode.ai/inference/v1",
            "https://opencode.ai.example.com/v1",
            "https://notopencode.ai/v1",
            "https://example.com/opencode.ai/v1",
            "https://api.example.com/v1",
        ] {
            let service = Service(vec![("/models", 200, LIST), ("/chat/completions", 400, "{}")], Mutex::default());
            assert_eq!(check_key_with(&service, address, "demo-key").unwrap().len(), 1, "{address}");
            let asked = service.1.into_inner().unwrap();
            assert_eq!(asked.len(), 3, "{address}");
            assert!(!asked[2].1.contains_key("x-opencode-session"), "{address}");
        }
    }
}

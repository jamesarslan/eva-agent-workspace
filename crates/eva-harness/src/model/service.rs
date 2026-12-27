//! What each service wants in a request beyond the fields that every OpenAI-compatible server
//! knows. Taken from the services' public documentation.

use std::net::IpAddr;

use serde_json::{json, Value};

/// Header that OpenCode requires on every chat request, holding one stable id per conversation.
pub const OPENCODE_SESSION_HEADER: &str = "x-opencode-session";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Service {
    OpenAi,
    OpenRouter,
    OpenCode,
    Xai,
    DeepSeek,
    Moonshot,
    MiniMax,
    Mistral,
    Groq,
    Together,
    Gemini,
    Anthropic,
    Ollama,
    /// llama.cpp, vLLM, LM Studio and any other server of the person's own.
    Own,
}

impl Service {
    pub(super) fn of(url: &str) -> Self {
        let (host, port) = host_and_port(url);
        match host.as_str() {
            "api.openai.com" => Service::OpenAi,
            "openrouter.ai" => Service::OpenRouter,
            "opencode.ai" if is_https(url) => Service::OpenCode,
            "api.x.ai" => Service::Xai,
            "api.deepseek.com" => Service::DeepSeek,
            "api.moonshot.ai" | "api.moonshot.cn" => Service::Moonshot,
            "api.minimax.io" | "api-us.minimax.io" | "api.minimaxi.com" => Service::MiniMax,
            "api.mistral.ai" => Service::Mistral,
            "api.groq.com" => Service::Groq,
            "api.together.xyz" | "api.together.ai" => Service::Together,
            "generativelanguage.googleapis.com" => Service::Gemini,
            "api.anthropic.com" => Service::Anthropic,
            _ if port == "11434" => Service::Ollama,
            _ => Service::Own,
        }
    }

    /// Whether to ask for token counts in the stream. Mistral sends them anyway and does not
    /// document the field.
    pub(super) fn asks_for_usage(self) -> bool {
        self != Service::Mistral
    }

    /// OpenAI's reasoning models refuse the older name. Not every other server knows the newer one.
    pub(super) fn answer_limit_field(self) -> &'static str {
        if self == Service::OpenAi { "max_completion_tokens" } else { "max_tokens" }
    }

    /// Whether every reply must come back with its thinking. DeepSeek refuses a request in a tool
    /// loop without it. Moonshot and MiniMax ask for the whole reply, also of earlier turns.
    pub(super) fn needs_thinking(self) -> bool {
        matches!(self, Service::DeepSeek | Service::Moonshot | Service::MiniMax)
    }

    /// Whether `thinking` can be switched off, for a history in which some thinking is missing.
    pub(super) fn can_stop_thinking(self) -> bool {
        matches!(self, Service::DeepSeek | Service::Moonshot)
    }

    /// Whether it sends nothing at all while a model thinks. The others show the thinking, or send
    /// a sign of life.
    pub(super) fn thinks_unseen(self) -> bool {
        matches!(self, Service::OpenAi | Service::Xai | Service::Gemini | Service::Anthropic)
    }

    /// Asks for less thinking, or none, in the one way this service documents. It takes the place
    /// of `effort`: two fields that disagree would leave the outcome to the server. `least` is the
    /// lowest level a person's own server lists.
    pub(super) fn think_less(self, body: &mut Value, effort: Option<&str>, least: Option<&str>) {
        // A level that is lower already stays.
        let low = effort.filter(|effort| matches!(*effort, "none" | "minimal")).unwrap_or("low");
        match self {
            Service::DeepSeek | Service::Moonshot => body["thinking"] = json!({ "type": "disabled" }),
            Service::OpenRouter => body["reasoning"] = json!({ "effort": low }),
            Service::Ollama => body["reasoning_effort"] = json!("none"),
            Service::Own => {
                body["chat_template_kwargs"] = json!({ "enable_thinking": false });
                // Older servers take low, medium and high only.
                if let Some(level) = least.or(effort.map(|_| low)) {
                    body["reasoning_effort"] = json!(level);
                }
            }
            Service::Together => body["chat_template_kwargs"] = json!({ "enable_thinking": false }),
            Service::OpenAi
            | Service::OpenCode
            | Service::Xai
            | Service::MiniMax
            | Service::Mistral
            | Service::Groq
            | Service::Gemini
            | Service::Anthropic => {
                if effort.is_some() {
                    body["reasoning_effort"] = json!(low);
                }
            }
        }
    }
}

/// Whether `url` reaches OpenCode over HTTPS and no other host.
pub fn is_opencode(url: &str) -> bool {
    Service::of(url) == Service::OpenCode
}

/// Whether `url` is OpenRouter's canonical API endpoint (`https://openrouter.ai/api/v1` or its
/// `/chat/completions` URL).
pub(super) fn is_canonical_openrouter(url: &str) -> bool {
    let url = url.trim();
    let url = url.strip_suffix('/').unwrap_or(url);
    let api = url.strip_suffix("/chat/completions").unwrap_or(url);
    !api.ends_with('/') && eva_endpoints::is_canonical_openrouter(api)
}

fn is_https(url: &str) -> bool {
    url.trim().split_once("://").is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("https"))
}

/// Whether `url` is a server on this computer or in the person's own network: a private address,
/// or a name that only such a network knows.
pub fn is_nearby(url: &str) -> bool {
    let host = host_and_port(url).0;
    if let Ok(address) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        return match address {
            IpAddr::V4(v4) => {
                let [a, b, ..] = v4.octets();
                // 100.64.0.0/10 is what private networks such as Tailscale give out.
                v4.is_loopback() || v4.is_private() || v4.is_link_local() || (a == 100 && b & 0xc0 == 64)
            }
            IpAddr::V6(v6) => {
                let first = v6.segments()[0];
                v6.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
            }
        };
    }
    !host.is_empty() && (!host.contains('.') || [".local", ".lan", ".home.arpa", ".ts.net"].iter().any(|end| host.ends_with(end)))
}

pub(super) fn host_and_port(url: &str) -> (String, String) {
    let rest = url.trim().split_once("://").map_or("", |(_, rest)| rest);
    let place = rest.split(['/', '?', '#']).next().unwrap_or("");
    let place = place.rsplit('@').next().unwrap_or("");
    let end_of_host = place.find(']').map_or(0, |at| at + 1);
    let (host, port) = match place[end_of_host..].find(':') {
        Some(at) => (&place[..end_of_host + at], &place[end_of_host + at + 1..]),
        None => (place, ""),
    };
    (host.to_ascii_lowercase(), port.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nearby_server_has_a_private_address_or_a_name_of_the_own_network() {
        for url in [
            "http://127.0.0.1:8080/v1", "http://localhost:1234", "http://[::1]:8080", "http://10.0.0.5:8080/v1",
            "http://192.168.1.20:8000/v1", "http://172.16.0.9", "http://100.64.0.7:8080", "http://[fd00::1]:8080/v1",
            "http://gpu-box:8080/v1", "http://gpu-box.local:8080/v1",
        ] {
            assert!(is_nearby(url), "{url}");
        }
        for url in ["https://example.com/v1", "http://192.0.2.10:8080/v1", "https://api.openai.com/v1", "http://100.128.0.1", "http://[2001:db8::1]:8080", "http://localhost.example.com", ""] {
            assert!(!is_nearby(url), "{url}");
        }
    }

    #[test]
    fn a_service_is_known_by_its_host_and_never_by_its_path() {
        for (url, service) in [
            ("https://api.openai.com/v1/chat/completions", Service::OpenAi),
            ("https://opencode.ai/inference/v1", Service::OpenCode),
            ("https://opencode.ai/inference/go/v1", Service::OpenCode),
            ("https://OPENCODE.AI/inference/v1", Service::OpenCode),
            ("https://opencode.ai:443/inference/v1", Service::OpenCode),
            ("http://opencode.ai/inference/v1", Service::Own),
            ("http://opencode.ai/inference/go/v1", Service::Own),
            ("https://sub.opencode.ai/inference/v1", Service::Own),
            ("https://opencode.ai.example.com/v1", Service::Own),
            ("https://notopencode.ai/v1", Service::Own),
            ("https://example.com/opencode.ai/v1", Service::Own),
            ("https://opencode.ai@example.com/v1", Service::Own),
            ("opencode.ai/inference/v1", Service::Own),
            ("https://API.Mistral.ai/v1", Service::Mistral),
            ("https://api.groq.com/openai/v1", Service::Groq),
            ("https://api.moonshot.ai/v1", Service::Moonshot),
            ("https://api.minimax.io/v1", Service::MiniMax),
            ("http://127.0.0.1:11434/v1", Service::Ollama),
            ("http://127.0.0.1:8080/v1", Service::Own),
            ("https://example.com/api.openai.com/v1", Service::Own),
            ("https://api.openai.com.example.com/v1", Service::Own),
            ("https://api.openai.com@example.com/v1", Service::Own),
            ("", Service::Own),
        ] {
            assert_eq!(Service::of(url), service, "{url}");
            assert_eq!(is_opencode(url), service == Service::OpenCode, "{url}");
        }
    }

    #[test]
    fn less_thinking_is_asked_for_in_one_way_and_replaces_the_effort() {
        let asked = |service: Service, effort| {
            let mut body = json!({});
            service.think_less(&mut body, effort, None);
            body
        };
        let template = json!({ "enable_thinking": false });
        assert_eq!(asked(Service::Own, None), json!({ "chat_template_kwargs": template }));
        assert_eq!(asked(Service::Own, Some("high")), json!({ "chat_template_kwargs": template, "reasoning_effort": "low" }));
        assert_eq!(asked(Service::Together, Some("high")), json!({ "chat_template_kwargs": template }));
        assert_eq!(asked(Service::Ollama, Some("high")), json!({ "reasoning_effort": "none" }));
        for service in [Service::DeepSeek, Service::Moonshot] {
            assert_eq!(asked(service, Some("high")), json!({ "thinking": { "type": "disabled" } }), "{service:?}");
        }
        assert_eq!(asked(Service::OpenRouter, Some("high")), json!({ "reasoning": { "effort": "low" } }));
        for effort in ["none", "minimal"] {
            assert_eq!(asked(Service::OpenAi, Some(effort)), json!({ "reasoning_effort": effort }), "never more than before");
            assert_eq!(asked(Service::OpenRouter, Some(effort)), json!({ "reasoning": { "effort": effort } }));
        }
        for service in [
            Service::OpenAi,
            Service::OpenCode,
            Service::Xai,
            Service::MiniMax,
            Service::Mistral,
            Service::Groq,
            Service::Gemini,
            Service::Anthropic,
        ] {
            assert_eq!(asked(service, None), json!({}), "{service:?}");
            assert_eq!(asked(service, Some("high")), json!({ "reasoning_effort": "low" }), "{service:?}");
        }
    }

    #[test]
    fn canonical_openrouter_matches_only_the_official_https_endpoint() {
        for url in [
            "https://openrouter.ai/api/v1",
            "https://openrouter.ai/api/v1/",
            "https://OPENROUTER.AI/api/v1",
            "https://openrouter.ai/api/v1/chat/completions",
        ] {
            assert!(is_canonical_openrouter(url), "{url}");
        }
        for url in [
            "",
            "http://openrouter.ai/api/v1",
            "https://sub.openrouter.ai/api/v1",
            "https://openrouter.ai.example.com/api/v1",
            "https://example.com/openrouter.ai/api/v1",
            "https://openrouter.ai@example.com/api/v1",
            "https://user@openrouter.ai/api/v1",
            "https://openrouter.ai:8443/api/v1",
            "https://openrouter.ai/api/v2",
            "https://openrouter.ai/v1",
            "https://openrouter.ai/api/v1?x=1",
            "http://127.0.0.1:8080/v1",
        ] {
            assert!(!is_canonical_openrouter(url), "{url}");
        }
    }
}

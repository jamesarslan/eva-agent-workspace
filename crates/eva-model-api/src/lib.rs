//! Claude and GPT models for the harness, with a key: Anthropic's Messages API and OpenAI's
//! Responses API. The same Responses API answers for a ChatGPT plan, with the token of Eva's own
//! sign-in in place of the key and with a few limits of its own.
//!
//! Both services also answer in the older style of chat completions, but leave out what an agent
//! needs most there: a model of OpenAI gets no tools while it thinks, a model of Anthropic gets no
//! effort level, and neither sees its own thinking again in the next step.
#![forbid(unsafe_code)]

mod answer;
mod anthropic;
mod client;
mod history;
mod kept;
mod openai;
pub mod relay;
mod tools;
mod trouble;
mod wire;

pub use client::{ApiClient, ApiConfig, Memory, Tokens};
pub use trouble::Trouble;

/// A service with an interface of its own that Eva speaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Anthropic,
    OpenAi,
    /// OpenAI, paid by a person's ChatGPT plan. No address leads here: only a lane that names the
    /// account does, and no relay passes it on.
    ChatGptPlan,
}

impl Service {
    /// The service at `address`, as it stands in a saved model.
    pub fn at(address: &str) -> Option<Self> {
        match address.trim().trim_end_matches('/') {
            "https://api.anthropic.com/v1" => Some(Service::Anthropic),
            "https://api.openai.com/v1" => Some(Service::OpenAi),
            _ => None,
        }
    }

    /// The name under which thinking is kept, and under which nothing else may be kept.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Service::Anthropic => "anthropic",
            Service::OpenAi => "openai",
            Service::ChatGptPlan => "chatgpt-plan",
        }
    }

    /// Where a request goes, behind the address of the service.
    pub fn path(self) -> &'static str {
        match self {
            Service::Anthropic => "/messages",
            Service::OpenAi | Service::ChatGptPlan => "/responses",
        }
    }

    /// The headers of a request that the service itself gets. `binds` says whether the body tells
    /// what to do with thinking that does not fit. Anthropic takes that only with a header.
    pub fn headers(self, key: &str, binds: bool) -> Vec<(&'static str, String)> {
        match self {
            Service::Anthropic => {
                let mut headers = vec![("x-api-key", key.to_string()), ("anthropic-version", anthropic::VERSION.into())];
                if binds {
                    headers.push(("anthropic-beta", anthropic::BINDING.into()));
                }
                headers
            }
            Service::OpenAi | Service::ChatGptPlan => vec![("Authorization", format!("Bearer {key}"))],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_services_themselves_are_spoken_to_in_their_own_way() {
        assert_eq!(Service::at("https://api.anthropic.com/v1/"), Some(Service::Anthropic));
        assert_eq!(Service::at(" https://api.openai.com/v1"), Some(Service::OpenAi));
        for other in ["", "https://openrouter.ai/api/v1", "http://api.openai.com/v1", "https://api.openai.com.example.com/v1", "http://127.0.0.1:8080/v1"] {
            assert_eq!(Service::at(other), None, "{other}");
        }
    }
}

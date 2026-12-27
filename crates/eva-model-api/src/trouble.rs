//! Why a service refused a request, as far as somebody can do something about it: the client, which
//! leaves a part of the request out, or the person, who has to look at the account.
//!
//! The sentences are Eva's own. A relay of Eva passes on only the sentence, because the words of a
//! service can hold a prompt, and the client on the other side knows it again.

use serde_json::Value;

use crate::Service;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The account cannot pay for this or has reached a limit that somebody set. Asking again does
    /// not help.
    Account(&'static str),
    /// The model does not take this effort level.
    Effort,
    /// The model or the account gets no summary of the thinking.
    Summary,
    /// The thinking of earlier replies did not fit the conversation.
    EarlierThinking,
    /// The model does not think in the way it was asked to.
    Thinking,
    /// The model cannot write as much as the request allowed.
    Length,
    Pictures,
    Pdfs,
    /// The request has too many bytes. That is about its files: text fills the window of a model
    /// long before.
    Large,
    /// The service refused the request for another reason.
    Refused,
}

const CLAUDE_CREDIT: &str = "Your Anthropic account has no credit left, or its payment failed. Look at Billing in the Claude Console (platform.claude.com), or choose another model.";
const CLAUDE_CAP: &str = "Your Anthropic account has reached its spend limit for this month. Raise the limit in the Claude Console (platform.claude.com), wait for the next month, or choose another model.";
const GPT_CREDIT: &str = "Your OpenAI account has no credit left. Add credit under Billing on platform.openai.com, or choose another model. A ChatGPT plan does not pay for an API key.";
const GPT_CAP: &str = "Your OpenAI account has reached a spend limit that was set for the organisation, the project or the key. Raise it on platform.openai.com, or choose another model.";
const PLAN_LIMIT: &str = "Your ChatGPT plan has reached its limit, or the part of it that Eva may use. See and change it under Usage in ChatGPT's settings (chatgpt.com/settings/usage), or choose another model.";
const PLAN_NOT: &str = "OpenAI does not let Eva use the plan of this ChatGPT account. Choose another account or another model.";
const PLAN_ACCESS: &str = "OpenAI did not accept Eva's sign-in for this ChatGPT plan. Sign in to ChatGPT again in Eva, or choose another model.";
const PLAN_BARRED: &str = "OpenAI does not allow the use of a ChatGPT plan here, for example in this country. Choose another model.";
const ACCOUNT: [&str; 8] = [CLAUDE_CREDIT, CLAUDE_CAP, GPT_CREDIT, GPT_CAP, PLAN_LIMIT, PLAN_NOT, PLAN_ACCESS, PLAN_BARRED];

impl Trouble {
    const OF_THE_REQUEST: [Trouble; 9] = [
        Trouble::Effort, Trouble::Summary, Trouble::EarlierThinking, Trouble::Thinking, Trouble::Length, Trouble::Pictures, Trouble::Pdfs,
        Trouble::Large, Trouble::Refused,
    ];

    /// What to say about it.
    pub fn sentence(self) -> &'static str {
        match self {
            Trouble::Account(sentence) => sentence,
            Trouble::Effort => "The model does not take this effort level.",
            Trouble::Summary => "The model does not show a summary of its thinking.",
            Trouble::EarlierThinking => "The service did not take the thinking of an earlier reply.",
            Trouble::Thinking => "The model does not take this thinking setting.",
            Trouble::Length => "The model cannot write an answer of this length.",
            // The harness looks for these two words, and then sends a note in place of the file.
            Trouble::Pictures => "The model does not take this image.",
            Trouble::Pdfs => "The model does not take this PDF.",
            Trouble::Large => "The files of this conversation are too large for one request. Start a new one with the files that you still need.",
            Trouble::Refused => "The service refused the request. Check the model and its settings in Models.",
        }
    }

    /// Whether `sentence` is one of Eva's about an account that cannot pay.
    pub fn is_account(sentence: &str) -> bool {
        ACCOUNT.contains(&sentence)
    }

    /// The trouble in the answer of `service`, or in the sentence of a relay. `None` when nothing
    /// special is known about it: a wrong key, a busy service.
    pub fn of(service: Service, status: u16, body: &str) -> Option<Self> {
        let answer: Value = serde_json::from_str(body).unwrap_or_default();
        let error = Error::of(&answer);
        if let Some(known) = Self::told(error.message) {
            return Some(known);
        }
        if let Some(account) = error.account(service, status) {
            return Some(Trouble::Account(account));
        }
        match status {
            413 => Some(Trouble::Large),
            400 | 422 => Some(error.about_the_request()),
            _ => None,
        }
    }

    fn told(sentence: &str) -> Option<Self> {
        let account = ACCOUNT.into_iter().map(Trouble::Account);
        account.chain(Self::OF_THE_REQUEST).find(|trouble| trouble.sentence() == sentence)
    }
}

/// The fields of an error in the answers of both services.
pub(crate) struct Error<'a> {
    pub kind: &'a str,
    pub code: &'a str,
    param: &'a str,
    pub message: &'a str,
}

impl<'a> Error<'a> {
    /// `answer` has the error in a field of that name, or is one itself.
    pub(crate) fn of(answer: &'a Value) -> Self {
        let error = if answer["error"].is_object() { &answer["error"] } else { answer };
        let text = |name: &str| error[name].as_str().unwrap_or_default();
        let detail = error["details"]["error_code"].as_str();
        Self { kind: text("type"), code: detail.unwrap_or(text("code")), param: text("param"), message: text("message") }
    }

    pub(crate) fn account(&self, service: Service, status: u16) -> Option<&'static str> {
        match service {
            Service::Anthropic if status == 402 || self.kind == "billing_error" => Some(CLAUDE_CREDIT),
            Service::Anthropic if self.code == "enforced_spend_limit_reached" => Some(CLAUDE_CAP),
            // Without a code of its own, an account without credit has been told so in these words.
            Service::Anthropic => self.message.to_ascii_lowercase().contains("credit balance is too low").then_some(CLAUDE_CREDIT),
            // OpenAI names no time at which a plan starts again, so neither does Eva.
            Service::ChatGptPlan => match (self.code, status) {
                ("subscription_sharing_usage_limit_exceeded", _) => Some(PLAN_LIMIT),
                ("subscription_sharing_user_not_eligible", _) => Some(PLAN_NOT),
                ("chatpass_v2_scope_not_authorized" | "chatpass_v2_invalid_authorization_context" | "subscription_sharing_invalid_user", _)
                | (_, 401) => Some(PLAN_ACCESS),
                // A request of a kind that no plan takes says nothing about the account.
                ("subscription_sharing_route_not_supported", _) => None,
                (_, 403) => Some(PLAN_BARRED),
                _ => None,
            },
            Service::OpenAi => match (self.code, self.kind) {
                ("credit_balance_exhausted" | "insufficient_quota" | "billing_hard_limit_reached" | "billing_not_active", _) => Some(GPT_CREDIT),
                (code, _) if code.ends_with("_spend_limit_exceeded") || code.ends_with("_usage_limit_exceeded") => Some(GPT_CAP),
                (_, "insufficient_quota") => Some(GPT_CREDIT),
                _ => (status == 402).then_some(GPT_CREDIT),
            },
        }
    }

    fn about_the_request(&self) -> Trouble {
        let words = format!("{} {} {}", self.code, self.param, self.message).to_ascii_lowercase();
        let named = |parts: &[&str]| parts.iter().any(|part| words.contains(part));
        if named(&["max_tokens", "max_output_tokens"]) {
            Trouble::Length
        } else if named(&["reasoning.summary", "reasoning summar"]) {
            Trouble::Summary
        } else if named(&["signature", "encrypted_content", "encrypted content", "`redacted_thinking`", "'reasoning' was provided"]) {
            Trouble::EarlierThinking
        } else if named(&["effort"]) {
            Trouble::Effort
        } else if named(&["thinking", "reasoning"]) {
            Trouble::Thinking
        } else if named(&["pdf", "input_file", ".document."]) {
            Trouble::Pdfs
        } else if named(&["image", "vision"]) {
            Trouble::Pictures
        } else {
            Trouble::Refused
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn of(service: Service, status: u16, error: Value) -> Option<Trouble> {
        Trouble::of(service, status, &json!({ "error": error }).to_string())
    }

    #[test]
    fn an_account_that_cannot_pay_is_no_rate_limit() {
        use Service::{Anthropic, OpenAi};
        let limit = json!({ "type": "rate_limit_error", "message": "private", "details": { "error_code": "enforced_spend_limit_reached" } });
        assert_eq!(of(Anthropic, 429, limit), Some(Trouble::Account(CLAUDE_CAP)));
        assert_eq!(of(Anthropic, 429, json!({ "type": "rate_limit_error", "message": "private" })), None);
        assert_eq!(of(Anthropic, 402, json!({ "type": "billing_error" })), Some(Trouble::Account(CLAUDE_CREDIT)));
        let old = json!({ "type": "invalid_request_error", "message": "Your credit balance is too low to access the Anthropic API." });
        assert_eq!(of(Anthropic, 400, old), Some(Trouble::Account(CLAUDE_CREDIT)));
        for (code, kind, told) in [
            ("credit_balance_exhausted", "", Some(GPT_CREDIT)), ("insufficient_quota", "insufficient_quota", Some(GPT_CREDIT)),
            ("project_spend_limit_exceeded", "", Some(GPT_CAP)), ("organization_usage_limit_exceeded", "", Some(GPT_CAP)),
            ("rate_limit_exceeded", "requests", None), ("slow_down", "", None),
        ] {
            let error = json!({ "code": code, "type": kind, "message": "private" });
            assert_eq!(of(OpenAi, 429, error), told.map(Trouble::Account), "{code}");
        }
        assert_eq!(of(OpenAi, 401, json!({ "code": "invalid_api_key" })), None);
        assert_eq!(Trouble::of(OpenAi, 503, "<html>"), None);
        assert_eq!(of(Anthropic, 413, json!({ "type": "request_too_large", "message": "Request exceeds the maximum size" })), Some(Trouble::Large));
        assert_eq!(Trouble::of(OpenAi, 413, "length limit exceeded"), Some(Trouble::Large), "the relay itself");
    }

    #[test]
    fn a_used_up_plan_is_not_the_spend_limit_of_a_key() {
        let plan = |status: u16, code: &str| of(Service::ChatGptPlan, status, json!({ "code": code, "message": "private" }));
        assert_eq!(plan(429, "subscription_sharing_usage_limit_exceeded"), Some(Trouble::Account(PLAN_LIMIT)));
        assert_eq!(plan(429, "rate_limit_exceeded"), None, "asked again later");
        assert_eq!(plan(403, "subscription_sharing_user_not_eligible"), Some(Trouble::Account(PLAN_NOT)));
        assert_eq!(plan(403, "chatpass_v2_scope_not_authorized"), Some(Trouble::Account(PLAN_ACCESS)));
        assert_eq!(plan(401, "subscription_sharing_invalid_user"), Some(Trouble::Account(PLAN_ACCESS)));
        assert_eq!(Trouble::of(Service::ChatGptPlan, 403, r#"{"detail":"private"}"#), Some(Trouble::Account(PLAN_BARRED)));
        for (status, body) in [(503, r#"{"detail":"private"}"#), (503, r#"{"error":{"code":"subscription_sharing_usage_unavailable"}}"#)] {
            assert_eq!(Trouble::of(Service::ChatGptPlan, status, body), None, "asked again later");
        }
        let unsupported = json!({ "code": "subscription_sharing_unsupported_capability", "param": "reasoning.summary" });
        assert_eq!(of(Service::ChatGptPlan, 400, unsupported), Some(Trouble::Summary));
    }

    #[test]
    fn a_refusal_names_the_part_that_was_too_much() {
        let claude = |message: &str| of(Service::Anthropic, 400, json!({ "type": "invalid_request_error", "message": message })).unwrap();
        let bound = "messages.5.content.0: Invalid `signature` in `thinking` block. The block is bound to a different conversation.";
        assert_eq!(claude(bound), Trouble::EarlierThinking);
        assert_eq!(claude("\"thinking.type.adaptive\" is not supported for this model."), Trouble::Thinking);
        assert_eq!(claude("This model does not support the effort parameter."), Trouble::Effort);
        assert_eq!(claude("messages.0.content.1: Could not process image"), Trouble::Pictures);
        assert_eq!(claude("The PDF specified was not valid."), Trouble::Pdfs);
        assert_eq!(claude("tools.0.name: too long"), Trouble::Refused);
        assert_eq!(claude("max_tokens: 200000 > 128000, which is the maximum allowed number of output tokens for demo-thinking"), Trouble::Length);
        let gpt = |code: &str, param: &str| of(Service::OpenAi, 400, json!({ "code": code, "param": param, "message": "private" })).unwrap();
        assert_eq!(gpt("unsupported_parameter", "reasoning.effort"), Trouble::Effort);
        assert_eq!(gpt("unsupported_parameter", "reasoning.summary"), Trouble::Summary);
        assert_eq!(gpt("invalid_encrypted_content", "input[3]"), Trouble::EarlierThinking);
        assert_eq!(gpt("invalid_value", "input[0].content[1].image_url"), Trouble::Pictures);
    }

    #[test]
    fn a_relay_hands_on_a_sentence_and_the_client_knows_what_it_means() {
        for trouble in ACCOUNT.into_iter().map(Trouble::Account).chain(Trouble::OF_THE_REQUEST) {
            for service in [Service::Anthropic, Service::OpenAi, Service::ChatGptPlan] {
                let answer = json!({ "error": { "message": trouble.sentence() } }).to_string();
                assert_eq!(Trouble::of(service, 400, &answer), Some(trouble));
            }
        }
    }
}

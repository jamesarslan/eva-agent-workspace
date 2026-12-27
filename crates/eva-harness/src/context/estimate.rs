//! How many tokens a request takes: Eva's own measure, corrected by what the server counted for
//! the request before it.

use serde::{Deserialize, Serialize};

use crate::message::{is_kept, Message};
use crate::tool::ToolSpec;

const MIN_FACTOR: f64 = 0.25;
const MAX_FACTOR: f64 = 4.0;
/// Providers count an image by its size, about 250 to 1,600 tokens.
const IMAGE_TOKENS: usize = 1_300;
/// A page of a PDF, as a picture with Google and as text with the others.
const PAGE_TOKENS: usize = 600;

fn image_tokens(image: &crate::ImageRef) -> usize {
    image.pages.filter(|_| image.is_pdf()).map_or(IMAGE_TOKENS, |pages| pages as usize * PAGE_TOKENS)
}
/// Gemini counts the thinking behind a signature and not its letters. In 96 requests with up to
/// 143,000 characters of signatures it came to one token for five characters.
const SIGNATURE_CHARS_PER_TOKEN: usize = 5;

/// What a model gets back of its earlier replies besides their text and calls. The clients report
/// it, because only they know what they send.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentBack {
    /// Gemini's signatures of its thinking.
    #[serde(default)]
    pub signatures: bool,
    /// The thinking of all replies.
    #[serde(default)]
    pub reasoning: bool,
    /// The thinking that a client kept for its own service, see [`crate::kept_for`].
    #[serde(default)]
    pub kept: bool,
}

/// What a server counted for one request. It is saved with the session, so that the size of the
/// next request is known when the session goes on later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestCount {
    /// The model that got the request, when the caller named it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    /// Eva's own measure of the request.
    pub(crate) estimated: usize,
    /// The tokens the server reported for it.
    pub(crate) reported: u64,
    #[serde(default)]
    pub(crate) sent_back: SentBack,
    /// Measured tokens for instructions and tools, kept fixed until they change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) instructions: Option<usize>,
    /// Uncalibrated estimate of instructions and tools when `instructions` was measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) instructions_raw: Option<usize>,
}

/// Estimates request token size from text and corrects itself by the last count of the server.
#[derive(Debug, Clone)]
pub struct TokenEstimator {
    factor: f64,
    samples: usize,
    sent_back: SentBack,
}

impl Default for TokenEstimator {
    fn default() -> Self {
        Self { factor: 1.0, samples: 0, sent_back: SentBack::default() }
    }
}

impl TokenEstimator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Tokens the server counted for each token of Eva's own measure.
    pub fn factor(&self) -> f64 {
        self.factor
    }

    /// The size of all thinking is part of the estimates already.
    pub(crate) fn counts_thinking(&self) -> bool {
        self.sent_back.reasoning
    }

    /// Number of server `usage` samples seen so far.
    pub fn samples(&self) -> usize {
        self.samples
    }

    /// Uncalibrated token estimate for one message (~4 chars per token plus framing overhead).
    pub fn raw_estimate_message(msg: &Message) -> usize {
        match msg {
            Message::System { content } => 4 + chars_to_tokens(content),
            Message::User { content, images } => {
                4 + chars_to_tokens(content) + images.iter().map(image_tokens).sum::<usize>()
            }
            Message::Assistant {
                content,
                tool_calls,
                ..
            } => {
                let mut total = 4 + chars_to_tokens(content);
                for tc in tool_calls {
                    total += 4 + chars_to_tokens(&tc.name) + chars_to_tokens(&tc.arguments);
                }
                total
            }
            Message::Tool { name, content, images, .. } => {
                4 + chars_to_tokens(name) + chars_to_tokens(content) + images.iter().map(image_tokens).sum::<usize>()
            }
        }
    }

    /// Uncalibrated token estimate for one wire tool specification.
    pub fn raw_estimate_tool(spec: &ToolSpec) -> usize {
        let schema_len = serde_json::to_string(&spec.parameters_schema)
            .map(|s| s.chars().count())
            .unwrap_or(0);
        let chars = spec.name.chars().count() + spec.description.chars().count() + schema_len;
        8 + chars.div_ceil(4)
    }

    /// Uncalibrated token estimate for the text of a full request (messages + tool specs).
    pub fn raw_estimate_request(messages: &[Message], tools: &[ToolSpec]) -> usize {
        let msg_tokens: usize = messages.iter().map(Self::raw_estimate_message).sum();
        let tool_tokens: usize = tools.iter().map(Self::raw_estimate_tool).sum();
        msg_tokens + tool_tokens + 3
    }

    /// Uncalibrated token estimate for the system instructions and tool specs of a request.
    pub fn raw_estimate_instructions(messages: &[Message], tools: &[ToolSpec]) -> usize {
        let sys_tokens: usize = messages
            .iter()
            .filter(|m| matches!(m, Message::System { .. }))
            .map(Self::raw_estimate_message)
            .sum();
        let tool_tokens: usize = tools.iter().map(Self::raw_estimate_tool).sum();
        sys_tokens + tool_tokens
    }

    /// Calibrated token estimate for one message, with everything that is sent of it.
    pub fn estimate_message(&self, msg: &Message) -> usize {
        self.apply(Self::raw_estimate_message(msg) + self.sent_back.tokens(msg))
    }

    /// Calibrated token estimate for a full request, with everything that is sent.
    ///
    /// Until the first count this is Eva's own measure. After it, the result is what the server
    /// counted for the last request plus or minus what has changed since, on the same scale.
    pub fn estimate_request(&self, messages: &[Message], tools: &[ToolSpec]) -> usize {
        self.apply(Self::raw_estimate_request(messages, tools) + self.sent_back.all_tokens(messages))
    }

    /// Correct the estimate by a server-reported prompt token count. The newest count says more
    /// than the ones before it: most of the next request is the same text again.
    pub fn record_usage(&mut self, raw_estimate: usize, reported_prompt_tokens: u64) {
        if raw_estimate == 0 || reported_prompt_tokens == 0 {
            return;
        }
        self.factor = (reported_prompt_tokens as f64 / raw_estimate as f64).clamp(MIN_FACTOR, MAX_FACTOR);
        self.samples += 1;
    }

    /// Go on from a count that was made now or in an earlier run.
    pub(crate) fn follow(&mut self, count: &RequestCount) {
        self.sent_back = count.sent_back;
        self.record_usage(count.estimated, count.reported);
    }

    fn apply(&self, raw: usize) -> usize {
        ((raw as f64) * self.factor).ceil() as usize
    }
}

impl SentBack {
    /// Tokens of `messages` that are sent besides their text and calls.
    pub(crate) fn all_tokens(self, messages: &[Message]) -> usize {
        messages.iter().map(|message| self.tokens(message)).sum()
    }

    fn tokens(self, message: &Message) -> usize {
        let Message::Assistant { content, reasoning, tool_calls, provider_data } = message else { return 0 };
        let mut tokens = 0;
        if self.signatures {
            // The signature of the text goes along with the text only.
            let of_text = provider_data.iter().filter(|data| !content.is_empty() && !is_kept(data));
            let of_calls = tool_calls.iter().filter_map(|call| call.provider_data.as_ref());
            tokens += of_text.chain(of_calls).map(String::len).sum::<usize>().div_ceil(SIGNATURE_CHARS_PER_TOKEN);
        }
        if self.kept {
            let kept = provider_data.iter().filter(|data| is_kept(data));
            tokens += kept.map(String::len).sum::<usize>().div_ceil(SIGNATURE_CHARS_PER_TOKEN);
        }
        if self.reasoning {
            tokens += reasoning.as_ref().map_or(0, |text| chars_to_tokens(text));
        }
        tokens
    }
}

fn chars_to_tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::ToolCall;

    fn reply(content: &str) -> Message {
        let call = |provider_data| ToolCall { id: "1".into(), name: "read".into(), arguments: "{}".into(), provider_data };
        Message::Assistant {
            content: content.into(),
            reasoning: Some("why ".repeat(100).into()),
            tool_calls: vec![call(Some("s".repeat(500))), call(None)],
            provider_data: Some("t".repeat(1_000)),
        }
    }

    #[test]
    fn only_what_really_goes_back_is_counted() {
        let count = |signatures, reasoning, content| SentBack { signatures, reasoning, kept: false }.tokens(&reply(content));
        assert_eq!(count(false, false, "Done."), 0);
        assert_eq!(count(true, false, "Done."), 300);
        assert_eq!(count(true, false, ""), 100, "a signature of no text stays behind");
        assert_eq!(count(false, true, ""), 100);
        assert_eq!(count(true, true, "Done."), 400);
        assert_eq!(SentBack { signatures: true, reasoning: true, kept: true }.tokens(&Message::user("Done.")), 0);
    }

    #[test]
    fn thinking_that_is_kept_for_one_service_counts_there_only() {
        let kept = Message::assistant_with_provider_data("", None, Vec::new(), Some(crate::kept_for("demo", &"t".repeat(991))));
        let count = |signatures, kept_too| SentBack { signatures, reasoning: false, kept: kept_too }.tokens(&kept);
        assert_eq!((count(true, false), count(false, true)), (0, 200), "also with a reply that only calls tools");
        let signed = SentBack { kept: true, ..SentBack::default() };
        assert_eq!(signed.tokens(&reply("Done.")), 0, "Google's signatures do not go to another service");
    }

    #[test]
    fn the_next_size_is_the_last_count_and_what_was_added() {
        let sent = vec![Message::user("a word ".repeat(400))];
        let mut estimator = TokenEstimator::new();
        let sent_back = SentBack { signatures: true, ..SentBack::default() };
        let estimated = TokenEstimator::raw_estimate_request(&sent, &[]);
        estimator.follow(&RequestCount { model: None, estimated, reported: 1_060, sent_back, instructions: None, instructions_raw: None });
        assert!(estimator.estimate_request(&sent, &[]).abs_diff(1_060) <= 1);

        let next = [sent, vec![reply("")]].concat();
        let added = TokenEstimator::raw_estimate_message(&next[1]) + 100;
        let expected = 1_060 + (added as f64 * estimator.factor()) as usize;
        assert!(estimator.estimate_request(&next, &[]).abs_diff(expected) <= 1);
    }
}

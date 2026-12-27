//! What a server says when a request does not fit its context window: the wordings, and the
//! limit when the message states one.

use crate::context::too_long_reason;
use crate::error::HarnessError;

/// Wordings of a request that is too long, next to the ones in `context.rs`.
const WORDINGS: &[&str] = &[
    "exceed_context_size_error",
    "exceeds the context window",
    "context window exceeds limit",
    "exceeded max context length",
    "exceeds the maximum number of tokens allowed",
    "exceeds the maximum allowed input length",
    "exceeded model token limit",
    "greater than the context length",
    "longer than the model's context length",
    "maximum prompt length is",
    "prompt exceeds max length",
    "range of input length should be",
    "too large for model with",
    "`max_new_tokens` must be <=",
];

/// The words right before the limit in messages that state one.
const BEFORE_LIMIT: &[&str] = &[
    "maximum context length is ",
    "maximum context length (",
    "available context size (",
    "\"n_ctx\":",
    "maximum prompt length is ",
    "maximum allowed input length of ",
    "model's context length (",
    "maximum number of tokens allowed (",
    "exceeded model token limit: ",
    "too large for model with ",
    "range of input length should be [1, ",
    "`max_new_tokens` must be <= ",
    " tokens > ",
];

/// The words right before the length of the prompt.
const BEFORE_PROMPT: &[&str] = &["your prompt contains at least ", "your prompt contains ", "your request has ", "context limit: ", "given: "];

/// The words right before an exact prompt token count in a refusal.
const BEFORE_EXACT_PROMPT: &[&str] = &[
    "your prompt contains ",
    "your request has ",
    "\"n_prompt_tokens\":",
    "request (",
    "input token count (",
    "input length (",
    "the input (",
    "the request contains ",
    "prompt contains ",
    "prompt is too long: ",
    "context limit: ",
    "given: ",
    "(requested: ",
];

/// Prompt token count named in a server's too-long refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptTokens {
    Exact(usize),
    AtLeast(usize),
}

/// Limits outside this range are not a context window.
const PLAUSIBLE: std::ops::RangeInclusive<usize> = 1024..=20_000_000;

/// The smallest answer worth asking for: an eighth of the window, at most this. A prompt that
/// leaves less has to get shorter, or the next step is cut off.
const ENOUGH_ANSWER: usize = 4096;

/// A limit on tokens per minute has nothing to do with the context window.
fn is_rate_limit(lower: &str) -> bool {
    ["rate limit", "rate_limit", "too many requests", "tokens per min", "tokens per day"]
        .iter()
        .any(|words| lower.contains(words))
}

/// Whether `lower`, a message in lower case, says that the request is too long.
pub(crate) fn recognised(lower: &str) -> bool {
    !is_rate_limit(lower) && WORDINGS.iter().any(|words| lower.contains(words))
}

/// The context window named in `err`, only when `err` is a refusal of a request that is too long.
pub fn stated_limit(err: &HarnessError) -> Option<usize> {
    too_long_reason(err)?;
    let (HarnessError::ModelHttp { body: text, .. } | HarnessError::Model(text)) = err else { return None };
    limit_in(&text.to_ascii_lowercase())
}

/// Whether `err` states that the prompt alone fills or exceeds the model's context window, so
/// asking for a shorter answer cannot make the request fit.
pub fn prompt_exceeds_window(err: &HarnessError) -> bool {
    let Some(limit) = stated_limit(err) else { return false };
    match stated_prompt(err) {
        Some(PromptTokens::Exact(prompt) | PromptTokens::AtLeast(prompt)) => prompt >= limit,
        None => false,
    }
}

/// A smaller tool list alone can rescue an otherwise unchanged prompt only if the
/// reduction is large enough. Scale both estimates by the same server count.
pub(crate) fn smaller_tools_may_fit(err: &HarnessError, before: usize, after: usize) -> bool {
    if after >= before {
        return false;
    }
    let Some(limit) = stated_limit(err) else { return true };
    let Some(PromptTokens::Exact(prompt) | PromptTokens::AtLeast(prompt)) = stated_prompt(err) else {
        return true;
    };
    (prompt as u128) * (after as u128) < (limit as u128) * (before as u128)
}

fn limit_in(lower: &str) -> Option<usize> {
    if is_rate_limit(lower) {
        return None;
    }
    BEFORE_LIMIT
        .iter()
        .find_map(|before| number_after(lower, before))
        .filter(|limit| PLAUSIBLE.contains(limit))
}

/// The prompt token count named in `err`, when `err` is a refusal of a request that is too long.
pub(crate) fn stated_prompt(err: &HarnessError) -> Option<PromptTokens> {
    too_long_reason(err)?;
    let (HarnessError::ModelHttp { body: text, .. } | HarnessError::Model(text)) = err else { return None };
    let lower = text.to_ascii_lowercase();
    if is_rate_limit(&lower) {
        return None;
    }
    if let Some(at_least) = number_after(&lower, "your prompt contains at least ").filter(|n| *n > 0) {
        return Some(PromptTokens::AtLeast(at_least));
    }
    number_before(&lower, " in the messages")
        .or_else(|| BEFORE_EXACT_PROMPT.iter().find_map(|before| number_after(&lower, before)))
        .filter(|n| *n > 0)
        .map(PromptTokens::Exact)
}

/// The longest answer that still fits, when the prompt fits the window and only the answer that
/// was asked for does not.
pub(super) fn answer_room(err: &HarnessError) -> Option<u32> {
    let HarnessError::ModelHttp { status: 400 | 422, body } = err else { return None };
    let lower = body.to_ascii_lowercase();
    let (limit, prompt) = match number_after(&lower, "context limit: ") {
        // "input length and `max_tokens` exceed context limit: 188240 + 21333 > 200000"
        Some(prompt) => (number_after(&lower, " > ")?, prompt),
        None => {
            let prompt = number_before(&lower, " in the messages")
                .or_else(|| BEFORE_PROMPT.iter().find_map(|before| number_after(&lower, before)))?;
            (limit_in(&lower)?, prompt)
        }
    };
    let room = limit.checked_sub(prompt).filter(|room| *room >= (limit / 8).min(ENOUGH_ANSWER))?;
    u32::try_from(room).ok()
}

/// The longest answer the model can write, from a refusal of an answer limit of `asked` tokens.
pub(super) fn most_output(refusal: &str, asked: u64) -> Option<u32> {
    if !["max_tokens", "max_completion_tokens"].iter().any(|field| refusal.contains(field)) {
        return None;
    }
    // Such a message repeats what was asked for and can name the model. The limit is below that.
    let numbers = refusal.split(|c: char| !c.is_ascii_digit() && c != ',').filter_map(number);
    numbers.filter_map(|n| u32::try_from(n).ok()).filter(|n| *n >= 256 && u64::from(*n) < asked).max()
}

/// A message of Eva's own for an error whose text must not be kept.
pub(super) fn summary(text: &str) -> Option<String> {
    let err = HarnessError::ModelHttp { status: 400, body: text.to_string() };
    too_long_reason(&err)?;
    Some(match stated_limit(&err) {
        Some(limit) => format!("context_length_exceeded: this model's maximum context length is {limit} tokens"),
        None => "context_length_exceeded".to_string(),
    })
}

fn number_after(text: &str, before: &str) -> Option<usize> {
    number(text.split_once(before)?.1.trim_start())
}

fn number_before(text: &str, after: &str) -> Option<usize> {
    let head = text.split_once(after)?.0;
    number(head.rsplit(|c: char| !c.is_ascii_digit() && c != ',').next()?)
}

/// The number `text` starts with. Some messages write 128,000.
fn number(text: &str) -> Option<usize> {
    let digits: String = text
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ',')
        .filter(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http(status: u16, body: &str) -> HarnessError {
        HarnessError::ModelHttp { status, body: body.into() }
    }

    #[test]
    fn tool_only_retry_needs_room_for_the_prompt_and_an_answer() {
        let over = http(400, "request (9000 tokens) exceeds the available context size (8192 tokens)");
        assert!(!smaller_tools_may_fit(&over, 1500, 1420));
        assert!(!smaller_tools_may_fit(&over, 9000, 8192));
        assert!(smaller_tools_may_fit(&over, 1500, 1200));
        let vague = http(400, "This model's maximum context length is 8192 tokens.");
        assert!(smaller_tools_may_fit(&vague, 1500, 1450));
        assert!(!smaller_tools_may_fit(&vague, 1500, 1500));
    }

    #[test]
    fn a_stated_limit_is_read_from_every_known_wording() {
        for (status, body, limit) in [
            (400, "This model's maximum context length is 8192 tokens. However, you requested 9000 tokens (5000 in the messages, 4000 in the completion).", 8192),
            (400, "Input length (9000) exceeds model's maximum context length (8192).", 8192),
            (400, r#"{"error":{"code":400,"message":"request (9000 tokens) exceeds the available context size (8192 tokens), try increasing it","type":"exceed_context_size_error","n_prompt_tokens":9000,"n_ctx":8192}}"#, 8192),
            (400, "This model's maximum prompt length is 131072 but the request contains 150000 tokens.", 131_072),
            (400, "The input token count (1200000) exceeds the maximum number of tokens allowed (1048576).", 1_048_576),
            (400, "prompt is too long: 210000 tokens > 200000 maximum", 200_000),
            (422, "The input (9000 tokens) is longer than the model's context length (8192 tokens).", 8192),
            (400, "Prompt contains 40000 tokens, too large for model with 32768 maximum context length", 32_768),
            (400, "Your request exceeded model token limit: 262,144 (requested: 300000)", 262_144),
            (422, "`inputs` tokens + `max_new_tokens` must be <= 4097. Given: 4000 `inputs` tokens and 1000 `max_new_tokens`", 4097),
        ] {
            assert_eq!(stated_limit(&http(status, body)), Some(limit), "{body}");
        }
    }

    #[test]
    fn a_number_is_not_a_limit_unless_the_message_is_about_the_context() {
        for (status, body) in [
            (429, "This model's maximum context length is 8192 tokens."),
            (413, "Request too large for model `demo` on tokens per minute (TPM): Limit 6000, Requested 9000"),
            (400, "Rate limit reached: maximum context length is 8192 tokens"),
            (400, "max_tokens must be <= 4096"),
            (400, "The number of tokens to keep is greater than the context length."),
            (400, "maximum context length is 12 tokens"),
        ] {
            assert_eq!(stated_limit(&http(status, body)), None, "{body}");
        }
        assert!(too_long_reason(&http(400, "The number of tokens to keep is greater than the context length.")).is_some());
    }

    #[test]
    fn an_answer_that_does_not_fit_leaves_the_room_that_is_there() {
        for (body, room) in [
            ("maximum context length is 8192 tokens. However, you requested 13000 tokens (5000 in the messages, 8000 in the completion).", Some(3192)),
            ("input length and `max_tokens` exceed context limit: 188240 + 21333 > 200000, decrease input length or `max_tokens`", Some(11_760)),
            ("`inputs` tokens + `max_new_tokens` must be <= 4097. Given: 3000 `inputs` tokens and 2000 `max_new_tokens`", Some(1097)),
            ("'max_tokens' or 'max_completion_tokens' is too large: 8000. This model's maximum context length is 8192 tokens and your request has 5000 input tokens (8000 > 8192 - 5000).", Some(3192)),
            ("maximum context length is 8192 tokens. However, you requested 9000 tokens （5000 in the messages, 4000 in the completion）.", Some(3192)),
            ("maximum context length is 8192 tokens. Invalid role “tool” in the messages", None),
            ("maximum context length is 8192 tokens. However, your prompt contains 9000 input tokens", None),
            ("maximum context length is 8192 tokens. However, your prompt contains 7500 input tokens", None),
            ("maximum context length is 131072 tokens. However, your prompt contains 127500 input tokens", None),
            ("maximum context length is 8192 tokens. However, your prompt contains 8100 input tokens", None),
            ("something else", None),
        ] {
            assert_eq!(answer_room(&http(400, body)), room, "{body}");
        }
    }

    #[test]
    fn the_longest_answer_of_a_model_is_read_from_the_refusal_of_a_longer_one() {
        for (refusal, asked, limit) in [
            ("max_tokens is too large: 32000. this model supports at most 16384 completion tokens, whereas you provided 32000.", 32_000, Some(16_384)),
            ("invalid max_tokens value, the valid range of max_tokens is [1, 8192]", 32_000, Some(8192)),
            ("`max_tokens` must be less than or equal to `8,192`", 32_000, Some(8192)),
            ("max_tokens: 32000 > 8192, which is the maximum for demo-20241022", 32_000, Some(8192)),
            ("max_tokens must be at least 1", 32_000, None),
            ("tools: at most 512 are allowed", 32_000, None),
        ] {
            assert_eq!(most_output(refusal, asked), limit, "{refusal}");
        }
    }

    #[test]
    fn the_summary_keeps_the_limit_and_none_of_the_text() {
        let text = "private prompt. This model's maximum context length is 8192 tokens.";
        assert_eq!(summary(text).unwrap(), "context_length_exceeded: this model's maximum context length is 8192 tokens");
        assert_eq!(summary("private prompt"), None);
    }

    #[test]
    fn a_stated_prompt_count_is_read_as_exact_or_at_least() {
        for (status, body, expected) in [
            (400, "request (247471 tokens) exceeds the available context size (196608 tokens), try increasing it", Some(PromptTokens::Exact(247_471))),
            (400, r#"{"error":{"message":"request too long","n_prompt_tokens":9000,"n_ctx":4096}}"#, Some(PromptTokens::Exact(9_000))),
            (400, "This model's maximum context length is 262144 tokens. However, your prompt contains at least 262145 input tokens.", Some(PromptTokens::AtLeast(262_145))),
            (400, "This model's maximum context length is 8192 tokens. However, your prompt contains 9000 input tokens.", Some(PromptTokens::Exact(9_000))),
            (400, "This model's maximum context length is 8192 tokens. However, you requested 9000 tokens (5000 in the messages, 4000 in the completion).", Some(PromptTokens::Exact(5_000))),
            (400, "prompt is too long: 210000 tokens > 200000 maximum", Some(PromptTokens::Exact(210_000))),
            (400, "The input token count (1200000) exceeds the maximum number of tokens allowed (1048576).", Some(PromptTokens::Exact(1_200_000))),
            (400, "Your request exceeded model token limit: 262,144 (requested: 300000)", Some(PromptTokens::Exact(300_000))),
            (400, "This model's maximum context length is 131072 tokens.", None),
        ] {
            assert_eq!(stated_prompt(&http(status, body)), expected, "{body}");
        }
    }
}
